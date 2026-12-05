//! What can be done with backups besides taking and restoring them: browse one's files,
//! export one as a plain folder or zip, pin and label one, see what changed from one
//! backup to the next, find the games a destination holds backups of (setting up a new
//! PC), and tell whether the newest backup of a game came from another PC.
//!
//! Everything here reads backups the way a restore does (manifests checked against
//! their own hash, blobs decompressed and checked against theirs) and writes only where
//! it is told to.

use std::fs::File;
use std::io::{self, BufReader};

use serde::Serialize;

use super::*;
use crate::library::slugify_key;
use crate::model::MachineTag;
use crate::provider::{clean_label, BackupNote};
use crate::snapshot::read_snapshot;

// ---- finding a backup and its list of files ------------------------------------------

/// The game's listing: what this app listed in the last few minutes, or a fresh one.
fn listing(ctx: &BackupContext, key: &str) -> Result<RemoteView> {
    if let Some(view) = ctx.views.and_then(|v| v.get(key, LISTING_MAX_AGE)) {
        return Ok(view);
    }
    let view = remote_view(ctx.provider, key)?;
    ctx.remember(key, &view);
    Ok(view)
}

/// A backup of the game by id: queued on this PC (`pending:`), or one the destination
/// lists. Also returns the destination's listing, when it was needed.
fn find_backup(ctx: &BackupContext, key: &str, backup_id: &str) -> Result<(StoredBackup, Option<RemoteView>)> {
    if backup_id.starts_with(PENDING_PREFIX) {
        let queue = ctx.queue.ok_or_else(not_found)?;
        let found = queue.list(key)?.into_iter().find(|b| b.id == backup_id).ok_or_else(not_found)?;
        return Ok((found, None));
    }
    let view = listing(ctx, key)?;
    let found = view.backups.iter().find(|b| b.id == backup_id).cloned().ok_or_else(not_found)?;
    Ok((found, Some(view)))
}

/// The list of files of an incremental backup: kept on this PC, or fetched (once; then
/// kept). Checked against its own content hash, and against the hash it is listed with.
fn manifest_of(ctx: &BackupContext, key: &str, backup: &StoredBackup, scratch: &Path) -> Result<SnapshotManifest> {
    if let Some(name) = backup.id.strip_prefix(PENDING_PREFIX) {
        return read_snapshot(&ctx.queue.ok_or_else(not_found)?.path(key, name)?);
    }
    if let Some(m) = ctx.manifests().and_then(|c| c.get(key, &backup.id, &backup.file_name, &backup.meta.hash)) {
        return Ok(m);
    }
    fs::create_dir_all(scratch)?;
    let path = scratch.join(format!("manifest-{}.json", random_hex(6)));
    let _cleanup = TempFile(path.clone());
    ctx.provider.download(key, &backup.id, &path)?;
    let m = read_snapshot(&path)?;
    if !backup.meta.hash.is_empty() && m.base.hash != backup.meta.hash {
        return Err(Error::Archive("This backup's list of files does not match what the destination lists for it, so it was not used.".into()));
    }
    if let Some(c) = ctx.manifests() {
        c.put(key, &backup.id, &backup.file_name, &path);
    }
    Ok(m)
}

// ---- pin and label -------------------------------------------------------------------

impl ViewCache {
    /// Change one backup in the remembered listing, if there is one.
    fn note(&self, key: &str, id: &str, note: &BackupNote) {
        if let Some(view) = self.views.lock().unwrap().get_mut(key) {
            for b in view.backups.iter_mut().filter(|b| b.id == id) {
                b.meta.pinned = note.pinned;
                b.meta.label = note.label.clone();
            }
        }
    }
}

/// Pin (or unpin) a backup and set its label. A pinned backup is never removed by
/// retention. The pin and label are stored with the backup at the destination (or with
/// a queued backup on this PC, which keeps them when it uploads).
pub fn set_backup_note(ctx: &BackupContext, game: &Game, backup_id: &str, pinned: bool, label: &str) -> Result<BackupSummary> {
    let key = game.backup_key.as_str();
    let note = BackupNote { pinned, label: clean_label(label)? };
    let (mut found, _) = find_backup(ctx, key, backup_id)?;
    match backup_id.strip_prefix(PENDING_PREFIX) {
        Some(name) => {
            let _lock = lock_game(key);
            ctx.queue.ok_or_else(not_found)?.set_note(key, name, &note)?;
        }
        None => {
            ctx.provider.set_note(key, backup_id, &note)?;
            if let Some(views) = ctx.views {
                views.note(key, backup_id, &note);
            }
        }
    }
    found.meta.pinned = note.pinned;
    found.meta.label = note.label;
    Ok(found.summary(found.id.starts_with(PENDING_PREFIX)))
}

// ---- browsing ------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSource {
    pub index: u32,
    /// The folder as the backup records it, e.g. `%APPDATA%\Studio\Game`.
    pub stored: String,
    /// The game's save folder on this PC it restores into; `None` when none matches.
    pub local: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentFile {
    pub source: u32,
    /// Path inside its folder, forward slashes.
    pub path: String,
    pub size: u64,
    pub modified_ms: Option<i64>,
    /// Its content is gone everywhere (only in a backup kept as incomplete): it cannot
    /// be restored or exported.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupContents {
    pub sources: Vec<ContentSource>,
    pub files: Vec<ContentFile>,
}

/// Where each folder of a backup goes on this PC (as a restore would decide).
fn local_folders(ctx: &BackupContext, game: &Game, sources: &[ManifestSource]) -> Vec<ContentSource> {
    let tokens = ctx.known.token_env(game_dir(game).as_deref());
    sources
        .iter()
        .map(|s| ContentSource {
            index: s.index,
            stored: s.path.clone(),
            local: tokens.expand(&s.path).and_then(|e| game.save_folders.iter().find(|f| same_path(f, &e)).cloned()),
        })
        .collect()
}

/// The files in one backup, for browsing. Only incremental backups can be browsed: an
/// old zip backup would have to be downloaded whole first.
pub fn backup_contents(ctx: &BackupContext, game: &Game, backup_id: &str) -> Result<BackupContents> {
    let key = game.backup_key.as_str();
    let (found, _) = find_backup(ctx, key, backup_id)?;
    if !found.is_snapshot() {
        return Err(Error::validation("Browsing is not available for older backups (made by Fireplace 0.1). They can still be restored or exported whole."));
    }
    let m = manifest_of(ctx, key, &found, &ctx.work_dir.join("browse"))?;
    // In a backup kept as incomplete, which files are gone: neither kept on this PC nor
    // at the destination. Not known while the destination cannot be asked: then that is
    // what is said (unless every file is on this PC anyway).
    let gone: BTreeSet<String> = match (found.meta.incomplete, ctx.queue) {
        (true, Some(q)) => {
            let queued = snapshot::list_blob_dir(&q.blobs_dir(key)?)?;
            let elsewhere: BTreeSet<String> = m.blob_hashes().into_iter().filter(|h| !queued.contains_key(h)).collect();
            if elsewhere.is_empty() {
                elsewhere
            } else {
                let view = listing(ctx, key)?;
                elsewhere.into_iter().filter(|h| !view.blobs.contains_key(h)).collect()
            }
        }
        _ => BTreeSet::new(),
    };
    let mut files: Vec<ContentFile> = m
        .files
        .iter()
        .map(|f| ContentFile { source: f.source, path: f.path.clone(), size: f.size, modified_ms: f.modified_ms, missing: gone.contains(&f.sha256) })
        .collect();
    files.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase())));
    Ok(BackupContents { sources: local_folders(ctx, game, &m.base.sources), files })
}

// ---- what changed ----------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupChange {
    pub id: String,
    /// What changed since the backup before it; `None` when there is none to compare
    /// with (the oldest kept, or one after an old zip backup).
    pub files: Option<FileChanges>,
    /// The PC that made it, as its list of files says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineTag>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChanges {
    /// Files in this backup that were not in the one before it.
    pub added: u32,
    /// Files in both, with different content.
    pub changed: u32,
    /// Files in the one before that are not in this one.
    pub removed: u32,
}

fn diff(newer: &SnapshotManifest, older: &SnapshotManifest) -> FileChanges {
    let before: HashMap<(u32, String), &str> = older.files.iter().map(|f| ((f.source, f.path.to_lowercase()), f.sha256.as_str())).collect();
    let mut seen = 0u32;
    let (mut added, mut changed) = (0u32, 0u32);
    for f in &newer.files {
        match before.get(&(f.source, f.path.to_lowercase())) {
            Some(hash) => {
                seen += 1;
                if *hash != f.sha256 {
                    changed += 1;
                }
            }
            None => added += 1,
        }
    }
    FileChanges { added, changed, removed: before.len() as u32 - seen }
}

/// For each incremental backup of the game, what changed since the backup before it,
/// and which PC made it. Lists of files are taken from this PC where it has them; at
/// most `max_fetch` are downloaded (each is kept afterwards, so they are fetched once
/// ever). A backup whose list could not be had is left out.
pub fn backup_changes(ctx: &BackupContext, game: &Game, max_fetch: usize) -> Vec<BackupChange> {
    let key = game.backup_key.as_str();
    let mut all = listing(ctx, key).map(|v| v.backups).unwrap_or_default();
    all.extend(pending_for(ctx, key));
    newest_first(&mut all);
    let scratch = TempDir(ctx.work_dir.join(format!("changes-{}", random_hex(6))));
    let mut fetched = 0usize;
    let mut manifests: HashMap<String, Option<SnapshotManifest>> = HashMap::new();
    let mut get = |b: &StoredBackup| -> Option<SnapshotManifest> {
        if !b.is_snapshot() {
            return None;
        }
        if let Some(m) = manifests.get(&b.id) {
            return m.clone();
        }
        let cached = b.id.starts_with(PENDING_PREFIX) || ctx.manifests().is_some_and(|c| c.get(key, &b.id, &b.file_name, &b.meta.hash).is_some());
        if !cached && fetched >= max_fetch {
            return None;
        }
        if !cached {
            fetched += 1;
        }
        let m = manifest_of(ctx, key, b, &scratch.0).ok();
        if let Some(caches) = ctx.caches {
            caches.machines.learn(m.as_ref().and_then(|m| m.machine.as_ref()));
        }
        manifests.insert(b.id.clone(), m.clone());
        m
    };
    let mut out = Vec::new();
    for (i, newer) in all.iter().enumerate() {
        let Some(n) = get(newer) else { continue };
        let files = all.get(i + 1).and_then(&mut get).map(|o| diff(&n, &o));
        out.push(BackupChange { id: newer.id.clone(), files, machine: n.machine.clone() });
    }
    out
}

// ---- export --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Folder,
    Zip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOutcome {
    /// The folder or zip file made.
    pub path: String,
    pub files: u64,
    pub bytes: u64,
    /// Files left out because their content is gone everywhere (an incomplete backup).
    pub skipped: u64,
}

/// A name for a folder or file that is safe on Windows: no path characters, no device
/// names, not empty.
fn plain_name(text: &str, fallback: &str) -> String {
    let slug = slugify_key(text);
    if slug.is_empty() {
        fallback.to_string()
    } else {
        slug
    }
}

/// `<game> <date> <time>` for an export, from the backup's own time.
fn export_name(game: &Game, created_at: &str) -> String {
    // In this PC's own time, as the timeline shows it.
    let when = DateTime::parse_from_rfc3339(created_at).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H%M").to_string()).unwrap_or_else(|_| "backup".into());
    format!("{} {when}", plain_name(&game.name, "Game"))
}

/// The folder inside the export that each backed-up folder goes to: the export itself
/// when there is one folder, else one subfolder each, named after it.
fn export_targets(root: &Path, sources: &[ManifestSource]) -> BTreeMap<u32, PathBuf> {
    if sources.len() <= 1 {
        return sources.iter().map(|s| (s.index, root.to_path_buf())).collect();
    }
    let mut used: Vec<String> = Vec::new();
    let mut out = BTreeMap::new();
    for s in sources {
        let last = s.path.rsplit(['\\', '/']).find(|p| !p.is_empty()).unwrap_or("");
        let base = plain_name(last.trim_matches('%'), &format!("Folder {}", s.index + 1));
        let mut name = base.clone();
        let mut n = 2;
        while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
            name = format!("{base} ({n})");
            n += 1;
        }
        used.push(name.clone());
        out.insert(s.index, root.join(name));
    }
    out
}

/// A name not yet taken in `dir`: `name`, else `name (2)`, `name (3)`...
fn free_name(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let candidate = |n: usize| if n == 1 { format!("{name}{ext}") } else { format!("{name} ({n}){ext}") };
    (1..).map(|n| dir.join(candidate(n))).find(|p| fs::symlink_metadata(p).is_err()).expect("unbounded range")
}

/// Write the backup's files, as plain files, into a new folder (or zip file) inside
/// `dest`. Works for both formats. Every file is checked on the way exactly as a
/// restore checks it (each blob against its hash, the whole against the backup's
/// content hash; for a zip, every entry's checksum), and nothing is written outside
/// `dest`: the work happens in a hidden folder there, which becomes the export (or is
/// removed) at the end. The save folders are not touched.
/// Where a path really leads (links resolved), in its everyday form, for comparing.
fn real_text(path: &Path) -> String {
    match archive::real_location(path) {
        Ok((real, _)) => paths::strip_verbatim(&real.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// An export must not land in a save folder (a restore would sweep it away, and a
/// backup would take it in): `dest` may be neither inside one of `save_folders` nor
/// lead into one through a link. Both sides are compared as written and as resolved.
pub fn check_export_outside(dest: &Path, save_folders: &[String]) -> Result<()> {
    let written = dest.to_string_lossy().into_owned();
    let real = real_text(dest);
    for folder in save_folders {
        let folder_real = real_text(Path::new(folder));
        if [folder.as_str(), folder_real.as_str()].iter().any(|f| paths::is_inside(f, &written) || paths::is_inside(f, &real)) {
            return Err(Error::validation("Choose a folder outside the games' save folders to export into."));
        }
    }
    Ok(())
}

pub fn export_backup(ctx: &BackupContext, game: &Game, backup_id: &str, dest: &Path, format: ExportFormat) -> Result<ExportOutcome> {
    let key = game.backup_key.as_str();
    if !dest.is_absolute() || !dest.is_dir() {
        return Err(Error::validation("Choose a folder to export into."));
    }
    check_export_outside(dest, &game.save_folders)?;
    let (found, mut view) = find_backup(ctx, key, backup_id)?;
    let name = export_name(game, &found.meta.created_at);
    let work = TempDir(dest.join(format!(".fireplace-export-{}", random_hex(6))));
    fs::create_dir(&work.0).map_err(|e| Error::validation(format!("Fireplace cannot write to that folder: {e}")))?;
    let root = work.0.join(&name);
    let defaults = Limits::default();

    let mut skipped = 0u64;
    let (staged, expected) = if found.is_snapshot() {
        let manifest = manifest_of(ctx, key, &found, &work.0)?;
        let targets = export_targets(&root, &manifest.base.sources);
        let blob_dir = work.0.join(BLOBS_DIR);
        fs::create_dir_all(&blob_dir)?;
        let needed = manifest.blob_hashes();
        // The queue's blobs are taken under the game's lock, so that its clean-up cannot
        // remove one between listing and linking.
        let mut linked: BTreeSet<String> = BTreeSet::new();
        if let Some(q) = ctx.queue {
            let _lock = lock_game(key);
            let queued = snapshot::list_blob_dir(&q.blobs_dir(key)?)?;
            for hash in needed.iter().filter(|h| queued.contains_key(*h)) {
                let (from, to) = (q.blob_path(key, hash)?, blob_dir.join(hash));
                if fs::hard_link(&from, &to).is_err() {
                    fs::copy(&from, &to)?;
                }
                linked.insert(hash.clone());
            }
        }
        // A queued backup counts on blobs already at the destination: list them afresh
        // (a remembered listing may predate another PC's clean-up).
        if view.is_none() && needed.iter().any(|h| !linked.contains(h)) {
            let fresh = remote_view(ctx.provider, key)?;
            ctx.remember(key, &fresh);
            view = Some(fresh);
        }
        let stored = view.map(|v| v.blobs).unwrap_or_default();
        let mut fetch = Vec::new();
        let mut gone: BTreeSet<String> = BTreeSet::new();
        for hash in &needed {
            if linked.contains(hash) {
                continue;
            } else if let Some(blob) = stored.get(hash) {
                fetch.push(blob.clone());
            } else if found.meta.incomplete {
                // Known to be gone everywhere: the files it does have are exported.
                gone.insert(hash.clone());
            } else {
                return Err(Error::Archive(format!(
                    "This backup cannot be exported: some of the files it needs are missing from {}. Nothing was exported.",
                    ctx.provider.label()
                )));
            }
        }
        let report = ctx.report(Stage::Downloading);
        let total: u64 = fetch.iter().map(|b| b.size).sum();
        let mut done = 0u64;
        report(0, total);
        for blob in &fetch {
            ctx.provider.download_blob(key, blob, &blob_dir.join(&blob.hash))?;
            done += blob.size;
            report(done, total);
        }
        let mut files = manifest.blob_files(&blob_dir);
        let mut expected = manifest.base.hash.clone();
        if !gone.is_empty() {
            files.retain(|f| !gone.contains(&f.hash));
            skipped = (manifest.files.len() - files.len()) as u64;
            if files.is_empty() {
                return Err(Error::Archive("None of the files of this incomplete backup are left anywhere. Nothing was exported.".into()));
            }
            let listed: Vec<SnapshotFile> =
                files.iter().map(|f| SnapshotFile { source: f.source_index, path: f.rel.clone(), size: f.size, sha256: f.hash.clone(), modified_ms: None }).collect();
            expected = snapshot::content_hash(&listed);
        }
        let declared = if gone.is_empty() { manifest.base.total_bytes } else { files.iter().map(|f| f.size).sum() };
        let limits = Limits { max_total_bytes: declared.min(defaults.max_total_bytes), ..defaults };
        let staged = archive::stage_blobs_reporting(&files, &targets, &limits, &ctx.report(Stage::Verifying))?;
        (staged, expected)
    } else {
        let zip = work.0.join("backup.zip");
        match found.id.strip_prefix(PENDING_PREFIX) {
            Some(name) => {
                fs::copy(ctx.queue.ok_or_else(not_found)?.path(key, name)?, &zip)?;
            }
            None => ctx.provider.download_reporting(key, backup_id, &zip, &ctx.report(Stage::Downloading))?,
        }
        let manifest = archive::read_manifest(&zip)?;
        let targets = export_targets(&root, &manifest.sources);
        let limits = Limits { max_total_bytes: manifest.total_bytes.min(defaults.max_total_bytes), ..defaults };
        let staged = archive::stage_backup_reporting(&zip, &targets, &limits, &ctx.report(Stage::Verifying))?;
        (staged, manifest.hash)
    };
    if staged.hash != expected {
        return Err(Error::Archive("This backup's contents do not match its own record of them, so it may be damaged. Nothing was exported.".into()));
    }
    let bytes = staged.total_bytes;
    let files = staged.commit().map_err(|f| Error::Other(format!("The export could not be finished: {}", f.error)))?;
    fs::create_dir_all(&root)?;
    let made = match format {
        ExportFormat::Folder => {
            let target = free_name(dest, &name, "");
            fs::rename(&root, &target)?;
            target
        }
        ExportFormat::Zip => {
            let partial = work.0.join("export.zip");
            write_zip(&root, &partial)?;
            let target = free_name(dest, &name, ".zip");
            fs::rename(&partial, &target)?;
            target
        }
    };
    Ok(ExportOutcome { path: made.to_string_lossy().into_owned(), files, bytes, skipped })
}

/// Zip a folder's files (never following links), paths relative to it.
fn write_zip(root: &Path, out: &Path) -> Result<()> {
    let collected = archive::collect(&[(0, root.to_path_buf())])?;
    let mut zip = zip::ZipWriter::new(io::BufWriter::new(File::create(out)?));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    for e in &collected.entries {
        // Each file keeps its own last-modified time (local time, as zip tools show it).
        let stamped = fs::metadata(&e.abs).ok().and_then(|m| m.modified().ok()).and_then(|t| {
            use chrono::{Datelike, Timelike};
            let t = DateTime::<chrono::Local>::from(t);
            zip::DateTime::from_date_and_time(t.year().try_into().ok()?, t.month() as u8, t.day() as u8, t.hour() as u8, t.minute() as u8, t.second() as u8).ok()
        });
        let options = match stamped {
            Some(at) => options.last_modified_time(at),
            None => options,
        };
        zip.start_file(e.rel.as_str(), options).map_err(|e| Error::Other(format!("Could not write the zip: {e}")))?;
        io::copy(&mut BufReader::new(File::open(&e.abs)?), &mut zip)?;
    }
    let mut inner = zip.finish().map_err(|e| Error::Other(format!("Could not write the zip: {e}")))?;
    io::Write::flush(&mut inner)?;
    inner.get_ref().sync_all()?;
    Ok(())
}

// ---- setting up a new PC -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorableFolder {
    /// As the backup records it, e.g. `%APPDATA%\Studio\Game`.
    pub stored: String,
    /// Where that is on this PC; `None` when it cannot be worked out yet (it is inside
    /// the game's own folder, and the game's executable is not chosen yet).
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorableGame {
    /// The game's folder at the destination.
    pub backup_key: String,
    /// The game's name as the backups record it.
    pub name: String,
    pub backup_count: usize,
    /// The newest backup (not counting the app's own safety copies, unless there is nothing else).
    pub latest: BackupSummary,
    /// The save folders the newest incremental backup records. Empty for a game with
    /// only old zip backups (their folders are only known once one is downloaded).
    pub folders: Vec<RestorableFolder>,
}

/// The games the destination holds backups of that are not in this library (by their
/// backup folder names, `taken`): what a new PC can set up again. Looks at most
/// `limit` game folders.
pub fn restorable_games(ctx: &BackupContext, taken: &[String], limit: usize) -> Result<Vec<RestorableGame>> {
    let keys = ctx.provider.list_game_keys()?;
    let tokens = ctx.known.token_env(None);
    let scratch = TempDir(ctx.work_dir.join(format!("found-{}", random_hex(6))));
    let mut out = Vec::new();
    for key in keys.iter().filter(|k| !taken.iter().any(|t| t.eq_ignore_ascii_case(k))).take(limit) {
        let mut list = match ctx.provider.list(key) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => continue,
            Err(e) if e.is_destination_wide() => return Err(e),
            Err(_) => continue,
        };
        newest_first(&mut list);
        let mut latest = list.iter().find(|b| !b.meta.kind.is_safety_like()).unwrap_or(&list[0]).clone();
        let first_snapshot = if latest.is_snapshot() { Some(&latest) } else { list.iter().find(|b| b.is_snapshot()) };
        let described = first_snapshot.and_then(|b| manifest_of(ctx, key, b, &scratch.0).ok());
        if latest.is_snapshot() {
            latest.meta.machine = described.as_ref().and_then(|m| m.machine.clone());
        }
        let (name, folders) = match described {
            Some(m) => (
                if m.base.game_name.trim().is_empty() { key.clone() } else { m.base.game_name.clone() },
                m.base.sources.iter().map(|s| RestorableFolder { stored: s.path.clone(), path: tokens.expand(&s.path) }).collect(),
            ),
            None => (key.clone(), Vec::new()),
        };
        out.push(RestorableGame { backup_key: key.clone(), name, backup_count: list.len(), latest: latest.summary(false), folders });
    }
    Ok(out)
}

/// Where the save folders recorded for a game point on this PC, now that its executable
/// may be known (`%GAMEDIR%` can then be worked out). `None` for any that cannot.
pub fn expand_folders(known: &KnownDirs, exe_path: &str, stored: &[String]) -> Vec<Option<String>> {
    let tokens = known.token_env(paths::parent_dir(exe_path).as_deref());
    stored.iter().map(|s| tokens.expand(s)).collect()
}

// ---- a newer save from another PC -----------------------------------------------------

/// When the newest file in the game's save folders was last written. `None`: no files.
pub fn saves_last_changed(game: &Game) -> Option<SystemTime> {
    let collected = archive::collect(&game_folders(game)).ok()?;
    collected.entries.iter().filter_map(|e| fs::metadata(&e.abs).ok()?.modified().ok()).max()
}

/// The content hash of the save folders as they are now (the hash a backup of them
/// would carry), reading only files whose remembered hash no longer applies.
pub fn current_content_hash(ctx: &BackupContext, game: &Game) -> Result<String> {
    let key = game.backup_key.as_str();
    let collected = archive::collect(&game_folders(game))?;
    let mut hashes = ctx.caches.map(|c| c.hashes.load(key));
    let mut files = Vec::with_capacity(collected.entries.len());
    for e in &collected.entries {
        let mut file = match File::open(&e.abs) {
            Ok(f) => f,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let before = FileStamp::of(&file).ok();
        let known = match (hashes.as_mut(), before) {
            (Some(cache), Some(stamp)) => cache.get(&stamp).map(|h| (stamp.size, h)),
            _ => None,
        };
        let (size, hash) = match known {
            Some(k) => k,
            None => {
                let (size, hash) = snapshot::hash_reader(&mut file, &mut |_| {})?;
                if let (Some(cache), Some(b), Ok(a)) = (hashes.as_mut(), before, FileStamp::of(&file)) {
                    cache.put(&b, &a, &hash);
                }
                (size, hash)
            }
        };
        files.push(SnapshotFile { source: e.source_index, path: e.rel.clone(), size, sha256: hash, modified_ms: None });
    }
    if let (Some(caches), Some(hashes)) = (ctx.caches, hashes) {
        let _ = caches.hashes.save(key, hashes);
    }
    Ok(snapshot::content_hash(&files))
}

/// The game's newest backup, if it was made on another PC (not `this_machine`) after
/// the save files here last changed, and holds something other than what is here now.
/// Taken from `backups` (a listing, newest or not); the app's own safety copies do not
/// count. Never restores anything.
pub fn newer_from_elsewhere(ctx: &BackupContext, game: &Game, this_machine: &str, backups: &[StoredBackup]) -> Result<Option<BackupSummary>> {
    if game.save_folders.is_empty() {
        return Ok(None);
    }
    let mut list: Vec<StoredBackup> = backups.iter().filter(|b| !b.meta.kind.is_safety_like()).cloned().collect();
    newest_first(&mut list);
    let Some(newest) = list.first_mut() else { return Ok(None) };
    let Ok(made) = DateTime::parse_from_rfc3339(&newest.meta.created_at) else { return Ok(None) };
    let made: SystemTime = made.with_timezone(&Utc).into();
    if saves_last_changed(game).is_some_and(|here| here >= made) {
        return Ok(None);
    }
    // Made here: nothing to fetch or say.
    if newest.meta.machine.as_ref().is_some_and(|m| m.id == this_machine) {
        return Ok(None);
    }
    // Which PC made it, and its name, are in its list of files (kept on this PC once
    // seen); a Drive listing names only the PC's id.
    if newest.meta.machine.as_ref().is_none_or(|m| m.name.is_empty()) {
        let learned = ctx.caches.and_then(|c| newest.meta.machine.as_ref().and_then(|m| c.machines.name_of(&m.id)));
        if let (Some(name), Some(tag)) = (&learned, newest.meta.machine.as_mut()) {
            tag.name = name.clone();
        } else if newest.is_snapshot() {
            let read = manifest_of(ctx, &game.backup_key, newest, &ctx.work_dir.join("browse")).ok().and_then(|m| m.machine);
            if let Some(caches) = ctx.caches {
                caches.machines.learn(read.as_ref());
            }
            // Read, it says both; not read, the id the listing gave is kept.
            if read.is_some() {
                newest.meta.machine = read;
            }
        }
    }
    let Some(machine) = &newest.meta.machine else { return Ok(None) };
    if machine.id == this_machine {
        return Ok(None);
    }
    // Restored here already (a restore keeps the files' times), or the same saves anyway.
    if current_content_hash(ctx, game)? == newest.meta.hash {
        return Ok(None);
    }
    Ok(Some(newest.summary(newest.id.starts_with(PENDING_PREFIX))))
}
