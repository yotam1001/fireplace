//! Backup and restore of one game's save folders against any [`BackupProvider`].

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::archive::{self, BackupManifest, CommitFailure, Limits, ManifestSource, APP_TAG};
use crate::error::{Error, Result};
use crate::fsutil::{random_hex, TempFile};
use crate::library::iso;
use crate::model::{BackupKind, BackupState, BackupSummary, Game};
use crate::paths::{self, same_path, KnownDirs};
use crate::provider::{BackupMeta, BackupProvider, PendingQueue, StoredBackup, PENDING_PREFIX};

/// What a long step is doing, for progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    /// Reading save files into a zip.
    Zipping,
    /// Sending a zip to the destination.
    Uploading,
    /// Fetching a backup from the destination.
    Downloading,
    /// Unpacking and checking a backup before it replaces anything.
    Verifying,
}

/// Bytes done out of bytes in all; `total == 0` means the size is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    pub total: u64,
}

pub struct BackupContext<'a> {
    pub provider: &'a dyn BackupProvider,
    /// Where finished zips wait when the destination cannot be reached. `None` disables queueing.
    pub queue: Option<&'a PendingQueue>,
    pub known: &'a KnownDirs,
    /// Scratch folder for zips being built or downloaded.
    pub work_dir: &'a Path,
    /// How many backups to keep per game.
    pub retention: usize,
    /// Told how far long steps have got. May be called very often; the receiver throttles.
    pub progress: Option<&'a dyn Fn(Progress)>,
}

impl BackupContext<'_> {
    fn report(&self, stage: Stage) -> impl Fn(u64, u64) + '_ {
        move |done, total| {
            if let Some(progress) = self.progress {
                progress(Progress { stage, done, total });
            }
        }
    }
}

/// Safety backups (taken before a restore) are kept apart from ordinary ones: they
/// never push a real backup out of retention, and only this many are kept.
pub const SAFETY_BACKUPS_KEPT: usize = 3;

pub use crate::model::QueueReason;

fn queue_reason(error: &Error) -> QueueReason {
    match error {
        Error::Auth(_) => QueueReason::SignInExpired,
        Error::Remote { message, .. } if message == crate::drive::STORAGE_FULL => QueueReason::StorageFull,
        e if e.is_not_set_up() => QueueReason::NotSetUp,
        _ => QueueReason::Unreachable,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupOutcome {
    /// `ok`, `skipped` or `queued`. Failures are returned as errors instead.
    pub state: BackupState,
    pub message: String,
    pub backup: Option<BackupSummary>,
    /// Set exactly when `state` is `queued`.
    pub queue_reason: Option<QueueReason>,
    /// Junctions and symlinks found inside the save folders. They are never followed,
    /// so whatever they point at is not in the backup.
    pub skipped_links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreOutcome {
    pub files_written: u64,
    pub restored_folders: Vec<String>,
    /// Folders recorded in the backup that are not configured for this game and were ignored.
    pub skipped_sources: Vec<String>,
    pub safety_backup: Option<BackupSummary>,
    pub safety_message: String,
    /// `ok`, `skipped` or `queued`: what became of the safety backup.
    pub safety_state: BackupState,
    pub safety_queue_reason: Option<QueueReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlushFailure {
    /// The game's backup folder name (`Game::backup_key`).
    pub game_key: String,
    /// The game's id, when it is still in the library. Filled in by the app.
    pub game_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlushReport {
    pub uploaded: usize,
    pub remaining: usize,
    /// The first failure, if any. `failures` has one entry per affected game.
    pub error: Option<String>,
    /// True when the failure was a rejected sign-in, so the user has to reconnect.
    pub needs_reconnect: bool,
    pub failures: Vec<FlushFailure>,
    /// Backup folder names of games that had at least one queued backup go up.
    pub uploaded_keys: Vec<String>,
    /// Games left for the next round because a backup or restore was running for them.
    pub skipped_busy: usize,
}

fn game_dir(game: &Game) -> Option<String> {
    paths::parent_dir(&game.exe_path)
}

fn newest_first(list: &mut [StoredBackup]) {
    list.sort_by(|a, b| b.meta.created_at.cmp(&a.meta.created_at).then_with(|| b.file_name.cmp(&a.file_name)));
}

fn pending_for(ctx: &BackupContext, key: &str) -> Vec<StoredBackup> {
    ctx.queue.and_then(|q| q.list(key).ok()).unwrap_or_default()
}

/// The backups to delete so that `keep` ordinary ones and [`SAFETY_BACKUPS_KEPT`]
/// safety ones remain. Anything in `protect` always survives and counts towards its
/// group, whatever its timestamp says: a clock that jumped backwards must not get the
/// newest backup deleted as "oldest", and a backup being restored is never deleted.
fn beyond_retention(mut list: Vec<StoredBackup>, keep: usize, protect: &[&str], id_of: impl Fn(&StoredBackup) -> &str) -> Vec<StoredBackup> {
    newest_first(&mut list);
    let mut doomed = Vec::new();
    for (safety, room) in [(false, keep.max(1)), (true, SAFETY_BACKUPS_KEPT)] {
        let group: Vec<StoredBackup> = list.iter().filter(|b| (b.meta.kind == BackupKind::Safety) == safety).cloned().collect();
        let protected = group.iter().filter(|b| protect.contains(&id_of(b))).count();
        doomed.extend(group.into_iter().filter(|b| !protect.contains(&id_of(b))).skip(room.saturating_sub(protected)));
    }
    doomed
}

/// Delete everything beyond retention at the destination. Best effort.
fn prune(provider: &dyn BackupProvider, key: &str, keep: usize, protect: &[&str]) {
    let Ok(list) = provider.list(key) else { return };
    for old in beyond_retention(list, keep, protect, |b| &b.id) {
        let _ = provider.remove(key, &old.id);
    }
}

/// The local queue is held to the same retention, so it cannot grow without limit
/// while the destination stays away.
fn prune_queue(queue: &PendingQueue, key: &str, keep: usize, protect: &[&str]) {
    let Ok(list) = queue.list(key) else { return };
    for old in beyond_retention(list, keep, protect, |b| &b.file_name) {
        let _ = queue.remove(key, &old.file_name);
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

fn links_note(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " 1 link (a junction or symlink) inside the save folders was not followed, so what it points to is not in the backup.".into(),
        n => format!(" {n} links (junctions or symlinks) inside the save folders were not followed, so what they point to is not in the backup."),
    }
}

fn sentence(s: &str) -> String {
    let s = s.trim();
    if s.ends_with(['.', '!', '?']) {
        s.to_string()
    } else {
        format!("{s}.")
    }
}

/// What to say while an interrupted restore of this game has not been settled.
pub const UNFINISHED_RESTORE: &str = "An earlier restore of this game was interrupted and has not been put right yet, so its save folder may be half old, half new. Fireplace tries to undo it automatically (close anything using the save files, then try again or restart Fireplace). Until then the game cannot be played, backed up or restored.";

/// A save folder caught half-way through a restore must not be backed up (the backup
/// would be a mixture) or restored into (the leftover journal would later undo it).
fn refuse_unfinished_restore(game: &Game) -> Result<()> {
    if game.save_folders.iter().any(|f| archive::restore_unfinished(Path::new(f))) {
        return Err(Error::validation(UNFINISHED_RESTORE));
    }
    Ok(())
}

/// A finished zip in the scratch folder, with everything known about it.
struct Built {
    work: TempFile,
    file_name: String,
    meta: BackupMeta,
    skipped_links: Vec<String>,
}

enum Build {
    /// Nothing to store: no save files, or nothing changed.
    Skipped(BackupOutcome),
    Built(Built),
}

/// Zip the game's save folders, unless nothing changed compared with `existing`
/// (everything already stored for the game, at the destination and in the queue).
fn build(ctx: &BackupContext, game: &Game, kind: BackupKind, now: DateTime<Utc>, existing: &mut [StoredBackup]) -> Result<Build> {
    if game.save_folders.is_empty() {
        return Err(Error::validation("No save folders are set for this game yet."));
    }
    refuse_unfinished_restore(game)?;
    let key = game.backup_key.as_str();
    let sources: Vec<(u32, PathBuf)> =
        game.save_folders.iter().enumerate().map(|(i, f)| (i as u32, PathBuf::from(f))).collect();
    let collected = archive::collect(&sources)?;
    let entries = collected.entries;
    let skipped_links: Vec<String> = collected.skipped_links.iter().map(|l| l.abs.to_string_lossy().into_owned()).collect();
    let nothing = |skipped_links: Vec<String>| BackupOutcome {
        state: BackupState::Skipped,
        message: format!("No save files found in the save folders yet.{}", links_note(skipped_links.len())),
        backup: None,
        queue_reason: None,
        skipped_links,
    };
    if entries.is_empty() {
        return Ok(Build::Skipped(nothing(skipped_links)));
    }
    // A first, read-only pass: enough to tell "nothing changed" without building a zip.
    let quick_hash = archive::hash_entries(&entries)?;
    newest_first(existing);
    let unchanged = match kind {
        // A safety copy is only needed if this exact state is not stored anywhere yet.
        BackupKind::Safety => existing.iter().find(|b| b.meta.hash == quick_hash),
        _ => existing.first().filter(|b| b.meta.hash == quick_hash),
    };
    if let Some(same) = unchanged {
        let pending = same.id.starts_with(PENDING_PREFIX);
        return Ok(Build::Skipped(BackupOutcome {
            state: BackupState::Skipped,
            message: if pending {
                "No changes since the last backup, which is still waiting to upload.".into()
            } else {
                "No changes since the last backup.".into()
            },
            backup: Some(same.summary(pending)),
            queue_reason: None,
            skipped_links,
        }));
    }

    let tokens = ctx.known.token_env(game_dir(game).as_deref());
    let draft = BackupManifest {
        format_version: 1,
        app: APP_TAG.into(),
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        backup_key: key.to_string(),
        created_at: iso(now),
        kind,
        sources: sources
            .iter()
            .map(|(i, dir)| ManifestSource { index: *i, path: tokens.tokenize(&dir.to_string_lossy()), file_count: 0, total_bytes: 0 })
            .collect(),
        file_count: 0,
        total_bytes: 0,
        hash: String::new(),
        skipped_links: collected.skipped_links.iter().map(|l| format!("{}/{}", l.source_index, l.rel)).collect(),
    };

    fs::create_dir_all(ctx.work_dir)?;
    let work = TempFile(ctx.work_dir.join(format!("build-{}.zip", random_hex(8))));
    // The manifest that comes back carries the hash, counts and sizes of the bytes
    // that really went into the zip, read once.
    let manifest = archive::write_backup_zip_reporting(&work.0, &draft, &entries, &ctx.report(Stage::Zipping))?;
    if manifest.file_count == 0 {
        return Ok(Build::Skipped(nothing(skipped_links)));
    }
    let hash = manifest.hash.clone();
    let meta = BackupMeta { created_at: manifest.created_at.clone(), kind, hash: hash.clone(), file_count: manifest.file_count, total_bytes: manifest.total_bytes };
    let stamp = now.format("%Y%m%dT%H%M%SZ");
    let short = &hash[..8.min(hash.len())];
    let mut file_name = format!("{stamp}_{}_{short}.zip", kind.as_str());
    if existing.iter().any(|b| b.file_name == file_name) {
        file_name = format!("{stamp}_{}_{short}-{}.zip", kind.as_str(), random_hex(2));
    }
    Ok(Build::Built(Built { work, file_name, meta, skipped_links }))
}

fn uploaded_outcome(label: &str, stored: &StoredBackup, skipped_links: Vec<String>) -> BackupOutcome {
    BackupOutcome {
        state: BackupState::Ok,
        message: format!(
            "Backed up {} file{} to {label}.{}",
            stored.meta.file_count,
            plural(stored.meta.file_count),
            links_note(skipped_links.len())
        ),
        backup: Some(stored.summary(false)),
        queue_reason: None,
        skipped_links,
    }
}

/// The outcome for a backup that is safe on this PC but not at the destination, and why.
fn queued_outcome(label: &str, cause: &Error, pending: &StoredBackup, skipped_links: Vec<String>) -> BackupOutcome {
    let reason = queue_reason(cause);
    let why = sentence(&cause.to_string());
    let message = match reason {
        QueueReason::NotSetUp => {
            format!("Waiting for {label}: {why} The backup is saved on this PC and will be sent there automatically once that is done.")
        }
        QueueReason::StorageFull => format!("{why} The backup is saved on this PC and will upload once there is room."),
        _ => format!("Could not reach {label}: {why} The backup is saved on this PC and will upload automatically."),
    };
    BackupOutcome {
        state: BackupState::Queued,
        message: format!("{message}{}", links_note(skipped_links.len())),
        backup: Some(pending.summary(true)),
        queue_reason: Some(reason),
        skipped_links,
    }
}

/// Move a built zip into the local queue, and hold the queue to retention.
fn enqueue(ctx: &BackupContext, key: &str, built: &Built) -> Result<StoredBackup> {
    let queue = ctx.queue.ok_or_else(|| Error::Other("There is no local queue to keep the backup in.".into()))?;
    queue.enqueue(key, &built.file_name, &built.work.0)?;
    prune_queue(queue, key, ctx.retention, &[&built.file_name]);
    let size_bytes = queue.path(key, &built.file_name).and_then(|p| Ok(fs::metadata(p)?.len())).unwrap_or(0);
    Ok(StoredBackup { id: format!("{PENDING_PREFIX}{}", built.file_name), file_name: built.file_name.clone(), size_bytes, meta: built.meta.clone() })
}

/// Zip the game's save folders and store the result, unless nothing changed since the
/// latest backup. If the destination cannot be reached, or none is set up yet, and a
/// queue is configured, the zip is kept locally and the outcome is `queued`.
pub fn create_backup(ctx: &BackupContext, game: &Game, kind: BackupKind, now: DateTime<Utc>) -> Result<BackupOutcome> {
    create_backup_pruning(ctx, game, kind, now, true)
}

fn create_backup_pruning(ctx: &BackupContext, game: &Game, kind: BackupKind, now: DateTime<Utc>, prune_after: bool) -> Result<BackupOutcome> {
    let key = game.backup_key.as_str();
    // What already exists: at the destination and in the local queue.
    let mut destination_error: Option<Error> = None;
    let mut existing = if game.save_folders.is_empty() {
        Vec::new()
    } else {
        match ctx.provider.list(key) {
            Ok(list) => list,
            Err(e) if e.is_destination_failure() && ctx.queue.is_some() => {
                destination_error = Some(e);
                Vec::new()
            }
            Err(e) => return Err(e),
        }
    };
    existing.extend(pending_for(ctx, key));
    let built = match build(ctx, game, kind, now, &mut existing)? {
        Build::Skipped(outcome) => return Ok(outcome),
        Build::Built(built) => built,
    };
    if destination_error.is_none() {
        match ctx.provider.upload_reporting(key, &built.file_name, &built.work.0, &built.meta, &ctx.report(Stage::Uploading)) {
            Ok(stored) => {
                if prune_after {
                    prune(ctx.provider, key, ctx.retention, &[&stored.id]);
                }
                return Ok(uploaded_outcome(ctx.provider.label(), &stored, built.skipped_links));
            }
            Err(e) if e.is_destination_failure() && ctx.queue.is_some() => destination_error = Some(e),
            Err(e) => return Err(e),
        }
    }
    let cause = destination_error.expect("set on every path that reaches the queue");
    let pending = enqueue(ctx, key, &built)?;
    Ok(queued_outcome(ctx.provider.label(), &cause, &pending, built.skipped_links))
}

/// The first half of a backup, for callers that must not hold a game up while its
/// backup uploads: the zip is built and put in the local queue, and that is all.
pub enum Prepared {
    /// Nothing to store: no save files, or nothing changed.
    Skipped(BackupOutcome),
    /// The backup is safe in the local queue. Hand it to [`send_queued`].
    Queued(QueuedBackup),
}

pub struct QueuedBackup {
    /// The queued backup (its id carries [`PENDING_PREFIX`]).
    pub pending: StoredBackup,
    pub skipped_links: Vec<String>,
    /// Why the destination could not even be listed, if it could not.
    cause: Option<Error>,
}

/// Build the zip and queue it locally. `remote` is what the destination listed for
/// this game a moment ago (or why it could not): it is fetched by the caller so that
/// no network call happens in here. Needs a queue.
pub fn prepare_backup(
    ctx: &BackupContext,
    game: &Game,
    kind: BackupKind,
    now: DateTime<Utc>,
    remote: Result<Vec<StoredBackup>>,
) -> Result<Prepared> {
    let key = game.backup_key.as_str();
    let (mut existing, cause) = match remote {
        Ok(list) => (list, None),
        Err(e) if e.is_destination_failure() => (Vec::new(), Some(e)),
        Err(e) => return Err(e),
    };
    existing.extend(pending_for(ctx, key));
    match build(ctx, game, kind, now, &mut existing)? {
        Build::Skipped(outcome) => Ok(Prepared::Skipped(outcome)),
        Build::Built(built) => Ok(Prepared::Queued(QueuedBackup { pending: enqueue(ctx, key, &built)?, skipped_links: built.skipped_links, cause })),
    }
}

/// The second half: send one queued backup to the destination. Whatever happens, the
/// backup is not lost: on any failure it simply stays in the queue.
pub fn send_queued(ctx: &BackupContext, game_key: &str, queued: QueuedBackup) -> Result<BackupOutcome> {
    let label = ctx.provider.label();
    let QueuedBackup { pending, skipped_links, cause } = queued;
    if let Some(cause) = cause {
        return Ok(queued_outcome(label, &cause, &pending, skipped_links));
    }
    let queue = ctx.queue.ok_or_else(|| Error::Other("There is no local queue.".into()))?;
    let path = queue.path(game_key, &pending.file_name)?;
    match ctx.provider.upload_reporting(game_key, &pending.file_name, &path, &pending.meta, &ctx.report(Stage::Uploading)) {
        Ok(stored) => {
            let _ = queue.remove(game_key, &pending.file_name);
            prune(ctx.provider, game_key, ctx.retention, &[&stored.id]);
            Ok(uploaded_outcome(label, &stored, skipped_links))
        }
        Err(e) if e.is_destination_failure() => Ok(queued_outcome(label, &e, &pending, skipped_links)),
        Err(e) => Err(e),
    }
}

/// Backups for one game, newest first: everything at the destination plus anything
/// still queued locally. If the destination is unreachable the error is returned
/// alongside whatever is queued.
pub fn list_backups(ctx: &BackupContext, game: &Game) -> (Vec<BackupSummary>, Option<Error>) {
    let key = game.backup_key.as_str();
    let (mut all, err) = match ctx.provider.list(key) {
        Ok(list) => (list, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    all.extend(pending_for(ctx, key));
    newest_first(&mut all);
    (all.iter().map(|b| b.summary(b.id.starts_with(PENDING_PREFIX))).collect(), err)
}

/// Fetch a backup into a private scratch file. The copy is what gets restored, so
/// retention pruning triggered by the safety backup cannot pull it out from under us.
fn obtain(ctx: &BackupContext, key: &str, backup_id: &str) -> Result<TempFile> {
    let pending = match backup_id.strip_prefix(PENDING_PREFIX) {
        Some(name) => {
            let queue = ctx.queue.ok_or_else(|| Error::validation("Backup not found."))?;
            let path = queue.path(key, name)?;
            if !path.is_file() {
                return Err(Error::validation("Backup not found."));
            }
            Some(path)
        }
        // Only ids the destination itself lists for this game are accepted.
        None if !ctx.provider.list(key)?.iter().any(|b| b.id == backup_id) => {
            return Err(Error::validation("Backup not found."));
        }
        None => None,
    };
    fs::create_dir_all(ctx.work_dir)?;
    let tmp = TempFile(ctx.work_dir.join(format!("restore-{}.zip", random_hex(6))));
    match pending {
        Some(path) => {
            fs::copy(path, &tmp.0)?;
        }
        None => ctx.provider.download_reporting(key, backup_id, &tmp.0, &ctx.report(Stage::Downloading))?,
    }
    Ok(tmp)
}

/// Restore a backup into the game's configured save folders, as a true rollback:
/// afterwards each restored save folder holds exactly what the backup holds.
///
/// A backed-up folder is only restored when its stored (tokenised) path resolves, on
/// this machine, to one of the game's configured save folders; anything else is skipped
/// and reported.
///
/// Order of events, chosen so that a failure at any step leaves the saves as they were:
/// 1. the archive is extracted into a staging folder beside each save folder, with
///    every entry CRC-checked and the whole content compared against the manifest hash;
/// 2. the current saves are backed up as a `safety` backup (if that fails, stop);
/// 3. the staged files are swapped in; if the swap fails the originals are moved back.
pub fn restore_backup(ctx: &BackupContext, game: &Game, backup_id: &str, now: DateTime<Utc>) -> Result<RestoreOutcome> {
    if game.save_folders.is_empty() {
        return Err(Error::validation("No save folders are set for this game, so there is nowhere to restore to."));
    }
    refuse_unfinished_restore(game)?;
    let key = game.backup_key.as_str();
    let scratch = obtain(ctx, key, backup_id)?;
    let zip_path = scratch.0.clone();
    let manifest = archive::read_manifest(&zip_path)?;

    let tokens = ctx.known.token_env(game_dir(game).as_deref());
    let mut targets: BTreeMap<u32, PathBuf> = BTreeMap::new();
    let mut restored_folders: Vec<String> = Vec::new();
    let mut skipped_sources = Vec::new();
    for source in &manifest.sources {
        let configured = tokens
            .expand(&source.path)
            .and_then(|expanded| game.save_folders.iter().find(|f| same_path(f, &expanded)))
            .filter(|f| !restored_folders.contains(*f));
        match configured {
            Some(folder) => {
                targets.insert(source.index, PathBuf::from(folder));
                restored_folders.push(folder.clone());
            }
            None => skipped_sources.push(source.path.clone()),
        }
    }
    if targets.is_empty() {
        return Err(Error::validation(
            "None of the folders in this backup match this game's save folders. Set the save folders to the matching locations and try again.",
        ));
    }

    // A real backup decompresses to exactly the size its manifest states.
    let defaults = Limits::default();
    let limits = Limits { max_total_bytes: manifest.total_bytes.min(defaults.max_total_bytes), ..defaults };
    let staged = archive::stage_backup_reporting(&zip_path, &targets, &limits, &ctx.report(Stage::Verifying))?;
    if staged.hash != manifest.hash {
        return Err(Error::Archive(
            "This backup's contents do not match its own record of them, so it may be damaged. Nothing was restored.".into(),
        ));
    }

    // Nothing is pruned here. Until the swap has succeeded, every existing backup
    // (above all the one being restored) must stay exactly where it is.
    let safety = create_backup_pruning(ctx, game, BackupKind::Safety, now, false)
        .map_err(|e| Error::Other(format!("Restore cancelled: could not back up the current saves first. {e}")))?;

    let files_written = staged.commit().map_err(|failure| restore_failure(failure, &safety))?;

    // The restore is done. Only now is retention applied, and never to the backup that
    // was just restored or to the safety copy of what it replaced.
    let safety_id = safety.backup.as_ref().map(|b| b.id.clone()).unwrap_or_default();
    prune(ctx.provider, key, ctx.retention, &[backup_id, &safety_id]);
    if let Some(queue) = ctx.queue {
        let names: Vec<&str> = [backup_id, safety_id.as_str()].iter().filter_map(|id| id.strip_prefix(PENDING_PREFIX)).collect();
        prune_queue(queue, key, ctx.retention, &names);
    }
    Ok(RestoreOutcome {
        files_written,
        restored_folders,
        skipped_sources,
        safety_message: match safety.state {
            BackupState::Skipped if safety.backup.is_none() => "There were no current saves to protect.".into(),
            BackupState::Skipped => "The current saves were already backed up.".into(),
            BackupState::Queued => "The previous saves were backed up on this PC and will upload later.".into(),
            _ => "The previous saves were backed up first.".into(),
        },
        safety_state: safety.state,
        safety_queue_reason: safety.queue_reason,
        safety_backup: safety.backup,
    })
}

/// Explain a failed swap. When the originals could not be put back, the message names
/// the safety backup that holds them.
fn restore_failure(failure: CommitFailure, safety: &BackupOutcome) -> Error {
    let cause = sentence(&failure.error.to_string());
    if failure.rolled_back {
        return Error::Other(format!(
            "Restore failed and nothing was changed: {cause} Your saves are exactly as they were. Close anything that may be using the save files and try again."
        ));
    }
    // True to what will actually happen next: the game is held until the rollback
    // has been completed, which is tried again by itself.
    let mut message = format!(
        "Restore failed part-way, and the previous saves could not be put back right away: {cause} Nothing has been deleted. Fireplace will finish putting them back the next time you play, back up or restore this game, or start Fireplace; until then the game is held. Close anything that may be using the save files first."
    );
    if let Some(b) = &safety.backup {
        message.push_str(&format!(
            " Your previous saves are also in the backup \"{}\" ({}{}).",
            b.file_name,
            b.created_at,
            if b.pending { ", kept on this PC" } else { "" }
        ));
    }
    if !failure.originals.is_empty() {
        let folders: Vec<String> = failure.originals.iter().map(|p| format!("\"{}\"", p.display())).collect();
        message.push_str(&format!(" The original files are, for now, in {}.", folders.join(" and ")));
    }
    Error::Other(message)
}

/// Delete one backup. A queued (`pending:`) backup is removed straight from the local
/// queue and never needs the destination.
pub fn delete_backup(ctx: &BackupContext, game: &Game, backup_id: &str) -> Result<()> {
    let key = game.backup_key.as_str();
    if let Some(name) = backup_id.strip_prefix(PENDING_PREFIX) {
        let queue = ctx.queue.ok_or_else(|| Error::validation("Backup not found."))?;
        if !queue.path(key, name)?.is_file() {
            return Err(Error::validation("Backup not found."));
        }
        return queue.remove(key, name);
    }
    if !ctx.provider.list(key)?.iter().any(|b| b.id == backup_id) {
        return Err(Error::validation("Backup not found."));
    }
    ctx.provider.remove(key, backup_id)
}

/// Upload everything waiting in the queue, oldest first.
pub fn flush_queue(provider: &dyn BackupProvider, queue: &PendingQueue, retention: usize) -> FlushReport {
    flush_queue_with(provider, queue, retention, |_| Some(()))
}

/// [`flush_queue`], with a say over which games are touched. `enter` is called with a
/// game's backup folder name before its queue is flushed: `None` leaves that game for
/// later (a backup or restore is running for it), and a returned guard is held until
/// the game is done.
///
/// A failure that only concerns one upload (a rejected file, a server error) does not
/// stop the rest. A failure that concerns the whole destination (offline, signed out,
/// drive unplugged) ends the round, since every further attempt would fail the same
/// way; it is then reported for each game that still has backups waiting.
pub fn flush_queue_with<G>(
    provider: &dyn BackupProvider,
    queue: &PendingQueue,
    retention: usize,
    enter: impl FnMut(&str) -> Option<G>,
) -> FlushReport {
    flush_queue_reporting(provider, queue, retention, enter, &|_, _, _| {})
}

/// [`flush_queue_with`], calling `progress(game key, bytes sent, bytes in all)` during each upload.
pub fn flush_queue_reporting<G>(
    provider: &dyn BackupProvider,
    queue: &PendingQueue,
    retention: usize,
    mut enter: impl FnMut(&str) -> Option<G>,
    progress: &dyn Fn(&str, u64, u64),
) -> FlushReport {
    let mut report = FlushReport::default();
    let mut destination_down: Option<String> = None;
    let record = |report: &mut FlushReport, down: &mut Option<String>, key: &str, e: &Error| {
        let message = e.to_string();
        report.needs_reconnect |= matches!(e, Error::Auth(_));
        report.error.get_or_insert_with(|| message.clone());
        if e.is_destination_wide() {
            *down = Some(message.clone());
        }
        report.failures.push(FlushFailure { game_key: key.to_string(), game_id: None, message });
    };
    for key in queue.game_keys() {
        if queue.list(&key).map(|l| l.is_empty()).unwrap_or(true) {
            continue;
        }
        if let Some(message) = &destination_down {
            report.failures.push(FlushFailure { game_key: key.clone(), game_id: None, message: message.clone() });
            continue;
        }
        let Some(_guard) = enter(&key) else {
            report.skipped_busy += 1;
            continue;
        };
        // Listed again now that the game is ours: its own backup may just have changed the queue.
        let Ok(mut pending) = queue.list(&key) else { continue };
        newest_first(&mut pending);
        pending.reverse();
        let remote = match provider.list(&key) {
            Ok(r) => r,
            Err(e) => {
                record(&mut report, &mut destination_down, &key, &e);
                continue;
            }
        };
        let mut uploaded_here = 0usize;
        let mut last_stored: Option<String> = None;
        for item in &pending {
            // Already there: an earlier upload finished but the local copy survived.
            if !remote.iter().any(|r| r.file_name == item.file_name) {
                let uploaded = queue
                    .path(&key, &item.file_name)
                    .and_then(|p| provider.upload_reporting(&key, &item.file_name, &p, &item.meta, &|done, total| progress(&key, done, total)));
                match uploaded {
                    Ok(stored) => last_stored = Some(stored.id),
                    Err(e) => {
                        record(&mut report, &mut destination_down, &key, &e);
                        if destination_down.is_some() {
                            break;
                        }
                        continue;
                    }
                }
            }
            let _ = queue.remove(&key, &item.file_name);
            uploaded_here += 1;
        }
        if uploaded_here > 0 {
            report.uploaded += uploaded_here;
            report.uploaded_keys.push(key.clone());
            let keep: Vec<&str> = last_stored.as_deref().into_iter().collect();
            prune(provider, &key, retention, &keep);
        }
    }
    report.remaining = queue.count();
    report
}

#[cfg(test)]
#[path = "backup_tests.rs"]
pub(crate) mod tests;
