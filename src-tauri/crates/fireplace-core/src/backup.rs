//! Backup and restore of one game's save folders against any [`BackupProvider`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::archive::{self, BackupManifest, CommitFailure, Limits, ManifestSource, Reuse, APP_TAG};
use crate::cleanup::CleanupMarks;
use crate::error::{Error, Result};
use crate::fsutil::{random_hex, write_atomic, TempFile};
use crate::hashcache::{FileStamp, GameHashes, HashCache};
use crate::library::iso;
use crate::model::{BackupFormat, BackupKind, BackupState, BackupSummary, Game, MachineTag};
use crate::paths::{self, same_path, KnownDirs};
use crate::provider::{BackupNote, BackupProvider, PendingQueue, StoredBackup, StoredBlob, PENDING_PREFIX};
use crate::snapshot::{self, lock_game, ManifestCache, SnapshotFile, SnapshotManifest, TempDir, BLOBS_DIR, SNAPSHOT_SUFFIX};

/// What a long step is doing, for progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    /// Reading the save files and packing the ones that changed.
    Zipping,
    /// Sending a backup to the destination.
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
    /// Where finished backups wait when the destination cannot be reached. `None` disables queueing.
    pub queue: Option<&'a PendingQueue>,
    pub known: &'a KnownDirs,
    /// Scratch folder for backups being built or downloaded.
    pub work_dir: &'a Path,
    /// How many backups to keep per game.
    pub retention: usize,
    /// Told how far long steps have got. May be called very often; the receiver throttles.
    pub progress: Option<&'a dyn Fn(Progress)>,
    /// Remembered file hashes and stored manifests. `None`: every file is read and every
    /// manifest fetched.
    pub caches: Option<&'a Caches>,
    /// What the destination listed lately, per game, so the backups can be shown again
    /// without asking it. `None`: always asked.
    pub views: Option<&'a ViewCache>,
    /// This PC, written into every new backup so another PC can tell where it came from.
    pub machine: Option<&'a MachineTag>,
    /// Which destination `provider` is (its kind and place: the folder, or the Google
    /// account and Drive folder). Recorded with each queued backup, so that a backup is
    /// never judged by what a different destination holds. `None`: not known.
    pub destination: Option<&'a str>,
}

impl BackupContext<'_> {
    fn report(&self, stage: Stage) -> impl Fn(u64, u64) + '_ {
        move |done, total| {
            if let Some(progress) = self.progress {
                progress(Progress { stage, done, total });
            }
        }
    }

    fn manifests(&self) -> Option<&ManifestCache> {
        self.caches.map(|c| &c.manifests)
    }

    fn remember(&self, key: &str, view: &RemoteView) {
        if let Some(views) = self.views {
            views.put(key, view.clone());
        }
    }

    fn forget(&self, key: &str) {
        if let Some(views) = self.views {
            views.forget(key);
        }
    }
}

/// What is kept on this PC to move fewer bytes: the hashes of save files as they were
/// last read ([`HashCache`]), and copies of stored manifests ([`ManifestCache`]). Also
/// when each game's clean-up is due again ([`CleanupMarks`]), and the names of the PCs
/// seen in backups.
pub struct Caches {
    pub hashes: HashCache,
    pub manifests: ManifestCache,
    pub cleanup: CleanupMarks,
    pub machines: MachineNames,
}

impl Caches {
    pub fn new(dir: &Path) -> Self {
        Caches {
            hashes: HashCache::new(dir.join("hashes")),
            manifests: ManifestCache::new(dir.join("manifests")),
            cleanup: CleanupMarks::new(dir.join("cleanup")),
            machines: MachineNames::default(),
        }
    }
}

/// The names of the PCs that made backups, by PC id, as their lists of files say. A
/// Drive listing names only the PC's id; one list of files read is enough to name every
/// backup that PC made.
#[derive(Default)]
pub struct MachineNames(Mutex<HashMap<String, String>>);

impl MachineNames {
    pub fn learn(&self, tag: Option<&MachineTag>) {
        if let Some(tag) = tag.filter(|t| !t.name.is_empty()) {
            self.0.lock().unwrap().insert(tag.id.clone(), tag.name.clone());
        }
    }

    pub fn name_of(&self, id: &str) -> Option<String> {
        self.0.lock().unwrap().get(id).cloned()
    }
}

/// Fill in the PC names a listing leaves out (Drive lists only the PC's id): from the
/// names already learned, else from a list of files already kept on this PC. Nothing is
/// fetched.
fn name_machines(ctx: &BackupContext, key: &str, list: &mut [StoredBackup]) {
    let Some(caches) = ctx.caches else { return };
    for b in list.iter_mut() {
        let Some(id) = b.meta.machine.as_ref().filter(|t| t.name.is_empty()).map(|t| t.id.clone()) else {
            caches.machines.learn(b.meta.machine.as_ref());
            continue;
        };
        if caches.machines.name_of(&id).is_none() && b.is_snapshot() && !b.id.starts_with(PENDING_PREFIX) {
            let kept = caches.manifests.get(key, &b.id, &b.file_name, &b.meta.hash);
            caches.machines.learn(kept.as_ref().and_then(|m| m.machine.as_ref()));
        }
        if let (Some(name), Some(tag)) = (caches.machines.name_of(&id), b.meta.machine.as_mut()) {
            tag.name = name;
        }
    }
}

/// How long a listing is shown again without asking the destination. This app's own
/// backups, restores and uploads keep it up to date in the meantime; only changes made
/// elsewhere (another PC, Drive's web page) wait this long to show.
pub const LISTING_MAX_AGE: Duration = Duration::from_secs(5 * 60);

/// The last listing of each game, for showing its backups. Never used to decide what
/// to store, skip or delete: those always start from a listing of their own.
#[derive(Default)]
pub struct ViewCache {
    views: Mutex<HashMap<String, RemoteView>>,
}

impl ViewCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The game's listing, if it was taken within `max_age` and no blob has been
    /// collected since.
    pub fn get(&self, key: &str, max_age: Duration) -> Option<RemoteView> {
        let views = self.views.lock().unwrap();
        views.get(key).filter(|v| v.listed_at.elapsed() < max_age && v.current(key)).cloned()
    }

    fn put(&self, key: &str, view: RemoteView) {
        self.views.lock().unwrap().insert(key.to_string(), view);
    }

    pub fn forget(&self, key: &str) {
        self.views.lock().unwrap().remove(key);
    }

    /// The backups listed for the game in the last [`LISTING_MAX_AGE`], with what this app
    /// stored since (it may be newer than what the destination lists yet), and when each
    /// was last seen. Only ever used to keep more blobs in a clean-up, never fewer, and
    /// never shown: one deleted elsewhere since must not come back into a listing.
    fn backups_of(&self, key: &str) -> Vec<(StoredBackup, Instant)> {
        let views = self.views.lock().unwrap();
        let Some(v) = views.get(key) else { return Vec::new() };
        let listed = v.backups.iter().map(|b| (b.clone(), v.listed_at));
        listed.chain(v.kept.iter().cloned()).filter(|(_, at)| at.elapsed() < LISTING_MAX_AGE).collect()
    }

    /// Forget everything: the destination itself changed.
    pub fn clear(&self) {
        self.views.lock().unwrap().clear();
    }
}

/// Safety backups (taken before a restore) are kept apart from ordinary ones: they
/// never push a real backup out of retention, and only this many are kept.
pub const SAFETY_BACKUPS_KEPT: usize = 3;

/// Backups taken during long sessions are kept apart too, so a long evening of play
/// cannot push the manual and after-play backups out: only this many are kept.
pub const SESSION_BACKUPS_KEPT: usize = 3;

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
    /// Backup folder names of games with a queued backup that cannot go up because
    /// content it counts on is gone from the destination: see [`repair_queued`].
    #[serde(skip)]
    pub stale_keys: Vec<String>,
    /// `(game key, backup)`: the backups this round sent, listed by the destination yet
    /// or not. For the clean-ups run right after ([`collect_garbage_if_due`]).
    #[serde(skip)]
    pub stored: Vec<(String, StoredBackup)>,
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

/// Which retention group a backup counts in: ordinary ones, the app's own safety copies,
/// and backups taken during long sessions each have their own room.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Ordinary,
    Safety,
    Session,
}

fn group_of(kind: BackupKind) -> Group {
    match kind {
        k if k.is_safety_like() => Group::Safety,
        BackupKind::Session => Group::Session,
        _ => Group::Ordinary,
    }
}

/// The backups to delete so that `keep` ordinary ones, [`SAFETY_BACKUPS_KEPT`] safety
/// ones and [`SESSION_BACKUPS_KEPT`] session ones remain. Pinned backups are never
/// deleted and take no room. Anything in `protect` always survives and counts towards
/// its group, whatever its timestamp says: a clock that jumped backwards must not get
/// the newest backup deleted as "oldest", and a backup being restored is never deleted.
/// Nor is the newest ordinary backup of each PC (backups that do not say which PC made
/// them count as one more PC): one PC backing up often must never push out the only
/// backup of another PC's saves. Queued backups marked incomplete take no part at all:
/// they are never pruned (they are rare, and the user deletes them), and they neither
/// push out nor stand in for a healthy one.
fn beyond_retention(mut list: Vec<StoredBackup>, keep: usize, protect: &[&str], id_of: impl Fn(&StoredBackup) -> &str) -> Vec<StoredBackup> {
    newest_first(&mut list);
    list.retain(|b| !b.meta.pinned && !b.meta.incomplete);
    let mut newest_per_pc: Vec<&str> = Vec::new();
    let mut pcs_seen: Vec<Option<&str>> = Vec::new();
    for b in list.iter().filter(|b| group_of(b.meta.kind) == Group::Ordinary) {
        let pc = b.meta.machine.as_ref().map(|m| m.id.as_str());
        if !pcs_seen.contains(&pc) {
            pcs_seen.push(pc);
            newest_per_pc.push(id_of(b));
        }
    }
    let kept = |b: &StoredBackup| protect.contains(&id_of(b)) || (group_of(b.meta.kind) == Group::Ordinary && newest_per_pc.contains(&id_of(b)));
    let mut doomed = Vec::new();
    for (which, room) in [(Group::Ordinary, keep.max(1)), (Group::Safety, SAFETY_BACKUPS_KEPT), (Group::Session, SESSION_BACKUPS_KEPT)] {
        let group: Vec<&StoredBackup> = list.iter().filter(|b| group_of(b.meta.kind) == which).collect();
        let protected = group.iter().filter(|b| kept(b)).count();
        doomed.extend(group.into_iter().filter(|b| !kept(b)).skip(room.saturating_sub(protected)).cloned());
    }
    doomed
}

/// Delete everything beyond retention at the destination, then any blob no remaining
/// backup needs. Best effort. With `view` (what this same operation listed and has kept
/// up to date) the backups are not listed again, and the view is kept up to date.
fn prune(
    provider: &dyn BackupProvider,
    queue: Option<&PendingQueue>,
    caches: Option<&Caches>,
    key: &str,
    keep: usize,
    protect: &[&str],
    mut view: Option<&mut RemoteView>,
) {
    let mut list = match view.as_deref() {
        Some(v) => v.backups.clone(),
        None => match provider.list(key) {
            Ok(list) => list,
            Err(_) => return,
        },
    };
    // Which PC made each backup, for those whose listing does not say (Drive backups
    // stored before it did): from their lists of files, where this PC has kept them.
    if let Some(cache) = caches.map(|c| &c.manifests) {
        for b in list.iter_mut().filter(|b| b.meta.machine.is_none() && b.is_snapshot()) {
            b.meta.machine = cache.get(key, &b.id, &b.file_name, &b.meta.hash).and_then(|m| m.machine);
        }
    }
    let mut removed_snapshot = false;
    for old in beyond_retention(list.clone(), keep, protect, |b| &b.id) {
        if provider.remove(key, &old.id).is_ok() {
            if let Some(v) = view.as_deref_mut() {
                v.backups.retain(|b| b.id != old.id);
            }
            list.retain(|b| b.id != old.id);
            removed_snapshot |= old.is_snapshot();
        }
    }
    if removed_snapshot {
        // Everything this operation knows to be stored counts, even if the destination
        // does not list it yet; only what it stored itself is still shown if unlisted.
        let uploaded = view.as_deref().map(RemoteView::uploaded_backups).unwrap_or_default();
        let at = view.as_deref().map_or_else(Instant::now, |v| v.listed_at);
        let mut known: Vec<(StoredBackup, Instant)> = list.iter().map(|b| (b.clone(), at)).collect();
        known.extend(view.as_deref().map(|v| v.kept.clone()).unwrap_or_default());
        match collect_garbage_with(provider, queue, key, caches, &uploaded, &known) {
            Ok((_, fresh)) => {
                if let Some(v) = view {
                    *v = fresh;
                }
            }
            Err(_) => {
                if let Some(v) = view {
                    v.spoil();
                }
            }
        }
    }
}

/// Blobs that arrived at the destination less than this long ago are never collected,
/// whatever the listings say: another PC may be storing a backup that needs them, its
/// list of files not there yet, or a listing may not show a backup just stored.
pub const BLOB_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static GRACE_FOR_TESTS: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// Tests: [`BLOB_GRACE`] for garbage collected on this thread. In test builds it is
/// zero unless set, so that tests can watch blobs being collected.
#[cfg(any(test, feature = "test-support"))]
pub fn set_blob_grace_for_this_thread(grace: Duration) {
    GRACE_FOR_TESTS.with(|g| g.set(grace));
}

fn blob_grace() -> Duration {
    #[cfg(any(test, feature = "test-support"))]
    {
        GRACE_FOR_TESTS.with(|g| g.get())
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        BLOB_GRACE
    }
}

/// Old enough to be collected if nothing needs it. A blob whose arrival is unknown, or
/// dated in the future (a clock out of step), is not.
fn old_enough(blob: &StoredBlob, now: SystemTime) -> bool {
    blob.stored_at.is_some_and(|at| now.duration_since(at).is_ok_and(|age| age >= blob_grace()))
}

/// Delete the destination's blobs of this game that no backup needs any more: not one
/// stored there, and not one waiting in the local queue. Runs under the game's lock, so
/// no backup can meanwhile count on a blob it is about to delete. If any backup's list
/// of files cannot be read (or anything there that looks like one), nothing is deleted.
/// Blobs stored in the last [`BLOB_GRACE`] are kept. Returns how many were deleted.
pub fn collect_garbage(provider: &dyn BackupProvider, queue: Option<&PendingQueue>, key: &str) -> Result<usize> {
    collect_garbage_with(provider, queue, key, None, &[], &[]).map(|(removed, _)| removed)
}

/// How long after a clean-up stopped by an unreadable backup file it is tried again.
const BLOCKED_RETRY: Duration = Duration::from_secs(60 * 60);

/// [`collect_garbage`], taking manifests from `caches` where it has them. `uploaded`
/// (backups this process has just stored, listed yet or not) and `known` (backups
/// listed lately, perhaps gone since) count as needing their blobs too. Also returns what
/// the destination holds afterwards: what it lists, plus `uploaded`; never `known`, so a
/// backup deleted elsewhere does not come back. Always lists the destination afresh:
/// deciding on an older listing could delete a blob a backup stored since needs.
///
/// Whatever is left for later (blobs too new to collect, or the whole clean-up when it
/// could not finish) is marked in `caches` ([`CleanupMarks`]), so that it is come back
/// to once it is due.
fn collect_garbage_with(
    provider: &dyn BackupProvider,
    queue: Option<&PendingQueue>,
    key: &str,
    caches: Option<&Caches>,
    uploaded: &[StoredBackup],
    known: &[(StoredBackup, Instant)],
) -> Result<(usize, RemoteView)> {
    let result = collect_garbage_inner(provider, queue, key, caches.map(|c| &c.manifests), uploaded, known);
    if let Some(caches) = caches {
        let now = SystemTime::now();
        match &result {
            Ok((_, _, next)) => caches.cleanup.done(key, *next),
            Err(Error::UnreadableBackup(file)) => caches.cleanup.failed(key, now, now + BLOCKED_RETRY, Some(file)),
            Err(_) => caches.cleanup.failed(key, now, now, None),
        }
    }
    result.map(|(removed, view, _)| (removed, view))
}

/// Run the game's clean-up if an earlier one left something for later and that time has
/// come (see [`CleanupMarks`]). Returns how many blobs were deleted; `None` when nothing
/// was due. Same rules as every clean-up: the grace period and the strict listing.
///
/// `uploaded`: backups this process has just stored, counted as needing their blobs
/// even if the destination does not list them yet; so are the backups of the game's
/// remembered listing, though those are shown again only if still listed. A listing
/// that lags behind (Drive's can) must never get a blob deleted that a backup just
/// stored counts on.
pub fn collect_garbage_if_due(ctx: &BackupContext, key: &str, now: SystemTime, uploaded: &[StoredBackup]) -> Result<Option<usize>> {
    let Some(caches) = ctx.caches else { return Ok(None) };
    if !caches.cleanup.due(key, now) {
        return Ok(None);
    }
    let known = ctx.views.map(|v| v.backups_of(key)).unwrap_or_default();
    ctx.forget(key);
    let (removed, view) = collect_garbage_with(ctx.provider, ctx.queue, key, Some(caches), uploaded, &known)?;
    ctx.remember(key, &view);
    Ok(Some(removed))
}

/// [`collect_garbage_with`] itself; also returns when the first blob it had to leave for
/// being too new becomes old enough.
fn collect_garbage_inner(
    provider: &dyn BackupProvider,
    queue: Option<&PendingQueue>,
    key: &str,
    manifests: Option<&ManifestCache>,
    uploaded: &[StoredBackup],
    known: &[(StoredBackup, Instant)],
) -> Result<(usize, RemoteView, Option<SystemTime>)> {
    let _lock = lock_game(key);
    let mut needed = match queue {
        Some(queue) => queue.needed_blobs(key)?,
        None => Default::default(),
    };
    let listed_at = Instant::now();
    let (mut backups, unlisted) = provider.list_for_cleanup(key)?;
    needed.extend(unlisted);
    let mut shown_uploaded = Vec::new();
    for b in uploaded.iter().filter(|b| !b.id.starts_with(PENDING_PREFIX)) {
        if !backups.iter().any(|x| x.id == b.id) {
            backups.push(b.clone());
        }
        shown_uploaded.push(b.id.clone());
    }
    // Listed lately but not now: perhaps not listed yet, perhaps deleted since. Their
    // blobs are kept (and they are remembered as kept), but they are not shown.
    let mut unlisted: Vec<(&StoredBackup, Instant)> = Vec::new();
    for (b, at) in known {
        if !b.id.starts_with(PENDING_PREFIX) && b.is_snapshot() && !backups.iter().any(|x| x.id == b.id) && !unlisted.iter().any(|(x, _)| x.id == b.id) {
            unlisted.push((b, *at));
        }
    }
    let mut kept = Vec::new();
    let snapshots: Vec<&StoredBackup> = backups.iter().filter(|b| b.is_snapshot()).collect();
    let mut scratch: Option<TempDir> = None;
    for (b, seen) in snapshots.iter().map(|b| (*b, None)).chain(unlisted.iter().map(|(b, at)| (*b, Some(*at)))) {
        let listed = seen.is_none();
        let manifest = match manifests.and_then(|c| c.get(key, &b.id, &b.file_name, &b.meta.hash)) {
            Some(m) => m,
            None => {
                let dir = match &scratch {
                    Some(dir) => dir.0.clone(),
                    None => {
                        let dir = std::env::temp_dir().join(format!("fireplace-gc-{}", random_hex(6)));
                        fs::create_dir_all(&dir)?;
                        scratch = Some(TempDir(dir.clone()));
                        dir
                    }
                };
                let path = dir.join("manifest.json");
                match provider.download(key, &b.id, &path) {
                    Ok(()) => {}
                    // Deleted since it was listed: none of its blobs need keeping for it.
                    Err(e) if !listed && e.is_not_found() => continue,
                    Err(e) => return Err(e),
                }
                // A list of files that cannot be read might need any blob: name it, so it can be dealt with.
                let m = snapshot::read_snapshot(&path).map_err(|_| Error::UnreadableBackup(format!("{key}/{}", b.file_name)))?;
                if let Some(c) = manifests {
                    c.put(key, &b.id, &b.file_name, &path);
                }
                m
            }
        };
        needed.extend(manifest.blob_hashes());
        if let Some(at) = seen {
            kept.push((b.clone(), at));
        }
    }
    if let Some(c) = manifests {
        let all = snapshots.iter().copied().chain(unlisted.iter().map(|(b, _)| *b));
        c.keep_only(key, &all.map(|b| (b.id.clone(), b.file_name.clone())).collect::<Vec<_>>());
    }
    let mut blobs: BTreeMap<String, StoredBlob> = BTreeMap::new();
    let mut unneeded = Vec::new();
    let now = SystemTime::now();
    // When the first unneeded blob left for being too new can go.
    let mut next: Option<SystemTime> = None;
    for blob in provider.list_blobs(key)? {
        if needed.contains(&blob.hash) {
            blobs.insert(blob.hash.clone(), blob);
        } else if !old_enough(&blob, now) {
            // Arrival unknown: it is never collected, so nothing to come back for.
            if let Some(due) = blob.stored_at.and_then(|at| at.checked_add(blob_grace())) {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
            blobs.insert(blob.hash.clone(), blob);
        } else {
            unneeded.push(blob);
        }
    }
    let mut removed = 0;
    if !unneeded.is_empty() {
        // Any listing of blobs taken before now may name blobs that are about to go.
        snapshot::bump_gc_generation(key);
        for blob in unneeded {
            if provider.remove_blob(key, &blob).is_ok() {
                removed += 1;
            } else {
                // Probably still there: tried again next time.
                next = Some(next.map_or(now, |n| n.min(now)));
                blobs.insert(blob.hash.clone(), blob);
            }
        }
    }
    Ok((removed, RemoteView { backups, blobs, generation: snapshot::gc_generation(key), listed_at, uploaded: shown_uploaded, kept }, next))
}

/// The local queue is held to the same retention, so it cannot grow without limit
/// while the destination stays away. Call with the game locked, and collect the queue's
/// garbage afterwards.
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

/// What the destination holds for one game, listed in one go: its backups and the
/// content blobs of its incremental backups. One listing serves a whole operation (a
/// backup, its upload and its pruning; a restore and its safety backup), and is kept up
/// to date by what that operation stores and deletes.
#[derive(Debug, Clone)]
pub struct RemoteView {
    pub backups: Vec<StoredBackup>,
    /// Blob hash -> the stored blob.
    pub blobs: BTreeMap<String, StoredBlob>,
    /// [`snapshot::gc_generation`] when the listing began.
    generation: u64,
    listed_at: Instant,
    /// The ids of backups this process stored into this view (see [`Self::stored`]): the
    /// only backups a listing may show that the destination did not list itself.
    uploaded: Vec<String>,
    /// Backups listed lately (when, with each) that this listing does not show: perhaps
    /// not listed yet, perhaps deleted elsewhere. A clean-up keeps their blobs for a few
    /// minutes more ([`LISTING_MAX_AGE`]); they are never shown.
    kept: Vec<(StoredBackup, Instant)>,
}

impl Default for RemoteView {
    fn default() -> Self {
        RemoteView { backups: Vec::new(), blobs: BTreeMap::new(), generation: 0, listed_at: Instant::now(), uploaded: Vec::new(), kept: Vec::new() }
    }
}

impl RemoteView {
    /// No garbage has been collected for the game since the listing, so every blob it
    /// names is still there (as far as this app knows).
    fn current(&self, key: &str) -> bool {
        self.generation == snapshot::gc_generation(key)
    }

    /// From now on, never counted on.
    fn spoil(&mut self) {
        self.generation = u64::MAX;
    }

    fn sizes(&self) -> BTreeMap<String, u64> {
        self.blobs.iter().map(|(h, b)| (h.clone(), b.size)).collect()
    }

    fn stored(&mut self, backup: &StoredBackup) {
        self.backups.retain(|b| b.id != backup.id);
        self.backups.push(backup.clone());
        if !self.uploaded.contains(&backup.id) {
            self.uploaded.push(backup.id.clone());
        }
    }

    /// The backups this process stored into this view.
    fn uploaded_backups(&self) -> Vec<StoredBackup> {
        self.backups.iter().filter(|b| self.uploaded.contains(&b.id)).cloned().collect()
    }
}

/// List the game's backups and blobs at the destination.
pub fn remote_view(provider: &dyn BackupProvider, key: &str) -> Result<RemoteView> {
    let generation = snapshot::gc_generation(key);
    let listed_at = Instant::now();
    let backups = provider.list(key)?;
    let blobs = provider.list_blobs(key)?.into_iter().map(|b| (b.hash.clone(), b)).collect();
    Ok(RemoteView { backups, blobs, generation, listed_at, uploaded: Vec::new(), kept: Vec::new() })
}

/// The blobs a new backup may count on being at the destination. Call with the game
/// locked. If garbage was collected since the listing was taken, it may name blobs that
/// are gone, so then none are counted on (they are simply kept locally once more).
fn trusted_blobs(view: &RemoteView, key: &str) -> BTreeMap<String, u64> {
    if view.current(key) {
        view.sizes()
    } else {
        BTreeMap::new()
    }
}

/// A finished snapshot, with its new blobs written, and everything known about it.
struct Built {
    file_name: String,
    manifest: SnapshotManifest,
    skipped_links: Vec<String>,
}

enum Build {
    /// Nothing to store: no save files, or nothing changed.
    Skipped(BackupOutcome),
    Built(Built),
}

/// A save file as a backup found it.
#[derive(Debug, Clone)]
struct CurrentFile {
    /// Index of the game's save folder it is in.
    source_index: u32,
    abs: PathBuf,
    /// Path inside its save folder, forward slashes.
    rel: String,
    size: u64,
    sha256: String,
    /// What identified the file when it was read; `None` unless it was the same before
    /// and after the read (and Windows could say).
    stamp: Option<FileStamp>,
    modified: Option<SystemTime>,
    /// The file looked the same before and after it was read: the same stamp, or where
    /// the volume gives none (FAT, exFAT), the same size and last-write time.
    steady: bool,
}

/// One file of a backup being built.
struct Hashed<'e> {
    e: &'e archive::FileEntry,
    size: u64,
    hash: String,
    modified_ms: Option<i64>,
    modified: Option<SystemTime>,
    stamp: Option<FileStamp>,
    steady: bool,
}

/// Snapshot the game's save folders, unless nothing changed compared with `existing`
/// (everything already stored for the game, at the destination and in the queue).
/// Files whose content is in `known` (at the destination) or already in `store` are
/// not stored again; every other file is compressed into `store` as a new blob.
///
/// Files are read as little as possible: one whose remembered hash still applies (see
/// [`crate::hashcache`]) is not read at all, and one known to have changed since is
/// compressed into `store` in the same pass that hashes it. A safety or pre-update
/// backup uses no remembered hash: it reads every file, and then compresses only what is not stored
/// yet. `current`, if given, receives every file as it was read.
#[allow(clippy::too_many_arguments)]
fn build(
    ctx: &BackupContext,
    game: &Game,
    kind: BackupKind,
    now: DateTime<Utc>,
    existing: &mut [StoredBackup],
    store: &Path,
    known: &BTreeMap<String, u64>,
    current: Option<&mut Vec<CurrentFile>>,
) -> Result<Build> {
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
    let mut hashes = match ctx.caches {
        // Safety-like backups (before a restore, before a game update) read every byte.
        Some(caches) if !kind.is_safety_like() => Some(caches.hashes.load(key)),
        _ => None,
    };
    fs::create_dir_all(store)?;

    // First pass: every file's hash, enough to tell "nothing changed" and which files
    // the destination already has.
    let report = ctx.report(Stage::Zipping);
    let listed: u64 = entries.iter().map(|e| e.size).sum();
    let mut read = 0u64;
    report(0, listed);
    let mut hashed: Vec<Hashed> = Vec::with_capacity(entries.len());
    for e in &entries {
        let mut file = match fs::File::open(&e.abs) {
            Ok(f) => f,
            // Deleted since it was listed: the backup simply does not contain it.
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let before = FileStamp::of(&file).ok();
        let looks = |file: &fs::File| file.metadata().ok().map(|m| (m.len(), m.modified().ok()));
        let looked = looks(&file);
        let modified = looked.and_then(|(_, m)| m);
        let modified_ms = modified.and_then(snapshot::modified_ms);
        if let (Some(cache), Some(stamp)) = (hashes.as_mut(), before) {
            if let Some(hash) = cache.get(&stamp) {
                read += stamp.size;
                report(read, listed.max(read));
                hashed.push(Hashed { e, size: stamp.size, hash, modified_ms, modified, stamp: Some(stamp), steady: true });
                continue;
            }
        }
        let mut progress = |n: u64| {
            read += n;
            report(read, listed.max(read));
        };
        // A file known to have changed since it was last read most likely holds new
        // content: compressed as it is hashed, so it is read once. Anything else is only
        // hashed, and compressed later if it turns out to be new.
        let changed = matches!((&hashes, before), (Some(cache), Some(stamp)) if cache.knows_file(&stamp));
        let (size, hash) = if changed {
            let w = snapshot::write_blob_from(&mut file, store, &mut progress)?;
            (w.size, w.hash)
        } else {
            snapshot::hash_reader(&mut file, &mut progress)?
        };
        let after = FileStamp::of(&file).ok();
        if let (Some(cache), Some(b), Some(a)) = (hashes.as_mut(), before, after) {
            cache.put(&b, &a, &hash);
        }
        let stamp = before.filter(|b| after == Some(*b));
        let steady = match before {
            Some(_) => stamp.is_some(),
            None => looked.is_some_and(|(len, _)| len == size) && looks(&file) == looked,
        };
        hashed.push(Hashed { e, size, hash, modified_ms, modified, stamp, steady });
    }
    let outcome = finish_build(ctx, game, kind, now, existing, store, known, &collected.skipped_links, skipped_links, &mut hashed, &mut hashes, read);
    if let (Some(caches), Some(hashes)) = (ctx.caches, hashes) {
        let _ = caches.hashes.save(key, hashes);
    }
    if let Some(current) = current {
        current.extend(hashed.iter().map(|h| CurrentFile {
            source_index: h.e.source_index,
            abs: h.e.abs.clone(),
            rel: h.e.rel.clone(),
            size: h.size,
            sha256: h.hash.clone(),
            stamp: h.stamp,
            modified: h.modified,
            steady: h.steady,
        }));
    }
    outcome
}

/// The rest of [`build`], once every file has a hash.
#[allow(clippy::too_many_arguments)]
fn finish_build(
    ctx: &BackupContext,
    game: &Game,
    kind: BackupKind,
    now: DateTime<Utc>,
    existing: &mut [StoredBackup],
    store: &Path,
    known: &BTreeMap<String, u64>,
    links: &[archive::SkippedLink],
    skipped_links: Vec<String>,
    hashed: &mut [Hashed],
    hashes: &mut Option<GameHashes>,
    read: u64,
) -> Result<Build> {
    let key = game.backup_key.as_str();
    let nothing = |skipped_links: Vec<String>| BackupOutcome {
        state: BackupState::Skipped,
        message: format!("No save files found in the save folders yet.{}", links_note(skipped_links.len())),
        backup: None,
        queue_reason: None,
        skipped_links,
    };
    let quick: Vec<SnapshotFile> = hashed
        .iter()
        .map(|h| SnapshotFile { source: h.e.source_index, path: h.e.rel.clone(), size: h.size, sha256: h.hash.clone(), modified_ms: None })
        .collect();
    if quick.is_empty() {
        return Ok(Build::Skipped(nothing(skipped_links)));
    }
    let quick_hash = snapshot::content_hash(&quick);
    newest_first(existing);
    let unchanged = match kind {
        // A safety copy is only needed if this exact state is not stored anywhere yet.
        BackupKind::Safety | BackupKind::PreUpdate => existing.iter().find(|b| b.meta.hash == quick_hash),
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

    // Second pass: only the files whose content is not stored anywhere yet (nor was
    // just compressed) are read again, and compressed into new blobs.
    let local = snapshot::list_blob_dir(store)?;
    let fresh: u64 = hashed.iter().filter(|h| !known.contains_key(&h.hash) && !local.contains_key(&h.hash)).map(|h| h.size).sum();
    let report = ctx.report(Stage::Zipping);
    let total = read + fresh;
    let mut done = read;
    let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
    let mut files = Vec::with_capacity(hashed.len());
    for h in hashed.iter_mut() {
        let have = sizes.get(&h.hash).or_else(|| known.get(&h.hash)).or_else(|| local.get(&h.hash)).copied();
        if let Some(stored) = have {
            sizes.insert(h.hash.clone(), stored);
            files.push(SnapshotFile { source: h.e.source_index, path: h.e.rel.clone(), size: h.size, sha256: h.hash.clone(), modified_ms: h.modified_ms });
            continue;
        }
        let written = snapshot::write_blob(&h.e.abs, store, &mut |n| {
            done += n;
            report(done, total.max(done));
        })?;
        let Some(w) = written else { continue };
        // The hash and size are those of the bytes actually stored. If they differ from
        // the first pass, the file changed since, or was not what was remembered.
        if w.hash != h.hash {
            if let (Some(cache), Some(stamp)) = (hashes.as_mut(), h.stamp) {
                cache.forget(&stamp);
            }
            h.stamp = None;
            h.steady = false;
            h.hash = w.hash.clone();
            h.size = w.size;
        }
        sizes.insert(w.hash.clone(), w.stored);
        files.push(SnapshotFile { source: h.e.source_index, path: h.e.rel.clone(), size: w.size, sha256: w.hash, modified_ms: w.modified_ms });
    }
    if files.is_empty() {
        return Ok(Build::Skipped(nothing(skipped_links)));
    }

    let tokens = ctx.known.token_env(game_dir(game).as_deref());
    let mut manifest = SnapshotManifest {
        base: BackupManifest {
            format_version: snapshot::FORMAT_VERSION,
            app: APP_TAG.into(),
            game_id: game.id.clone(),
            game_name: game.name.clone(),
            backup_key: key.to_string(),
            created_at: iso(now),
            kind,
            sources: game
                .save_folders
                .iter()
                .enumerate()
                .map(|(i, dir)| ManifestSource { index: i as u32, path: tokens.tokenize(dir), file_count: 0, total_bytes: 0 })
                .collect(),
            file_count: files.len() as u64,
            total_bytes: files.iter().map(|f| f.size).sum(),
            hash: snapshot::content_hash(&files),
            skipped_links: links.iter().map(|l| format!("{}/{}", l.source_index, l.rel)).collect(),
        },
        stored_bytes: sizes.values().sum(),
        added_bytes: sizes.iter().filter(|(h, _)| !known.contains_key(*h)).map(|(_, s)| s).sum(),
        machine: ctx.machine.cloned(),
        files,
    };
    for f in &manifest.files {
        if let Some(s) = manifest.base.sources.iter_mut().find(|s| s.index == f.source) {
            s.file_count += 1;
            s.total_bytes += f.size;
        }
    }
    let hash = manifest.base.hash.clone();
    let stamp = now.format("%Y%m%dT%H%M%SZ");
    let short = &hash[..8.min(hash.len())];
    let mut file_name = format!("{stamp}_{}_{short}{SNAPSHOT_SUFFIX}", kind.as_str());
    if existing.iter().any(|b| b.file_name == file_name) {
        file_name = format!("{stamp}_{}_{short}-{}{SNAPSHOT_SUFFIX}", kind.as_str(), random_hex(2));
    }
    Ok(Build::Built(Built { file_name, manifest, skipped_links }))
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

/// Record a built snapshot in the local queue (its new blobs are already in the queue's
/// blob folder), and (with `prune`) hold the queue to retention. Call with the game locked.
fn enqueue(ctx: &BackupContext, queue: &PendingQueue, key: &str, built: &Built, prune: bool) -> Result<StoredBackup> {
    let path = queue.path(key, &built.file_name)?;
    // Which destination's files it counts on, before it is in the queue at all: an upload
    // round must never find it without.
    if let Some(destination) = ctx.destination {
        queue.set_destination(key, &built.file_name, destination)?;
    }
    if let Err(e) = built.manifest.to_json().and_then(|json| write_atomic(&path, json.as_bytes())) {
        let _ = queue.remove(key, &built.file_name);
        return Err(e);
    }
    if prune {
        prune_queue(queue, key, ctx.retention, &[&built.file_name]);
    }
    Ok(StoredBackup {
        id: format!("{PENDING_PREFIX}{}", built.file_name),
        file_name: built.file_name.clone(),
        size_bytes: built.manifest.stored_bytes,
        meta: built.manifest.meta(),
    })
}

/// Send a snapshot: first every blob it needs that the destination does not have
/// (taken from `blob_dir`), then its manifest, which is rewritten on the way to say how
/// much it really took. A manifest is never stored before all of its blobs are.
///
/// What the destination has is taken from `view` (listed by this same operation) unless
/// garbage was collected since, and then listed again; `view` is kept up to date. Right
/// before the manifest goes up, the blobs it counts on without having sent them are
/// listed once more: another PC's clean-up may have removed one since the listing.
#[allow(clippy::too_many_arguments)]
fn upload_snapshot(
    provider: &dyn BackupProvider,
    key: &str,
    file_name: &str,
    manifest_path: &Path,
    blob_dir: &Path,
    progress: &dyn Fn(u64, u64),
    mut view: Option<&mut RemoteView>,
    manifests: Option<&ManifestCache>,
    note: Option<BackupNote>,
) -> Result<StoredBackup> {
    let mut manifest = snapshot::read_snapshot(manifest_path)?;
    let needed = manifest.blob_hashes();
    let mut listed_here = false;
    let remote: BTreeMap<String, u64> = match view.as_deref_mut() {
        Some(v) if v.current(key) => v.sizes(),
        _ => {
            listed_here = true;
            let generation = snapshot::gc_generation(key);
            let listed: BTreeMap<String, StoredBlob> = provider.list_blobs(key)?.into_iter().map(|b| (b.hash.clone(), b)).collect();
            let sizes = listed.iter().map(|(h, b)| (h.clone(), b.size)).collect();
            if let Some(v) = view.as_deref_mut() {
                v.blobs = listed;
                v.generation = generation;
            }
            sizes
        }
    };
    let local_or_missing = |hashes: &mut dyn Iterator<Item = &String>| -> Result<Vec<(String, PathBuf)>> {
        let mut send = Vec::new();
        let mut missing = 0usize;
        for hash in hashes {
            let local = blob_dir.join(hash);
            if local.is_file() {
                send.push((hash.clone(), local));
            } else {
                missing += 1;
            }
        }
        if missing > 0 {
            return Err(Error::MissingBlobs(format!(
                "This backup cannot be sent yet: {missing} of the files it needs are neither on this PC nor in {} any more (another PC's clean-up may have removed them). It stays on this PC; Fireplace tries to put it right, by finding those files in the saves as they are now or, failing that, by backing the saves up again and keeping this one as incomplete.",
                provider.label()
            )));
        }
        Ok(send)
    };
    let send = local_or_missing(&mut needed.iter().filter(|h| !remote.contains_key(*h)))?;
    let mut sent = provider.upload_blobs(key, &send, progress)?;
    let mut remote = remote;
    let counted_on: Vec<&String> = needed.iter().filter(|h| !sent.iter().any(|b| &b.hash == *h)).collect();
    if !counted_on.is_empty() && (!listed_here || !send.is_empty()) {
        let generation = snapshot::gc_generation(key);
        let listed: BTreeMap<String, StoredBlob> = provider.list_blobs(key)?.into_iter().map(|b| (b.hash.clone(), b)).collect();
        let resend = local_or_missing(&mut counted_on.into_iter().filter(|h| !listed.contains_key(*h)))?;
        remote = listed.iter().map(|(h, b)| (h.clone(), b.size)).collect();
        if let Some(v) = view.as_deref_mut() {
            v.blobs = listed;
            v.generation = generation;
        }
        if !resend.is_empty() {
            sent.extend(provider.upload_blobs(key, &resend, progress)?);
        }
    }
    if let Some(v) = view.as_deref_mut() {
        v.blobs.extend(sent.iter().map(|b| (b.hash.clone(), b.clone())));
    }
    let mut sizes: BTreeMap<String, u64> = remote.into_iter().filter(|(h, _)| needed.contains(h)).collect();
    manifest.added_bytes = sent.iter().map(|b| b.size).sum();
    sizes.extend(sent.into_iter().map(|b| (b.hash, b.size)));
    manifest.stored_bytes = sizes.values().sum();
    write_atomic(manifest_path, manifest.to_json()?.as_bytes())?;
    let mut meta = manifest.meta();
    if let Some(note) = note {
        meta.pinned = note.pinned;
        meta.label = note.label;
    }
    let stored = provider.upload(key, file_name, manifest_path, &meta)?;
    if let Some(cache) = manifests {
        cache.put(key, &stored.id, file_name, manifest_path);
    }
    if let Some(v) = view {
        v.stored(&stored);
    }
    Ok(stored)
}

/// Send one queued backup (a snapshot, or a zip queued by an earlier version).
fn upload_queued(
    provider: &dyn BackupProvider,
    queue: &PendingQueue,
    key: &str,
    item: &StoredBackup,
    progress: &dyn Fn(u64, u64),
    view: Option<&mut RemoteView>,
    manifests: Option<&ManifestCache>,
) -> Result<StoredBackup> {
    let path = queue.path(key, &item.file_name)?;
    if item.is_snapshot() {
        let note = (item.meta.pinned || !item.meta.label.is_empty()).then(|| BackupNote { pinned: item.meta.pinned, label: item.meta.label.clone() });
        upload_snapshot(provider, key, &item.file_name, &path, &queue.blobs_dir(key)?, progress, view, manifests, note)
    } else {
        let stored = provider.upload_reporting(key, &item.file_name, &path, &item.meta, progress)?;
        if let Some(v) = view {
            v.stored(&stored);
        }
        Ok(stored)
    }
}

/// Take a backup that is now stored at the destination out of the queue, with any
/// queued blobs nothing else needs.
fn finish_queued(queue: &PendingQueue, key: &str, file_name: &str) {
    let _lock = lock_game(key);
    let _ = queue.remove(key, file_name);
    let _ = queue.collect_garbage(key);
}

/// Snapshot the game's save folders and store the result, unless nothing changed since
/// the latest backup. If the destination cannot be reached, or none is set up yet, and a
/// queue is configured, the backup is kept locally and the outcome is `queued`.
pub fn create_backup(ctx: &BackupContext, game: &Game, kind: BackupKind, now: DateTime<Utc>) -> Result<BackupOutcome> {
    let key = game.backup_key.as_str();
    ctx.forget(key);
    let remote = if game.save_folders.is_empty() { Ok(RemoteView::default()) } else { remote_view(ctx.provider, key) };
    let (outcome, view) = create_backup_with(ctx, game, kind, now, true, remote, None)?;
    if let Some(view) = view {
        ctx.remember(key, &view);
    }
    Ok(outcome)
}

/// [`create_backup`] given the destination's listing (or why it could not be listed),
/// optionally without pruning, and telling `current` every file as it was read. Also
/// returns the listing as it stands afterwards, when the destination was reached.
fn create_backup_with(
    ctx: &BackupContext,
    game: &Game,
    kind: BackupKind,
    now: DateTime<Utc>,
    prune_after: bool,
    remote: Result<RemoteView>,
    current: Option<&mut Vec<CurrentFile>>,
) -> Result<(BackupOutcome, Option<RemoteView>)> {
    let key = game.backup_key.as_str();
    if ctx.queue.is_some() {
        return match prepare_inner(ctx, game, kind, now, remote, current, prune_after, &[])? {
            (Prepared::Skipped(outcome), view) => Ok((outcome, view)),
            (Prepared::Queued(queued), _) => send_queued_inner(ctx, key, queued, prune_after),
        };
    }
    // No queue: build in scratch and send straight away; any failure is the caller's.
    let mut view = remote?;
    let mut existing = view.backups.clone();
    fs::create_dir_all(ctx.work_dir)?;
    let scratch = TempDir(ctx.work_dir.join(format!("build-{}", random_hex(8))));
    let blobs = scratch.0.join(BLOBS_DIR);
    // Held to the end: nothing else knows about this snapshot until its manifest is stored.
    let lock = lock_game(key);
    let known = trusted_blobs(&view, key);
    let built = match build(ctx, game, kind, now, &mut existing, &blobs, &known, current)? {
        Build::Skipped(outcome) => return Ok((outcome, Some(view))),
        Build::Built(built) => built,
    };
    let manifest_path = scratch.0.join(&built.file_name);
    write_atomic(&manifest_path, built.manifest.to_json()?.as_bytes())?;
    let stored = upload_snapshot(ctx.provider, key, &built.file_name, &manifest_path, &blobs, &ctx.report(Stage::Uploading), Some(&mut view), ctx.manifests(), None)?;
    drop(lock);
    if prune_after {
        prune(ctx.provider, None, ctx.caches, key, ctx.retention, &[&stored.id], Some(&mut view));
    }
    Ok((uploaded_outcome(ctx.provider.label(), &stored, built.skipped_links), Some(view)))
}

/// The first half of a backup, for callers that must not hold a game up while its
/// backup uploads: the snapshot is built and put in the local queue, and that is all.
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
    /// What the destination listed, for sending and pruning without listing it again.
    view: Option<RemoteView>,
}

/// Build the snapshot and queue it locally. `remote` is what the destination listed for
/// this game a moment ago (see [`remote_view`]), or why it could not: it is fetched by
/// the caller so that no network call happens in here. Only the blobs the destination
/// did not list are written to the queue. Needs a queue.
pub fn prepare_backup(ctx: &BackupContext, game: &Game, kind: BackupKind, now: DateTime<Utc>, remote: Result<RemoteView>) -> Result<Prepared> {
    let key = game.backup_key.as_str();
    ctx.forget(key);
    let (prepared, view) = prepare_inner(ctx, game, kind, now, remote, None, true, &[])?;
    if let Some(view) = view {
        ctx.remember(key, &view);
    }
    Ok(prepared)
}

/// [`prepare_backup`]; a skipped backup also hands back the listing. Without
/// `prune_after`, nothing already queued is pruned (a restore of a queued backup is
/// under way: until it is over, every queued backup must stay). Queued backups named in
/// `besides` (and any marked incomplete) do not count as holding the saves already.
#[allow(clippy::too_many_arguments)]
fn prepare_inner(
    ctx: &BackupContext,
    game: &Game,
    kind: BackupKind,
    now: DateTime<Utc>,
    remote: Result<RemoteView>,
    current: Option<&mut Vec<CurrentFile>>,
    prune_after: bool,
    besides: &[String],
) -> Result<(Prepared, Option<RemoteView>)> {
    let key = game.backup_key.as_str();
    let queue = ctx.queue.ok_or_else(|| Error::Other("There is no local queue to keep the backup in.".into()))?;
    let (view, cause) = match remote {
        Ok(view) => (Some(view), None),
        Err(e) if e.is_destination_failure() => (None, Some(e)),
        Err(e) => return Err(e),
    };
    let mut existing = view.as_ref().map(|v| v.backups.clone()).unwrap_or_default();
    // A queued backup that will never be sent whole does not hold the saves.
    existing.extend(pending_for(ctx, key).into_iter().filter(|b| !b.meta.incomplete && !besides.contains(&b.file_name)));
    // From choosing which blobs to count on until the snapshot is in the queue (where
    // garbage collection sees it), nothing may be collected.
    let lock = lock_game(key);
    let known = view.as_ref().map(|v| trusted_blobs(v, key)).unwrap_or_default();
    // A backup taken while the game runs is only kept if not one save file changed
    // while it was being read: otherwise it could hold half of a save.
    let mut read = Vec::new();
    let recheck = kind == BackupKind::Session && current.is_none();
    let current = if recheck { Some(&mut read) } else { current };
    let started = SystemTime::now();
    let built = build(ctx, game, kind, now, &mut existing, &queue.blobs_dir(key)?, &known, current);
    // Not one file written since the reading began (a game writes a save as several
    // files; one changed half-way would make the set inconsistent), and each file still
    // exactly as it was read.
    let quiet = |read: &[CurrentFile]| read.iter().all(|c| c.modified.is_some_and(|m| m < started)) && still_as_read(read, &game_folders(game));
    let built = match built {
        Ok(Build::Built(_)) if recheck && !quiet(&read) => Ok(Build::Skipped(BackupOutcome {
            state: BackupState::Skipped,
            message: "Not backed up just now: the game was writing its saves while they were read. Fireplace tries again later.".into(),
            backup: None,
            queue_reason: None,
            skipped_links: Vec::new(),
        })),
        other => other,
    };
    let prepared = match built {
        Ok(Build::Skipped(outcome)) => Ok((Prepared::Skipped(outcome), view)),
        Ok(Build::Built(built)) => enqueue(ctx, queue, key, &built, prune_after)
            .map(|pending| (Prepared::Queued(QueuedBackup { pending, skipped_links: built.skipped_links, cause, view }), None)),
        Err(e) => Err(e),
    };
    // Blobs written for a backup that was not kept, or that retention just dropped.
    let _ = queue.collect_garbage(key);
    drop(lock);
    prepared
}

/// The second half: send one queued backup to the destination. Whatever happens, the
/// backup is not lost: on any failure it simply stays in the queue.
pub fn send_queued(ctx: &BackupContext, game_key: &str, queued: QueuedBackup) -> Result<BackupOutcome> {
    send_queued_known(ctx, game_key, queued).map(|(outcome, _)| outcome)
}

/// [`send_queued`], also returning the backups this operation stored at the destination
/// (the one just sent, when it went up), for a clean-up run right after: see
/// [`collect_garbage_if_due`].
pub fn send_queued_known(ctx: &BackupContext, game_key: &str, queued: QueuedBackup) -> Result<(BackupOutcome, Vec<StoredBackup>)> {
    ctx.forget(game_key);
    let (outcome, view) = send_queued_inner(ctx, game_key, queued, true)?;
    let uploaded = view.as_ref().map(RemoteView::uploaded_backups).unwrap_or_default();
    if let Some(view) = view {
        ctx.remember(game_key, &view);
    }
    Ok((outcome, uploaded))
}

/// [`send_queued`], optionally without pruning. Also returns the listing as it stands
/// afterwards, when the backup went up.
fn send_queued_inner(ctx: &BackupContext, game_key: &str, queued: QueuedBackup, prune_after: bool) -> Result<(BackupOutcome, Option<RemoteView>)> {
    let label = ctx.provider.label();
    let QueuedBackup { pending, skipped_links, cause, mut view } = queued;
    if let Some(cause) = cause {
        return Ok((queued_outcome(label, &cause, &pending, skipped_links), None));
    }
    let queue = ctx.queue.ok_or_else(|| Error::Other("There is no local queue.".into()))?;
    match upload_queued(ctx.provider, queue, game_key, &pending, &ctx.report(Stage::Uploading), view.as_mut(), ctx.manifests()) {
        Ok(stored) => {
            finish_queued(queue, game_key, &pending.file_name);
            if prune_after {
                prune(ctx.provider, Some(queue), ctx.caches, game_key, ctx.retention, &[&stored.id], view.as_mut());
            }
            Ok((uploaded_outcome(label, &stored, skipped_links), view))
        }
        Err(e) if e.is_destination_failure() => Ok((queued_outcome(label, &e, &pending, skipped_links), None)),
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
    name_machines(ctx, key, &mut all);
    newest_first(&mut all);
    (all.iter().map(|b| b.summary(b.id.starts_with(PENDING_PREFIX))).collect(), err)
}

/// Space the game's backups really take at the destination: every zip, plus every
/// content blob once however many backups share it. `listed` is what
/// [`list_backups`] returned. `None` when the destination cannot be asked.
pub fn storage_used(ctx: &BackupContext, game: &Game, listed: &[BackupSummary]) -> Option<u64> {
    let blobs: u64 = ctx.provider.list_blobs(&game.backup_key).ok()?.iter().map(|b| b.size).sum();
    let zips: u64 = listed.iter().filter(|b| !b.pending && b.format == BackupFormat::Zip).map(|b| b.size_bytes).sum();
    Some(blobs + zips)
}

/// What the interface shows for a game: its backups, newest first and queued ones
/// included; why the destination could not be asked, if it could not; and the space
/// the backups take there (as [`storage_used`]). Served from the listing of the last
/// few minutes ([`LISTING_MAX_AGE`]), which this app's own work keeps up to date,
/// unless `fresh` asks for the destination to be listed again.
pub fn backups_overview(ctx: &BackupContext, game: &Game, fresh: bool) -> (Vec<BackupSummary>, Option<Error>, Option<u64>) {
    let key = game.backup_key.as_str();
    let cached = if fresh { None } else { ctx.views.and_then(|v| v.get(key, LISTING_MAX_AGE)) };
    let view = match cached {
        Some(view) => Ok(view),
        None => remote_view(ctx.provider, key).inspect(|view| ctx.remember(key, view)),
    };
    let (mut all, err, storage) = match view {
        Ok(view) => {
            let blobs: u64 = view.blobs.values().map(|b| b.size).sum();
            let zips: u64 = view.backups.iter().filter(|b| !b.is_snapshot()).map(|b| b.size_bytes).sum();
            (view.backups, None, Some(blobs + zips))
        }
        Err(e) => (Vec::new(), Some(e), None),
    };
    all.extend(pending_for(ctx, key));
    name_machines(ctx, key, &mut all);
    newest_first(&mut all);
    (all.iter().map(|b| b.summary(b.id.starts_with(PENDING_PREFIX))).collect(), err, storage)
}

fn not_found() -> Error {
    Error::validation("Backup not found.")
}

/// Target folder per source index of the backup, folders restored, folders skipped.
type RestoreTargets = (BTreeMap<u32, PathBuf>, Vec<String>, Vec<String>);

/// Which of the backup's folders go where: each one whose stored (tokenised) path
/// resolves, on this machine, to one of the game's configured save folders. Returns
/// those (by the backup's source index), the folders restored, and the paths skipped.
fn restore_targets(ctx: &BackupContext, game: &Game, manifest: &BackupManifest) -> Result<RestoreTargets> {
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
    Ok((targets, restored_folders, skipped_sources))
}

/// The game's save folders that a restore replaces, by the game's own folder index.
fn replaced_folders(game: &Game, targets: &BTreeMap<u32, PathBuf>) -> Vec<(u32, PathBuf)> {
    game.save_folders
        .iter()
        .enumerate()
        .filter(|(_, f)| targets.values().any(|t| t == Path::new(f)))
        .map(|(i, f)| (i as u32, PathBuf::from(f)))
        .collect()
}

/// True when the folders hold exactly the files `current` found, each still the same
/// file with the same size and last-write time. Checked right before a restore swaps
/// its files in: whatever the safety backup read must be what is replaced.
fn saves_unchanged(current: &[CurrentFile], folders: &[(u32, PathBuf)]) -> bool {
    let Ok(now) = archive::collect(folders) else { return false };
    let then: Vec<&CurrentFile> = current.iter().filter(|c| folders.iter().any(|(i, _)| *i == c.source_index)).collect();
    now.entries.len() == then.len()
        && now.entries.iter().all(|e| {
            let Some(c) = then.iter().find(|c| c.abs == e.abs) else { return false };
            let Ok(meta) = fs::metadata(&e.abs) else { return false };
            if meta.len() != c.size || meta.modified().ok() != c.modified {
                return false;
            }
            match (c.stamp, FileStamp::of_path(&e.abs).ok()) {
                (Some(then), Some(now)) => then.same_content_as(&now),
                (Some(_), None) => false,
                (None, _) => true,
            }
        })
}

fn game_folders(game: &Game) -> Vec<(u32, PathBuf)> {
    game.save_folders.iter().enumerate().map(|(i, f)| (i as u32, PathBuf::from(f))).collect()
}

/// Stricter than [`saves_unchanged`]: every file was the same file before and after it
/// was read (so the bytes read are one consistent version), and still is.
fn still_as_read(current: &[CurrentFile], folders: &[(u32, PathBuf)]) -> bool {
    current.iter().all(|c| c.steady) && saves_unchanged(current, folders)
}

/// Restore a backup into the game's configured save folders, as a true rollback:
/// afterwards each restored save folder holds exactly what the backup holds.
///
/// A backed-up folder is only restored when its stored (tokenised) path resolves, on
/// this machine, to one of the game's configured save folders; anything else is skipped
/// and reported.
///
/// For an incremental backup, the order of events, chosen so that a failure at any step
/// leaves the saves as they were:
/// 1. the current saves are backed up as a `safety` backup (if that fails, stop). That
///    reads every current file in full, which also tells which of them already hold a
///    backed-up file's exact bytes;
/// 2. only the blobs not already on this PC (in those files or in the local queue) are
///    fetched;
/// 3. everything is staged beside each save folder: an unchanged file as another name
///    for the current one (after checking it is still exactly what was read), the rest
///    unpacked from their blobs, every blob decompressed and checked against its hash,
///    and the whole content compared against the manifest's hash;
/// 4. the save folders are checked to hold exactly what the safety backup read;
/// 5. the staged files are swapped in; if the swap fails the originals are moved back.
///
/// An old zip backup is extracted and checked first, then the safety backup is taken,
/// then the swap.
pub fn restore_backup(ctx: &BackupContext, game: &Game, backup_id: &str, now: DateTime<Utc>) -> Result<RestoreOutcome> {
    restore_backup_with(ctx, game, backup_id, None, now)
}

/// One file or folder of a backup chosen for a partial restore: `path` is a file's path
/// in the backup, or a folder in it (everything under it), or empty for the whole
/// folder `source`. Forward slashes; compared without regard to case, as Windows does.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePick {
    pub source: u32,
    #[serde(default)]
    pub path: String,
}

impl RestorePick {
    fn covers(&self, source: u32, rel: &str) -> bool {
        if source != self.source {
            return false;
        }
        let want = self.path.trim_matches('/').to_lowercase();
        let rel = rel.to_lowercase();
        want.is_empty() || rel == want || rel.strip_prefix(&want).is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Restore only some files of an incremental backup. Exactly as safe as a whole
/// restore, and done the same way (safety backup first, everything staged and checked,
/// one swap that is undone on failure): the save folders are staged as they are now,
/// with the chosen files taken from the backup instead. Every other file stays as it
/// is, including files that are not in the backup at all.
pub fn restore_files(ctx: &BackupContext, game: &Game, backup_id: &str, picks: &[RestorePick], now: DateTime<Utc>) -> Result<RestoreOutcome> {
    if picks.is_empty() {
        return Err(Error::validation("Choose at least one file to restore."));
    }
    if picks.len() > 10_000 || picks.iter().any(|p| p.path.len() > 1024 || p.path.contains('\\') || p.path.split('/').any(|s| s == ".." || s == ".")) {
        return Err(Error::validation("The files chosen to restore are not valid."));
    }
    restore_backup_with(ctx, game, backup_id, Some(picks), now)
}

fn restore_backup_with(ctx: &BackupContext, game: &Game, backup_id: &str, picks: Option<&[RestorePick]>, now: DateTime<Utc>) -> Result<RestoreOutcome> {
    if game.save_folders.is_empty() {
        return Err(Error::validation("No save folders are set for this game, so there is nowhere to restore to."));
    }
    refuse_unfinished_restore(game)?;
    let key = game.backup_key.as_str();
    ctx.forget(key);
    let pending = backup_id.strip_prefix(PENDING_PREFIX);
    // One listing serves the whole restore: finding the backup and its blobs, the
    // safety backup, and pruning afterwards. A queued backup needs none of it.
    let remote = match (pending, remote_view(ctx.provider, key)) {
        (None, Err(e)) => return Err(e),
        (_, remote) => remote,
    };
    let listed = match pending {
        Some(name) => {
            let queue = ctx.queue.ok_or_else(not_found)?;
            if !queue.path(key, name)?.is_file() {
                return Err(not_found());
            }
            None
        }
        // Only ids the destination itself lists for this game are accepted.
        None => Some(remote.as_ref().ok().and_then(|v| v.backups.iter().find(|b| b.id == backup_id).cloned()).ok_or_else(not_found)?),
    };
    let file_name = match (&listed, pending) {
        (Some(b), _) => b.file_name.clone(),
        (None, name) => name.unwrap_or_default().to_string(),
    };
    fs::create_dir_all(ctx.work_dir)?;
    if !snapshot::is_snapshot_name(&file_name) {
        if picks.is_some() {
            return Err(Error::validation(OLD_FORMAT_WHOLE_ONLY));
        }
        return restore_zip(ctx, game, backup_id, pending, remote, now);
    }

    let scratch = TempDir(ctx.work_dir.join(format!("restore-{}", random_hex(6))));
    let blob_dir = scratch.0.join(BLOBS_DIR);
    fs::create_dir_all(&blob_dir)?;
    let manifest = match (&listed, pending) {
        (Some(b), _) => match ctx.manifests().and_then(|c| c.get(key, &b.id, &b.file_name, &b.meta.hash)) {
            Some(m) => m,
            None => {
                let path = scratch.0.join("manifest.json");
                ctx.provider.download(key, backup_id, &path)?;
                let m = snapshot::read_snapshot(&path)?;
                if let Some(c) = ctx.manifests() {
                    c.put(key, &b.id, &b.file_name, &path);
                }
                m
            }
        },
        // Read now: retention pruning after the safety backup cannot take it away.
        (None, name) => snapshot::read_snapshot(&ctx.queue.ok_or_else(not_found)?.path(key, name.unwrap_or_default())?)?,
    };
    let (mut targets, mut restored_folders, skipped_sources) = restore_targets(ctx, game, &manifest.base)?;
    if let Some(picks) = picks {
        // A partial restore touches only the folders it restores files into: every other
        // save folder is neither staged nor swapped.
        targets.retain(|source, _| manifest.files.iter().any(|f| f.source == *source && picks.iter().any(|p| p.covers(f.source, &f.path))));
        if targets.is_empty() {
            return Err(Error::validation("None of the chosen files are in this backup, or in a folder this game backs up. Nothing was changed."));
        }
        restored_folders.retain(|f| targets.values().any(|t| t == Path::new(f)));
    }
    archive::check_targets(&targets)?;
    // What the destination holds now. Nothing is collected before this restore is over
    // (it prunes nothing until the end), so the listing stays good.
    let stored_blobs = remote.as_ref().map(|v| v.blobs.clone()).unwrap_or_default();
    // Blobs kept in the local queue are taken now, before the safety backup: queueing it
    // applies retention to the queue, which could otherwise take them away. Blobs never
    // change once written, so another name for each will do (no bytes move).
    let mut on_hand: BTreeSet<String> = BTreeSet::new();
    if let Some(queue) = ctx.queue {
        let _lock = lock_game(key);
        let queued = snapshot::list_blob_dir(&queue.blobs_dir(key)?)?;
        for hash in manifest.blob_hashes().iter().filter(|h| queued.contains_key(*h)) {
            let (from, to) = (queue.blob_path(key, hash)?, blob_dir.join(hash));
            if fs::hard_link(&from, &to).is_err() {
                fs::copy(&from, &to)?;
            }
            on_hand.insert(hash.clone());
        }
    }
    // A backup kept as incomplete: what it lacks is known to be gone everywhere (its
    // repair already looked in the saves). Refused before anything is done, the safety
    // backup included, when a file it would restore is among them.
    let incomplete = pending.is_some_and(|name| ctx.queue.and_then(|q| q.list(key).ok()).is_some_and(|l| l.iter().any(|b| b.file_name == name && b.meta.incomplete)));
    if incomplete {
        let gone = manifest
            .files
            .iter()
            .filter(|f| targets.contains_key(&f.source) && picks.is_none_or(|p| p.iter().any(|p| p.covers(f.source, &f.path))))
            .filter(|f| !on_hand.contains(&f.sha256) && !stored_blobs.contains_key(&f.sha256))
            .count();
        // Not on this PC, and the destination could not be asked: whether they are there
        // is unknown, so that is what is said, not that they are gone.
        if gone > 0 {
            if let Err(e) = remote {
                return Err(e);
            }
            let s = if gone == 1 { "" } else { "s" };
            return Err(Error::Archive(match picks {
                None => format!("This backup is incomplete: {gone} of its file{s} are missing everywhere, so it cannot be restored whole. Use Browse files to restore the files it still has. Nothing was changed."),
                Some(_) => format!("{gone} of the chosen file{s} are missing from this incomplete backup, so they cannot be restored. Choose only files it still has. Nothing was changed."),
            }));
        }
    }

    // 1. Nothing is pruned before the swap has succeeded: until then every existing
    // backup (above all the one being restored) must stay exactly where it is.
    let mut current = Vec::new();
    let (safety, mut view) = create_backup_with(ctx, game, BackupKind::Safety, now, false, remote, Some(&mut current))
        .map_err(|e| Error::Other(format!("Restore cancelled: could not back up the current saves first. {e}")))?;

    // 2. Where each file's bytes come from.
    let replaced = replaced_folders(game, &targets);
    let mut reusable: HashMap<&str, Vec<&CurrentFile>> = HashMap::new();
    for c in &current {
        if c.stamp.is_some() && replaced.iter().any(|(i, _)| *i == c.source_index) {
            reusable.entry(c.sha256.as_str()).or_default().push(c);
        }
    }
    let mut files = manifest.blob_files(&blob_dir);
    // Files already given another name, by identity: two paths can be one file.
    let mut linked: BTreeSet<(u64, u64, u64)> = BTreeSet::new();
    let mut expected = manifest.base.hash.clone();
    let mut chosen = 0u64;
    if let Some(picks) = picks {
        files = merge_picks(files, picks, &targets, &replaced, &current, &mut linked)?;
        chosen = files.iter().filter(|f| f.reuse.is_none()).count() as u64;
        let listed: Vec<SnapshotFile> =
            files.iter().map(|f| SnapshotFile { source: f.source_index, path: f.rel.clone(), size: f.size, sha256: f.hash.clone(), modified_ms: None }).collect();
        expected = snapshot::content_hash(&listed);
    }
    let mut fetch: BTreeMap<String, StoredBlob> = BTreeMap::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    for f in &mut files {
        if f.reuse.is_some() {
            // A current file kept as it is (a partial restore).
            continue;
        }
        if targets.contains_key(&f.source_index) {
            // Only files still exactly as they were read are offered; each is checked once more when it is used.
            let still: Vec<&&CurrentFile> =
                reusable.get(f.hash.as_str()).map(|c| c.iter().filter(|c| FileStamp::of_path(&c.abs).ok() == c.stamp).collect()).unwrap_or_default();
            let id = |c: &CurrentFile| c.stamp.expect("only stamped files are offered").file_id();
            if let Some(c) = still.iter().find(|c| !linked.contains(&id(c))).or(still.first()) {
                let link = linked.insert(id(c));
                f.reuse = Some(Reuse { path: c.abs.clone(), stamp: c.stamp, link });
                continue;
            }
        }
        if fetch.contains_key(&f.hash) || f.blob.is_file() {
            continue;
        }
        if let Some(blob) = stored_blobs.get(&f.hash) {
            fetch.insert(f.hash.clone(), blob.clone());
        } else {
            missing.insert(f.hash.clone());
        }
    }
    if !missing.is_empty() {
        let n = missing.len();
        return Err(Error::Archive(format!(
            "This backup cannot be restored: {n} of the files it needs {} missing from {} (they may have been deleted there). Nothing was changed.",
            if n == 1 { "is" } else { "are" },
            ctx.provider.label()
        )));
    }
    let report = ctx.report(Stage::Downloading);
    let total: u64 = fetch.values().map(|b| b.size).sum();
    let mut done = 0u64;
    report(0, total);
    for (hash, blob) in &fetch {
        ctx.provider.download_blob(key, blob, &blob_dir.join(hash))?;
        done += blob.size;
        report(done, total);
    }

    // 3. A real backup decompresses to exactly the size its manifest states.
    let defaults = Limits::default();
    let declared = if picks.is_some() { files.iter().map(|f| f.size).sum() } else { manifest.base.total_bytes };
    let limits = Limits { max_total_bytes: declared.min(defaults.max_total_bytes), ..defaults };
    let staged = archive::stage_blobs_reporting(&files, &targets, &limits, &ctx.report(Stage::Verifying))?;
    // Everything is staged and checked; the fetched blobs are no longer needed.
    drop(scratch);
    if staged.hash != expected {
        return Err(Error::Archive(
            "This backup's contents do not match its own record of them, so it may be damaged. Nothing was restored.".into(),
        ));
    }
    // 4.
    replaced_as_read(&current, &replaced)?;

    // 5.
    let files_written = staged.commit().map_err(|failure| restore_failure(failure, &safety))?;
    let files_written = if picks.is_some() { chosen } else { files_written };
    Ok(finish_restore(ctx, key, backup_id, safety, view.as_mut(), files_written, restored_folders, skipped_sources))
}

/// Why only whole old backups can be restored, browsed or picked from.
pub const OLD_FORMAT_WHOLE_ONLY: &str =
    "This backup was made by an earlier version of Fireplace, in a format that can only be restored or exported whole.";

/// The files a partial restore stages: every current file of the folders being
/// replaced, as it is (another name for the same file, checked once more when used),
/// except where a chosen file of the backup takes its place.
fn merge_picks(
    backup: Vec<archive::BlobFile>,
    picks: &[RestorePick],
    targets: &BTreeMap<u32, PathBuf>,
    replaced: &[(u32, PathBuf)],
    current: &[CurrentFile],
    linked: &mut BTreeSet<(u64, u64, u64)>,
) -> Result<Vec<archive::BlobFile>> {
    let chosen: Vec<archive::BlobFile> =
        backup.into_iter().filter(|f| targets.contains_key(&f.source_index) && picks.iter().any(|p| p.covers(f.source_index, &f.rel))).collect();
    if chosen.is_empty() {
        return Err(Error::validation("None of the chosen files are in this backup, or in a folder this game backs up. Nothing was changed."));
    }
    let taken: BTreeSet<(u32, String)> = chosen.iter().map(|f| (f.source_index, f.rel.to_lowercase())).collect();
    let mut out = Vec::with_capacity(current.len() + chosen.len());
    for (source, folder) in targets {
        let Some((index, _)) = replaced.iter().find(|(_, f)| f == folder) else { continue };
        for c in current.iter().filter(|c| c.source_index == *index) {
            if taken.contains(&(*source, c.rel.to_lowercase())) {
                continue;
            }
            // Linked when the volume can vouch for the file (at most once per file);
            // otherwise copied, every byte checked against what the safety backup read.
            let link = c.stamp.is_some_and(|stamp| linked.insert(stamp.file_id()));
            out.push(archive::BlobFile {
                source_index: *source,
                rel: c.rel.clone(),
                blob: PathBuf::new(),
                hash: c.sha256.clone(),
                size: c.size,
                modified: c.modified,
                reuse: Some(Reuse { path: c.abs.clone(), stamp: c.stamp, link }),
            });
        }
    }
    out.extend(chosen);
    Ok(out)
}

/// What a restore replaces must be what its safety backup holds: every file of the
/// replaced folders read in one steady piece, and still exactly as it was read.
fn replaced_as_read(current: &[CurrentFile], replaced: &[(u32, PathBuf)]) -> Result<()> {
    let replaced_steady = current.iter().filter(|c| replaced.iter().any(|(i, _)| *i == c.source_index)).all(|c| c.steady);
    if !replaced_steady || !saves_unchanged(current, replaced) {
        return Err(Error::Other(
            "The save files changed while the restore was being prepared, so nothing was restored. Close anything that may be using them and try again.".into(),
        ));
    }
    Ok(())
}

/// [`restore_backup`] of an old zip backup.
fn restore_zip(ctx: &BackupContext, game: &Game, backup_id: &str, pending: Option<&str>, remote: Result<RemoteView>, now: DateTime<Utc>) -> Result<RestoreOutcome> {
    let key = game.backup_key.as_str();
    // A private copy is what gets restored, so retention pruning triggered by the
    // safety backup cannot pull it out from under us.
    let zip = TempFile(ctx.work_dir.join(format!("restore-{}.zip", random_hex(6))));
    match pending {
        Some(name) => {
            fs::copy(ctx.queue.ok_or_else(not_found)?.path(key, name)?, &zip.0)?;
        }
        None => ctx.provider.download_reporting(key, backup_id, &zip.0, &ctx.report(Stage::Downloading))?,
    }
    let manifest = archive::read_manifest(&zip.0)?;
    let (targets, restored_folders, skipped_sources) = restore_targets(ctx, game, &manifest)?;
    // A real backup decompresses to exactly the size its manifest states.
    let defaults = Limits::default();
    let limits = Limits { max_total_bytes: manifest.total_bytes.min(defaults.max_total_bytes), ..defaults };
    let staged = archive::stage_backup_reporting(&zip.0, &targets, &limits, &ctx.report(Stage::Verifying))?;
    drop(zip);
    if staged.hash != manifest.hash {
        return Err(Error::Archive(
            "This backup's contents do not match its own record of them, so it may be damaged. Nothing was restored.".into(),
        ));
    }
    // Nothing is pruned here. Until the swap has succeeded, every existing backup
    // (above all the one being restored) must stay exactly where it is.
    let mut current = Vec::new();
    let (safety, mut view) = create_backup_with(ctx, game, BackupKind::Safety, now, false, remote, Some(&mut current))
        .map_err(|e| Error::Other(format!("Restore cancelled: could not back up the current saves first. {e}")))?;
    replaced_as_read(&current, &replaced_folders(game, &targets))?;
    let files_written = staged.commit().map_err(|failure| restore_failure(failure, &safety))?;
    Ok(finish_restore(ctx, key, backup_id, safety, view.as_mut(), files_written, restored_folders, skipped_sources))
}

/// After the swap: only now is retention applied, and never to the backup that was
/// just restored or to the safety copy of what it replaced.
#[allow(clippy::too_many_arguments)]
fn finish_restore(
    ctx: &BackupContext,
    key: &str,
    backup_id: &str,
    safety: BackupOutcome,
    mut view: Option<&mut RemoteView>,
    files_written: u64,
    restored_folders: Vec<String>,
    skipped_sources: Vec<String>,
) -> RestoreOutcome {
    let safety_id = safety.backup.as_ref().map(|b| b.id.clone()).unwrap_or_default();
    prune(ctx.provider, ctx.queue, ctx.caches, key, ctx.retention, &[backup_id, &safety_id], view.as_deref_mut());
    if let Some(view) = view {
        ctx.remember(key, view);
    }
    if let Some(queue) = ctx.queue {
        let names: Vec<&str> = [backup_id, safety_id.as_str()].iter().filter_map(|id| id.strip_prefix(PENDING_PREFIX)).collect();
        let _lock = lock_game(key);
        prune_queue(queue, key, ctx.retention, &names);
        let _ = queue.collect_garbage(key);
    }
    RestoreOutcome {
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
    }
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

/// Delete one backup, and then whatever it alone needed. A queued (`pending:`) backup
/// is removed straight from the local queue and never needs the destination.
pub fn delete_backup(ctx: &BackupContext, game: &Game, backup_id: &str) -> Result<()> {
    let key = game.backup_key.as_str();
    // What this app knows to be stored, besides what the destination lists: a backup just
    // sent may not be listed yet, and its blobs must survive the clean-up below.
    let mut known = ctx.views.map(|v| v.backups_of(key)).unwrap_or_default();
    known.retain(|(b, _)| b.id != backup_id);
    ctx.forget(key);
    if let Some(name) = backup_id.strip_prefix(PENDING_PREFIX) {
        let queue = ctx.queue.ok_or_else(not_found)?;
        if !queue.path(key, name)?.is_file() {
            return Err(not_found());
        }
        let _lock = lock_game(key);
        queue.remove(key, name)?;
        let _ = queue.collect_garbage(key);
        return Ok(());
    }
    let Some(listed) = ctx.provider.list(key)?.into_iter().find(|b| b.id == backup_id) else {
        return Err(not_found());
    };
    ctx.provider.remove(key, backup_id)?;
    if listed.is_snapshot() {
        // The backup is gone either way; blobs left behind are collected next time.
        if let Ok((_, view)) = collect_garbage_with(ctx.provider, ctx.queue, key, ctx.caches, &[], &known) {
            ctx.remember(key, &view);
        }
    }
    Ok(())
}

/// Why [`repair_queued`] left a game's queued backups exactly as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairHeld {
    /// No save folders are set: there is nothing to look in or back up instead.
    NoSaveFolders,
    /// An interrupted restore of the game is not settled: the save folders may be half
    /// old, half new.
    UnfinishedRestore,
    /// A queued backup counts on the files of another destination (the destination was
    /// changed since it was made), or it is not known which: what it needs may well be
    /// there, so nothing here can tell that it is lost.
    OtherDestination,
}

/// What stands in for queued backups that can never be sent whole.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Replacement {
    /// Nothing was beyond repair.
    #[default]
    None,
    /// The saves as they are now, queued (to be sent by the caller).
    Queued(Box<StoredBackup>),
    /// The saves as they are now are already stored (or waiting to upload, whole).
    AlreadyStored,
    /// There are no save files right now.
    NoSaveFiles,
}

/// What [`repair_queued`] did.
#[derive(Debug, Default)]
pub struct Repair {
    /// Blobs found again in the save files as they are now, so the queued backups that
    /// needed them can go up as they are.
    pub recovered: usize,
    /// Queued backups beyond repair (content they need is nowhere any more), now marked
    /// incomplete: kept on this PC for the files they do have, never sent.
    pub incomplete: Vec<StoredBackup>,
    /// What was done about the saves in their place.
    pub replacement: Replacement,
    /// Set when nothing was looked at, and why.
    pub held: Option<RepairHeld>,
}

/// Put right the game's queued backups that cannot go up because content they count on
/// was removed from the destination after they were made (another PC's clean-up). Each
/// missing blob is first looked for in the save files as they are now. A queued backup
/// still missing any is beyond repair (it could never be sent or restored whole): the
/// current saves are backed up (queued) first, and only then is it marked incomplete. It
/// is never deleted here, whatever it is (pinned, labelled, a safety copy): it stays on
/// this PC, not sent, and the files it does have can still be browsed, restored or
/// exported. The replacement does not take its pin or label: it holds other saves.
///
/// Nothing at all is done while the game has no save folders, while an interrupted
/// restore of it is unsettled, or when a queued backup was made against another
/// destination than `ctx.destination` (or against one not known). Sending is left to
/// the caller ([`flush_queue`]). Call while the game is not running and nothing else is
/// backing it up, restoring it or uploading it.
pub fn repair_queued(ctx: &BackupContext, game: &Game, now: DateTime<Utc>) -> Result<Repair> {
    let key = game.backup_key.as_str();
    let queue = ctx.queue.ok_or_else(|| Error::Other("There is no local queue.".into()))?;
    let mut repair = Repair::default();
    let held = |why: RepairHeld| Ok(Repair { held: Some(why), ..Default::default() });
    if game.save_folders.is_empty() {
        return held(RepairHeld::NoSaveFolders);
    }
    if refuse_unfinished_restore(game).is_err() {
        return held(RepairHeld::UnfinishedRestore);
    }
    let queued_here = || -> Result<Option<Vec<StoredBackup>>> {
        let list: Vec<StoredBackup> = queue.list(key)?.into_iter().filter(|b| b.is_snapshot() && !b.meta.incomplete).collect();
        let elsewhere = list.iter().any(|b| ctx.destination.is_none() || queue.destination(key, &b.file_name).as_deref() != ctx.destination);
        Ok((!elsewhere).then_some(list))
    };
    if queued_here()?.is_none() {
        return held(RepairHeld::OtherDestination);
    }
    ctx.forget(key);
    let view = remote_view(ctx.provider, key)?;
    let mut beyond: Vec<StoredBackup> = {
        let _lock = lock_game(key);
        let Some(queued) = queued_here()? else { return held(RepairHeld::OtherDestination) };
        let blob_dir = queue.blobs_dir(key)?;
        let mut queued_blobs = snapshot::list_blob_dir(&blob_dir)?;
        let mut needs: Vec<(StoredBackup, BTreeSet<String>)> = Vec::new();
        for b in queued {
            let hashes = snapshot::read_snapshot(&queue.path(key, &b.file_name)?)?.blob_hashes();
            needs.push((b, hashes));
        }
        let lacking: BTreeSet<String> =
            needs.iter().flat_map(|(_, h)| h.iter()).filter(|h| !view.blobs.contains_key(*h) && !queued_blobs.contains_key(*h)).cloned().collect();
        if !lacking.is_empty() {
            for e in archive::collect(&game_folders(game))?.entries {
                let Ok(mut file) = fs::File::open(&e.abs) else { continue };
                let (_, hash) = snapshot::hash_reader(&mut file, &mut |_| {})?;
                if !lacking.contains(&hash) || queued_blobs.contains_key(&hash) {
                    continue;
                }
                // Stored under the hash of the bytes actually read: a file changed since is simply not a match.
                if let Some(w) = snapshot::write_blob(&e.abs, &blob_dir, &mut |_| {})? {
                    if w.hash == hash {
                        repair.recovered += 1;
                    }
                    queued_blobs.insert(w.hash, w.stored);
                }
            }
        }
        needs.into_iter().filter(|(_, h)| h.iter().any(|h| !view.blobs.contains_key(h) && !queued_blobs.contains_key(h))).map(|(b, _)| b).collect()
    };
    if beyond.is_empty() {
        let _lock = lock_game(key);
        let _ = queue.collect_garbage(key);
        ctx.remember(key, &view);
        return Ok(repair);
    }
    newest_first(&mut beyond);
    // First the saves as they are now, in their place. Nothing is pruned meanwhile, and
    // the broken ones do not count as holding the saves already.
    let newest = &beyond[0];
    let kind = if newest.meta.kind.is_safety_like() || newest.meta.kind == BackupKind::Session { BackupKind::Auto } else { newest.meta.kind };
    let names: Vec<String> = beyond.iter().map(|b| b.file_name.clone()).collect();
    let (prepared, _) = prepare_inner(ctx, game, kind, now, Ok(view), None, false, &names)?;
    repair.replacement = match prepared {
        Prepared::Queued(queued) => Replacement::Queued(Box::new(queued.pending)),
        Prepared::Skipped(outcome) if outcome.backup.is_some() => Replacement::AlreadyStored,
        Prepared::Skipped(_) => Replacement::NoSaveFiles,
    };
    // Only then the old ones: kept, marked so that they are no longer sent.
    let _lock = lock_game(key);
    for b in &mut beyond {
        queue.mark_incomplete(key, &b.file_name)?;
        b.meta.incomplete = true;
    }
    repair.incomplete = beyond;
    Ok(repair)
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
    enter: impl FnMut(&str) -> Option<G>,
    progress: &dyn Fn(&str, u64, u64),
) -> FlushReport {
    flush_queue_cached(provider, queue, retention, enter, progress, None, None)
}

/// [`flush_queue_reporting`], keeping stored manifests in `caches` and each game's
/// listing, as it stands afterwards, in `views`.
pub fn flush_queue_cached<G>(
    provider: &dyn BackupProvider,
    queue: &PendingQueue,
    retention: usize,
    mut enter: impl FnMut(&str) -> Option<G>,
    progress: &dyn Fn(&str, u64, u64),
    caches: Option<&Caches>,
    views: Option<&ViewCache>,
) -> FlushReport {
    let manifests = caches.map(|c| &c.manifests);
    let mut report = FlushReport::default();
    let mut destination_down: Option<String> = None;
    let record = |report: &mut FlushReport, down: &mut Option<String>, key: &str, e: &Error| {
        let message = e.to_string();
        if matches!(e, Error::MissingBlobs(_)) && !report.stale_keys.iter().any(|k| k == key) {
            report.stale_keys.push(key.to_string());
        }
        report.needs_reconnect |= matches!(e, Error::Auth(_));
        report.error.get_or_insert_with(|| message.clone());
        if e.is_destination_wide() {
            *down = Some(message.clone());
        }
        report.failures.push(FlushFailure { game_key: key.to_string(), game_id: None, message });
    };
    // A queued backup marked incomplete is never sent (see [`repair_queued`]).
    let sendable = |key: &str| -> Option<Vec<StoredBackup>> {
        let list: Vec<StoredBackup> = queue.list(key).ok()?.into_iter().filter(|b| !b.meta.incomplete).collect();
        (!list.is_empty()).then_some(list)
    };
    for key in queue.game_keys() {
        if sendable(&key).is_none() {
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
        if let Some(views) = views {
            views.forget(&key);
        }
        // Listed again now that the game is ours: its own backup may just have changed the queue.
        let Some(mut pending) = sendable(&key) else { continue };
        newest_first(&mut pending);
        pending.reverse();
        // One listing for all of this game's uploads and its pruning.
        let mut view = match remote_view(provider, &key) {
            Ok(view) => view,
            Err(e) => {
                record(&mut report, &mut destination_down, &key, &e);
                continue;
            }
        };
        let mut uploaded_here = 0usize;
        let mut failed_here = false;
        let mut last_stored: Option<String> = None;
        for item in &pending {
            // Already there: an earlier upload finished but the local copy survived.
            if !view.backups.iter().any(|r| r.file_name == item.file_name) {
                let uploaded = upload_queued(provider, queue, &key, item, &|done, total| progress(&key, done, total), Some(&mut view), manifests);
                match uploaded {
                    Ok(stored) => last_stored = Some(stored.id),
                    Err(e) => {
                        failed_here = true;
                        record(&mut report, &mut destination_down, &key, &e);
                        if destination_down.is_some() {
                            break;
                        }
                        continue;
                    }
                }
            }
            finish_queued(queue, &key, &item.file_name);
            uploaded_here += 1;
        }
        if uploaded_here > 0 {
            report.uploaded += uploaded_here;
            report.uploaded_keys.push(key.clone());
            let keep: Vec<&str> = last_stored.as_deref().into_iter().collect();
            prune(provider, Some(queue), caches, &key, retention, &keep, Some(&mut view));
            report.stored.extend(view.uploaded_backups().into_iter().map(|b| (key.clone(), b)));
        }
        if let (Some(views), false) = (views, failed_here) {
            views.put(&key, view);
        }
    }
    report.remaining = queue.count();
    report
}

#[cfg(test)]
#[path = "backup_tests.rs"]
pub(crate) mod tests;

#[path = "backup_tools.rs"]
mod tools;
pub use tools::*;
