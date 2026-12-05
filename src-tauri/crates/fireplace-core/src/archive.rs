//! The original backup file format, a zip holding `manifest.json` plus
//! `saves/<source index>/<relative path>`, and the restore machinery shared with the
//! incremental format in [`crate::snapshot`].
//!
//! Restoring never writes into a save folder directly. The archive is first checked
//! (names, links, size limits), then extracted into a staging folder beside the save
//! folder while every byte is CRC-checked and hashed, and only then swapped in. If the
//! swap fails the original files are moved back.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::fsutil::{hex, path_string, random_hex};
use crate::model::BackupKind;
use crate::paths;

pub const MANIFEST_NAME: &str = "manifest.json";
pub const APP_TAG: &str = "fireplace";
/// Prefix of the staging folder created beside a save folder during a restore.
pub const STAGING_PREFIX: &str = ".fireplace-restore-";
const MAX_FILES: usize = 200_000;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

/// Upper bounds applied while reading a backup, so a hostile or damaged archive cannot
/// fill the disk. Bytes are counted as they are actually decompressed, never taken
/// from the sizes the archive claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_entries: MAX_FILES + 1024, max_total_bytes: 64 * 1024 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSource {
    pub index: u32,
    /// Tokenised path, e.g. `%APPDATA%\Studio\Game`.
    pub path: String,
    #[serde(default)]
    pub file_count: u64,
    #[serde(default)]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub format_version: u32,
    pub app: String,
    #[serde(default)]
    pub game_id: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub backup_key: String,
    pub created_at: String,
    pub kind: BackupKind,
    pub sources: Vec<ManifestSource>,
    #[serde(default)]
    pub file_count: u64,
    #[serde(default)]
    pub total_bytes: u64,
    /// SHA-256 over every file's source index, relative path, size and content hash,
    /// computed from the very bytes that were written into the zip.
    pub hash: String,
    /// Links (junctions, symlinks) found in the save folders and left out of the backup,
    /// as `<source index>/<relative path>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileEntry {
    pub source_index: u32,
    /// Path relative to the source folder, forward slashes.
    pub rel: String,
    pub abs: PathBuf,
    pub size: u64,
}

/// A junction or symlink inside a save folder. Links are never followed.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedLink {
    pub source_index: u32,
    pub rel: String,
    pub abs: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Collected {
    pub entries: Vec<FileEntry>,
    pub skipped_links: Vec<SkippedLink>,
}

/// List every regular file under each source folder, in a stable order. Symlinks and
/// junctions are not followed; they are reported in `skipped_links` instead. A source
/// folder that does not exist yet contributes nothing.
pub fn collect(sources: &[(u32, PathBuf)]) -> Result<Collected> {
    fn walk(index: u32, dir: &Path, rel: &str, out: &mut Collected) -> Result<()> {
        let read = match fs::read_dir(dir) {
            Ok(r) => r,
            Err(e) if rel.is_empty() && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for entry in read {
            let entry = entry?;
            let ft = entry.file_type()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // A restore's working folder (left by a crash, or belonging to a restore of a
            // neighbouring folder) is never save data.
            if name.starts_with(STAGING_PREFIX) {
                continue;
            }
            let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if ft.is_symlink() {
                out.skipped_links.push(SkippedLink { source_index: index, rel: child_rel, abs: entry.path() });
                continue;
            }
            if ft.is_dir() {
                walk(index, &entry.path(), &child_rel, out)?;
            } else if ft.is_file() {
                out.entries.push(FileEntry { source_index: index, rel: child_rel, abs: entry.path(), size: entry.metadata()?.len() });
                if out.entries.len() > MAX_FILES {
                    return Err(Error::validation("Too many files in the save folders. Check that they point at save data only."));
                }
            }
        }
        Ok(())
    }
    let mut out = Collected::default();
    for (index, dir) in sources {
        walk(*index, dir, "", &mut out)?;
    }
    out.entries.sort_by(|a, b| a.source_index.cmp(&b.source_index).then_with(|| a.rel.cmp(&b.rel)));
    out.skipped_links.sort_by(|a, b| a.source_index.cmp(&b.source_index).then_with(|| a.rel.cmp(&b.rel)));
    Ok(out)
}

/// The files of [`collect`], without the report of skipped links.
#[cfg(test)]
pub fn collect_files(sources: &[(u32, PathBuf)]) -> Result<Vec<FileEntry>> {
    Ok(collect(sources)?.entries)
}

/// Every junction or symlink under `dir` (not following any). Empty when `dir` is missing.
pub fn find_links(dir: &Path) -> io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, top: bool, out: &mut Vec<PathBuf>) -> io::Result<()> {
        let read = match fs::read_dir(dir) {
            Ok(r) => r,
            Err(e) if top && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in read {
            let entry = entry?;
            let ft = entry.file_type()?;
            if entry.file_name().to_string_lossy().starts_with(STAGING_PREFIX) {
                continue;
            }
            if ft.is_symlink() {
                out.push(entry.path());
            } else if ft.is_dir() {
                walk(&entry.path(), false, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, true, &mut out)?;
    out.sort();
    Ok(out)
}

/// SHA-256 of a piece of text, as lowercase hex.
pub fn hash_text(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// One line of the content hash. It does not depend on absolute paths or timestamps.
pub(crate) fn hash_line(source_index: u32, rel: &str, size: u64, file_hash: &str) -> String {
    format!("{}\0{}\0{}\0{}\n", source_index, rel.to_lowercase(), size, file_hash)
}

fn system_time(t: zip::DateTime) -> Option<SystemTime> {
    let secs = NaiveDate::from_ymd_opt(t.year() as i32, t.month() as u32, t.day() as u32)?
        .and_hms_opt(t.hour() as u32, t.minute() as u32, t.second() as u32)?
        .and_utc()
        .timestamp();
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).ok()?))
}

pub fn parse_manifest(text: &str) -> Result<BackupManifest> {
    let invalid = || Error::Archive("Not a Fireplace backup (manifest missing or invalid).".into());
    let m: BackupManifest = serde_json::from_str(text).map_err(|_| invalid())?;
    if m.app != APP_TAG || m.format_version != 1 || m.hash.is_empty() || DateTime::parse_from_rfc3339(&m.created_at).is_err() {
        return Err(invalid());
    }
    let mut seen = std::collections::BTreeSet::new();
    if m.sources.iter().any(|s| s.index > 9999 || !seen.insert(s.index)) {
        return Err(Error::Archive("Backup manifest has an invalid source entry.".into()));
    }
    Ok(m)
}

pub fn read_manifest(zip_path: &Path) -> Result<BackupManifest> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    let mut file = match archive.by_name(MANIFEST_NAME) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => {
            return Err(Error::Archive("Not a Fireplace backup (manifest missing or invalid).".into()))
        }
        Err(e) => return Err(e.into()),
    };
    if file.size() > MAX_MANIFEST_BYTES {
        return Err(Error::Archive("Backup manifest is unreasonably large.".into()));
    }
    let mut text = String::new();
    (&mut file).take(MAX_MANIFEST_BYTES).read_to_string(&mut text)?;
    parse_manifest(&text)
}

fn is_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit())
}

fn unsafe_entry(name: &str) -> Error {
    Error::Archive(format!("Unsafe path in backup: {name:?}"))
}

struct ParsedEntry {
    source_index: u32,
    /// As stored: forward slashes.
    rel: String,
    rel_path: PathBuf,
}

/// Check an entry name. `Ok(None)` is the manifest or a directory entry.
fn parse_entry(name: &str) -> Result<Option<ParsedEntry>> {
    if name == MANIFEST_NAME {
        return Ok(None);
    }
    if name.contains('\\') || name.contains('\0') {
        return Err(unsafe_entry(name));
    }
    let rest = name.strip_prefix("saves/").ok_or_else(|| Error::Archive(format!("Unexpected entry in backup: {name:?}")))?;
    let (index, rel) = rest.split_once('/').ok_or_else(|| Error::Archive(format!("Unexpected entry in backup: {name:?}")))?;
    if index.is_empty() || index.len() > 4 || !index.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Archive(format!("Unexpected entry in backup: {name:?}")));
    }
    if rel.is_empty() || rel.ends_with('/') {
        return Ok(None); // directory entry
    }
    let mut rel_path = PathBuf::new();
    for seg in rel.split('/') {
        let bad_char = seg.chars().any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | ':') || c.is_control());
        if seg.is_empty() || seg == "." || seg == ".." || bad_char || is_device_name(seg) || seg.ends_with(' ') || seg.ends_with('.') {
            return Err(unsafe_entry(name));
        }
        rel_path.push(seg);
    }
    let source_index = index.parse::<u32>().map_err(|_| unsafe_entry(name))?;
    Ok(Some(ParsedEntry { source_index, rel: rel.to_string(), rel_path }))
}

/// Map a zip entry name to its destination. `Ok(None)` means "not a file to write"
/// (the manifest, a directory entry, or a source that is not being restored).
/// Anything that could land outside its target folder is an error.
pub fn resolve_entry_target(name: &str, targets: &BTreeMap<u32, PathBuf>) -> Result<Option<(PathBuf, PathBuf)>> {
    let Some(entry) = parse_entry(name)? else { return Ok(None) };
    let Some(root) = targets.get(&entry.source_index) else {
        return Ok(None);
    };
    let target = root.join(&entry.rel_path);
    let (root_s, target_s) = (path_string(root), path_string(&target));
    if !paths::is_inside(&root_s, &target_s) || paths::same_path(&root_s, &target_s) {
        return Err(unsafe_entry(name));
    }
    Ok(Some((root.clone(), target)))
}

fn too_big() -> Error {
    Error::Archive("The backup is larger than it claims to be, or unreasonably large. It was not restored.".into())
}

/// Check every entry of the archive against `targets` without writing anything:
/// entry names, links, the number of entries and the sizes the archive declares.
/// (Declared sizes can lie; extraction counts the real bytes.)
pub fn validate_backup(zip_path: &Path, targets: &BTreeMap<u32, PathBuf>, limits: &Limits) -> Result<()> {
    let mut archive = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    if archive.len() > limits.max_entries {
        return Err(Error::Archive("The backup holds an unreasonable number of files. It was not restored.".into()));
    }
    let mut declared = 0u64;
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name()?.into_owned();
        if file.is_symlink() {
            return Err(Error::Archive(format!("Backup contains a link, which is not allowed: {name:?}")));
        }
        if file.is_dir() {
            continue;
        }
        resolve_entry_target(&name, targets)?;
        if name != MANIFEST_NAME {
            declared = declared.saturating_add(file.size());
            if declared > limits.max_total_bytes {
                return Err(too_big());
            }
        }
    }
    Ok(())
}

/// A save folder that holds a link cannot be rolled back faithfully (links are never
/// backed up), so a restore into it is refused before anything is touched.
fn refuse_links(root: &Path) -> Result<()> {
    if let Some(link) = find_links(root)?.first() {
        return Err(Error::validation(format!(
            "The save folder contains a link (junction or symlink) at \"{}\". Fireplace does not back up or restore through links, so nothing was changed. Remove the link, or set the save folder to the real location, and try again.",
            link.display()
        )));
    }
    Ok(())
}

/// The checks staging makes on the save folders themselves (each is a folder, or not
/// there yet, and holds no link), without staging anything: for a restore that has
/// other work to do first to refuse before it starts.
pub fn check_targets(targets: &BTreeMap<u32, PathBuf>) -> Result<()> {
    for root in targets.values() {
        let (real_root, exists) = real_location(root)?;
        if exists && !real_root.is_dir() {
            return Err(Error::validation(format!("The save folder \"{}\" is not a folder.", root.display())));
        }
        refuse_links(&real_root)?;
    }
    Ok(())
}

/// The real location of `path`, resolving any link in its existing part. Returns the
/// resolved path and whether `path` itself exists.
pub fn real_location(path: &Path) -> io::Result<(PathBuf, bool)> {
    let mut existing = path;
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if existing.exists() {
            break;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name);
                existing = parent;
            }
            _ => return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not reachable", path.display()))),
        }
    }
    let mut real = fs::canonicalize(existing)?;
    let exists = missing.is_empty();
    for name in missing.iter().rev() {
        real.push(name);
    }
    Ok((real, exists))
}

struct StagedRoot {
    /// The save folder, with links resolved.
    root: PathBuf,
    /// `<beside the save folder>\.fireplace-restore-<random>`.
    stage: PathBuf,
}

impl StagedRoot {
    fn new_dir(&self) -> PathBuf {
        self.stage.join("new")
    }
    fn old_dir(&self) -> PathBuf {
        self.stage.join("old")
    }
}

const JOURNAL_NAME: &str = "journal.json";
/// Prefix of a staging folder that has been taken out of play: recovery no longer
/// looks at it, and it holds files the user may still want.
pub const LEFTOVERS_PREFIX: &str = "fireplace-restore-leftovers-";

/// One top-level entry of a folder, with enough about it to tell later whether it is
/// still the very same thing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalEntry {
    name: String,
    /// For a file: its size and modified time. For a folder: a digest of the sizes and
    /// modified times of every file inside it.
    print: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalFolder {
    /// The save folder, links resolved.
    root: String,
    /// Its staging folder.
    stage: String,
    /// The folder's own entries, which move to `old\`.
    originals: Vec<JournalEntry>,
    /// The staged entries, which move in from `new\`.
    incoming: Vec<JournalEntry>,
}

/// Written before the first file of a restore is moved, and flushed to disk. One
/// journal describes the whole restore, every save folder of it, so that an
/// interrupted restore is undone as a whole or not at all. The same text is put in
/// every staging folder (so the restore can be found from any of its save folders);
/// the copy in the first staging folder is the one that counts, and its `done` flag,
/// written once after every folder has been swapped, is the single point at which the
/// restore becomes final.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwapJournal {
    version: u32,
    #[serde(default)]
    done: bool,
    folders: Vec<JournalFolder>,
}

impl SwapJournal {
    fn main_file(&self) -> Option<PathBuf> {
        self.folders.first().map(|f| Path::new(&f.stage).join(JOURNAL_NAME))
    }

    fn read(file: &Path) -> Option<SwapJournal> {
        fs::read(file).ok().and_then(|b| serde_json::from_slice::<SwapJournal>(&b).ok()).filter(|j| j.version == 2 && !j.folders.is_empty())
    }
}

fn modified_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

/// See [`JournalEntry::print`]. Moving an entry does not change its fingerprint;
/// writing to it (or to anything inside it) does.
fn fingerprint(path: &Path) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Ok(format!("f:{}:{}", meta.len(), modified_nanos(&meta)));
    }
    fn walk(dir: &Path, rel: &str, lines: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let ft = entry.file_type()?;
            if ft.is_dir() && !ft.is_symlink() {
                lines.push(format!("d\0{child}"));
                walk(&entry.path(), &child, lines)?;
            } else {
                let meta = entry.metadata()?;
                lines.push(format!("f\0{child}\0{}\0{}", meta.len(), modified_nanos(&meta)));
            }
        }
        Ok(())
    }
    let mut lines = Vec::new();
    walk(path, "", &mut lines)?;
    lines.sort();
    let mut hasher = Sha256::new();
    for line in &lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    Ok(format!("d:{}", hex(&hasher.finalize())))
}

fn journal_entries(dir: &Path) -> io::Result<Vec<JournalEntry>> {
    children(dir)?
        .iter()
        .map(|p| Ok(JournalEntry { name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), print: fingerprint(p)? }))
        .collect()
}

fn entry_names(dir: &Path) -> io::Result<Vec<String>> {
    Ok(children(dir)?.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// What undoing one folder's swap would involve, worked out without touching anything.
struct UndoPlan {
    /// Incoming entries now in the save folder, to go back to `new\`.
    take_out: Vec<String>,
    /// Originals now in `old\`, to go back to the save folder.
    put_back: Vec<String>,
}

/// Look at a folder as it is now and decide how its swap can be undone. `Ok(None)`
/// means it cannot be, because the folder is no longer in a state the interrupted
/// swap could have left: something in it was changed, added or replaced since. In
/// that case the save folder has moved on (the user restored or played) and must not
/// be touched.
///
/// Every entry in the save folder has to be accounted for: either an original that
/// never left (same name, unchanged, nothing of that name in `old\`), or an incoming
/// entry (same name, unchanged since it was staged). Nothing else may be there.
fn plan_undo(folder: &JournalFolder) -> io::Result<Option<UndoPlan>> {
    let root = Path::new(&folder.root);
    let old_dir = Path::new(&folder.stage).join("old");
    let mut plan = UndoPlan { take_out: Vec::new(), put_back: Vec::new() };
    let in_root = if root.is_dir() { entry_names(root)? } else { Vec::new() };
    for name in &in_root {
        let original = folder.originals.iter().find(|e| &e.name == name);
        let incoming = folder.incoming.iter().find(|e| &e.name == name);
        let displaced = exists(&old_dir.join(name));
        let now = fingerprint(&root.join(name))?;
        match (original, incoming) {
            // Its original is in `old\` (or it never had one): this is the incoming entry.
            (_, Some(inc)) if original.is_none() || displaced => {
                if inc.print != now {
                    return Ok(None);
                }
                plan.take_out.push(name.clone());
            }
            // An original that was never moved.
            (Some(orig), _) if !displaced => {
                if orig.print != now {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
    if old_dir.is_dir() {
        for name in entry_names(&old_dir)? {
            if !folder.originals.iter().any(|e| e.name == name) {
                return Ok(None); // something in `old\` the journal knows nothing about
            }
            plan.put_back.push(name);
        }
    }
    Ok(Some(plan))
}

fn undo_folder(folder: &JournalFolder, plan: &UndoPlan, mv: &dyn Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    let root = Path::new(&folder.root);
    let stage = Path::new(&folder.stage);
    for name in &plan.take_out {
        fs::create_dir_all(stage.join("new"))?;
        mv(&root.join(name), &stage.join("new").join(name))?;
    }
    if !plan.put_back.is_empty() {
        // The save folder itself may have been deleted since; its files still need a home.
        fs::create_dir_all(root)?;
    }
    for name in &plan.put_back {
        mv(&stage.join("old").join(name), &root.join(name))?;
    }
    Ok(())
}

/// True when a staging folder holds only what a restore itself put there and can
/// account for: its journal, staged files that were never the user's, and (when
/// `originals_expected`) the files the finished restore replaced. Only such a folder
/// is ever deleted.
fn only_accounted_for(folder: &JournalFolder, originals_expected: bool) -> bool {
    let stage = Path::new(&folder.stage);
    let Ok(top) = entry_names(stage) else { return false };
    if top.iter().any(|n| n != JOURNAL_NAME && n != "new" && n != "old") {
        return false;
    }
    let names_in = |sub: &str| if stage.join(sub).is_dir() { entry_names(&stage.join(sub)).ok() } else { Some(Vec::new()) };
    let (Some(new), Some(old)) = (names_in("new"), names_in("old")) else { return false };
    new.iter().all(|n| folder.incoming.iter().any(|e| &e.name == n))
        && if originals_expected { old.iter().all(|n| folder.originals.iter().any(|e| &e.name == n)) } else { old.is_empty() }
}

/// Take a staging folder out of play without deleting anything in it: it is renamed
/// so that recovery never looks at it again. Returns where it now is.
fn set_aside(stage: &Path) -> PathBuf {
    let Some(parent) = stage.parent() else { return stage.to_path_buf() };
    let aside = parent.join(format!("{LEFTOVERS_PREFIX}{}", random_hex(4)));
    let _ = fs::remove_file(stage.join(JOURNAL_NAME));
    match fs::rename(stage, &aside) {
        Ok(()) => aside,
        Err(_) => stage.to_path_buf(),
    }
}

/// Delete a staging folder if everything in it is accounted for; otherwise set it aside.
fn retire(folder: &JournalFolder, originals_expected: bool) -> Option<PathBuf> {
    let stage = Path::new(&folder.stage);
    if !stage.exists() {
        return None;
    }
    if only_accounted_for(folder, originals_expected) {
        let _ = fs::remove_dir_all(stage);
        None
    } else {
        Some(set_aside(stage))
    }
}

/// Finish clearing away a restore that is known to have finished (`folders` are its
/// staging folders, the first one first).
///
/// The same rules as the clean-up right after a restore, so that being cut off here
/// can never make a finished restore look unfinished: first every copy of the
/// journal that can be reached is made to say `done`; then the staging folders are
/// deleted last to first, and the first one (whose journal the others are judged by)
/// goes only when each of the others is either gone or carries `done` itself. A
/// folder that cannot be seen right now (its drive is unplugged) is neither: the
/// first staging folder is then kept, for the next time.
///
/// `steps` exists for tests, to stop part-way: one step per copy marked, then one
/// per folder deleted.
fn finish_clean_up(folders: &[JournalFolder], steps: usize) {
    let mut left = steps;
    let mut step = || {
        let go = left > 0;
        left = left.saturating_sub(1);
        go
    };
    let says_done = |folder: &JournalFolder| SwapJournal::read(&Path::new(&folder.stage).join(JOURNAL_NAME)).is_some_and(|j| j.done);
    for folder in folders {
        let file = Path::new(&folder.stage).join(JOURNAL_NAME);
        if let Some(mut copy) = SwapJournal::read(&file).filter(|j| !j.done) {
            if !step() {
                return;
            }
            copy.done = true;
            if let Ok(text) = serde_json::to_string_pretty(&copy) {
                let _ = crate::fsutil::write_atomic(&file, text.as_bytes());
            }
        }
    }
    for folder in folders.iter().skip(1).rev() {
        if Path::new(&folder.stage).exists() {
            if !step() {
                return;
            }
            retire(folder, true);
        }
    }
    let Some(main) = folders.first() else { return };
    let settled = |folder: &JournalFolder| {
        let stage = Path::new(&folder.stage);
        let visible = stage.parent().is_some_and(Path::is_dir);
        says_done(folder) || (visible && !stage.exists())
    };
    if folders.iter().skip(1).all(settled) && step() {
        retire(main, true);
    }
}

/// What was found, and done, about a restore that never finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    /// The interrupted restore was undone: every save folder of it holds what it held
    /// before that restore. `kept` lists folders with files that could not be
    /// accounted for and were therefore not deleted (normally empty).
    RolledBack { roots: Vec<PathBuf>, kept: Vec<PathBuf> },
    /// The save folders have changed since the restore was interrupted (the user
    /// restored something else, or played). They were left exactly as they are. The
    /// files from before the interrupted restore are kept in `leftovers`.
    MovedOn { roots: Vec<PathBuf>, leftovers: Vec<PathBuf> },
    /// The restore could not be undone right now (a file is in use, a drive is
    /// missing). Nothing was deleted; it will be tried again. The original files that
    /// were moved aside are in `originals`.
    Failed { roots: Vec<PathBuf>, originals: Vec<PathBuf>, reason: String },
}

/// What the staging folders beside a save folder say about restores of it.
#[derive(Default)]
struct Found {
    /// A restore that started swapping and is not known to have finished.
    unfinished: Option<SwapJournal>,
    /// Restores positively known to have finished, each with its staging folders
    /// (first one first): only clean-up is left.
    finished: Vec<Vec<JournalFolder>>,
    /// Staging folders that never got as far as a journal and hold only unpacked files.
    unpacked_only: Vec<PathBuf>,
}

/// Look, and only look: nothing is moved or deleted here.
///
/// A restore counts as finished only on positive evidence: the `done` flag in the
/// first staging folder's journal, or in this folder's own copy. If the first staging
/// folder cannot be read (its drive is unplugged, its parent was renamed) and this
/// copy does not say done, the restore is treated as unsettled. It is never assumed
/// finished because something is missing: that assumption would delete the user's
/// original files.
fn inspect(save_folder: &Path) -> Found {
    let mut found = Found::default();
    let Ok((root, _)) = real_location(save_folder) else { return found };
    let Some(beside) = root.parent() else { return found };
    let Ok(read) = fs::read_dir(beside) else { return found };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false);
        if !name.starts_with(STAGING_PREFIX) || !is_dir {
            continue;
        }
        let stage = entry.path();
        let Some(copy) = SwapJournal::read(&stage.join(JOURNAL_NAME)) else {
            if !stage.join(JOURNAL_NAME).exists() && entry_names(&stage).map(|names| names.iter().all(|n| n == "new")).unwrap_or(false) {
                found.unpacked_only.push(stage);
            }
            continue;
        };
        let Some(mine) = copy.folders.iter().find(|f| Path::new(&f.root) == root && Path::new(&f.stage) == stage) else { continue };
        // The copy in the first staging folder is the one that counts, when it can be read.
        let main = copy.main_file().and_then(|file| SwapJournal::read(&file));
        match main {
            Some(main) if main.done => found.finished.push(main.folders.clone()),
            Some(main) => found.unfinished = Some(main),
            None if copy.done => found.finished.push(vec![mine.clone()]),
            None => found.unfinished = Some(copy),
        }
    }
    found
}

/// True while a restore involving this save folder is unfinished. Until it has been
/// settled the folder must not be restored into, backed up, or played from.
/// Strictly read-only: safe to call at any time, with or without the game held.
pub fn restore_unfinished(save_folder: &Path) -> bool {
    inspect(save_folder).unfinished.is_some()
}

/// Look beside a save folder for what an interrupted restore left behind, and settle
/// it. Safe to call at any time; when there is nothing to settle it does nothing.
///
/// The restore is undone as a whole (all of its save folders) only if every one of
/// them is still exactly as the interruption left it. If any has changed since, none
/// is touched and the leftovers are set aside. Either way this fires at most once per
/// interrupted restore; only [`Recovery::Failed`] leaves it to be tried again.
///
/// The caller must make sure no restore of this game is running at the same time.
pub fn recover_interrupted(save_folder: &Path) -> Option<Recovery> {
    recover_with(save_folder, false, &|from, to| fs::rename(from, to))
}

/// [`recover_interrupted`] for the moment the app starts, when nothing else can be
/// running: additionally clears away staging folders of restores that were cut off
/// while still unpacking (they hold nothing of the user's).
pub fn recover_at_startup(save_folder: &Path) -> Option<Recovery> {
    recover_with(save_folder, true, &|from, to| fs::rename(from, to))
}

fn recover_with(save_folder: &Path, tidy: bool, mv: &dyn Fn(&Path, &Path) -> io::Result<()>) -> Option<Recovery> {
    let found = inspect(save_folder);
    // Clean-up that was cut short. Only restores positively known to have finished.
    for folders in &found.finished {
        finish_clean_up(folders, usize::MAX);
    }
    if tidy {
        for stage in &found.unpacked_only {
            let _ = fs::remove_dir_all(stage);
        }
    }
    let journal = found.unfinished?;
    let roots: Vec<PathBuf> = journal.folders.iter().map(|f| PathBuf::from(&f.root)).collect();
    let old_dirs = || journal.folders.iter().map(|f| Path::new(&f.stage).join("old")).filter(|d| d.is_dir()).collect::<Vec<_>>();
    // A restore is undone as a whole. If part of it cannot even be reached (a staging
    // folder on an unplugged drive, a renamed parent), nothing is undone and nothing
    // is deleted: it stays unsettled until that part is back or the user gives up on it.
    if let Some(missing) = journal.folders.iter().find(|f| !Path::new(&f.stage).is_dir()) {
        return Some(Recovery::Failed {
            roots,
            originals: old_dirs(),
            reason: format!("part of that restore is in \"{}\", which cannot be reached right now", missing.stage),
        });
    }
    // Decide for the whole restore before moving anything.
    let mut plans = Vec::new();
    for folder in &journal.folders {
        match plan_undo(folder) {
            Ok(Some(plan)) => plans.push(plan),
            Ok(None) => {
                let leftovers = journal.folders.iter().filter(|f| Path::new(&f.stage).exists()).map(|f| set_aside(Path::new(&f.stage))).collect();
                return Some(Recovery::MovedOn { roots, leftovers });
            }
            Err(e) => return Some(Recovery::Failed { roots, originals: old_dirs(), reason: e.to_string() }),
        }
    }
    for (folder, plan) in journal.folders.iter().zip(&plans) {
        if let Err(e) = undo_folder(folder, plan, mv) {
            return Some(Recovery::Failed { roots, originals: old_dirs(), reason: e.to_string() });
        }
    }
    let kept = journal.folders.iter().filter_map(|f| retire(f, false)).collect();
    Some(Recovery::RolledBack { roots, kept })
}

/// Give up on undoing an interrupted restore: the save folders stay as they are now,
/// and what the restore left behind is set aside (never deleted). Returns where.
pub fn abandon_interrupted(save_folder: &Path) -> Vec<PathBuf> {
    match inspect(save_folder).unfinished {
        Some(journal) => journal.folders.iter().filter(|f| Path::new(&f.stage).exists()).map(|f| set_aside(Path::new(&f.stage))).collect(),
        None => Vec::new(),
    }
}

/// A backup that has been fully extracted and checked, waiting beside the save folders
/// to be swapped in. Dropping it without [`Staged::commit`] removes the staging folders.
pub struct Staged {
    roots: Vec<StagedRoot>,
    pub files_written: u64,
    /// Bytes decompressed, over all sources in the archive.
    pub total_bytes: u64,
    /// Content hash of everything in the archive, in the manifest's format.
    pub hash: String,
    /// Set when the staging folders hold the user's original files and must survive.
    keep: bool,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        self.clean_up(usize::MAX);
    }
}

impl Staged {
    /// Delete the staging folders: the first one last. While it exists, its journal
    /// is what the other folders' leftovers are judged by; deleted first, a power cut
    /// in the middle of the clean-up would leave them without it. `steps` exists for
    /// tests, to stop part-way.
    fn clean_up(&self, steps: usize) {
        for r in self.roots.iter().rev().take(steps) {
            // Only ever the folder this restore created, identified by its random name.
            let _ = fs::remove_dir_all(&r.stage);
        }
    }
}

/// Why swapping the restored files in did not complete.
#[derive(Debug)]
pub struct CommitFailure {
    pub error: Error,
    /// True when every original file is back where it was.
    pub rolled_back: bool,
    /// Folders still holding original save files (only when `rolled_back` is false).
    pub originals: Vec<PathBuf>,
}

fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
    out.sort();
    Ok(out)
}

/// Validate the archive and the target folders, then extract into staging folders next
/// to the targets (same volume), verifying each entry's CRC and computing the content
/// hash on the way. Nothing inside a save folder is touched.
pub fn stage_backup(zip_path: &Path, targets: &BTreeMap<u32, PathBuf>, limits: &Limits) -> Result<Staged> {
    stage_backup_reporting(zip_path, targets, limits, &|_, _| {})
}

/// [`stage_backup`], calling `progress(bytes unpacked, bytes the archive declares)` as it goes.
pub fn stage_backup_reporting(zip_path: &Path, targets: &BTreeMap<u32, PathBuf>, limits: &Limits, progress: &dyn Fn(u64, u64)) -> Result<Staged> {
    validate_backup(zip_path, targets, limits)?;
    let (mut staged, real) = begin_staging(targets)?;

    let mut archive = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    let mut declared = 0u64;
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        if !file.is_dir() && file.name()? != MANIFEST_NAME {
            declared = declared.saturating_add(file.size());
        }
    }
    progress(0, declared);
    let mut lines: Vec<(u32, String, String)> = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name()?.into_owned();
        let Some(entry) = parse_entry(&name)? else { continue };
        let modified = file.last_modified().and_then(system_time);
        // The zip reader checks the entry's CRC when it reaches the end.
        let (size, file_hash) = stage_entry(&mut staged, &real, &entry, &name, &mut file, modified, limits, &mut buf, &|done| progress(done, declared))?;
        lines.push((entry.source_index, entry.rel.clone(), hash_line(entry.source_index, &entry.rel, size, &file_hash)));
    }
    staged.hash = content_of(lines);
    Ok(staged)
}

/// One file of an incremental backup, to be unpacked from its content blob.
#[derive(Debug, Clone, PartialEq)]
pub struct BlobFile {
    pub source_index: u32,
    /// Path relative to the source folder, forward slashes.
    pub rel: String,
    /// The zlib-compressed content on disk.
    pub blob: PathBuf,
    /// SHA-256 of the uncompressed content, which the blob must reproduce exactly.
    pub hash: String,
    /// Size the backup records for the file.
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// A file already on this PC with exactly this content, to take the bytes from
    /// instead of the blob (which then need not exist).
    pub reuse: Option<Reuse>,
}

/// A file on this PC known to hold a backed-up file's exact bytes: it was read in full
/// and hashed moments ago, and is used only if it is still exactly as it was then
/// (same file, size, last-write and change time). It must sit in a save folder being
/// restored, so that its own name goes away with the swap.
#[derive(Debug, Clone, PartialEq)]
pub struct Reuse {
    pub path: PathBuf,
    /// What identified the file when it was read; `None` where the volume cannot say
    /// (FAT, exFAT). Without one the file is never linked, only copied, every byte hashed
    /// against the record.
    pub stamp: Option<crate::hashcache::FileStamp>,
    /// Give the staged file the same data as this one (a hard link: no bytes move). At
    /// most one staged file may do so per source file, or two restored files would
    /// share their data. `false`: copy, hashing the bytes on the way.
    pub link: bool,
}

fn changed_meanwhile(rel: &str) -> Error {
    Error::Archive(format!("A save file ({rel:?}) changed while the restore was being prepared, so nothing was restored. Nothing was changed; try again."))
}

/// [`stage_backup_reporting`] for an incremental backup: the same checks, the same
/// staging folders and the same swap, with each file's bytes coming from its blob. Every
/// blob is decompressed and hashed on the way, and must match the hash it is filed under.
pub fn stage_blobs_reporting(files: &[BlobFile], targets: &BTreeMap<u32, PathBuf>, limits: &Limits, progress: &dyn Fn(u64, u64)) -> Result<Staged> {
    if files.len() > limits.max_entries {
        return Err(Error::Archive("The backup holds an unreasonable number of files. It was not restored.".into()));
    }
    let mut declared = 0u64;
    let mut parsed = Vec::with_capacity(files.len());
    for f in files {
        let name = format!("saves/{}/{}", f.source_index, f.rel);
        resolve_entry_target(&name, targets)?;
        let entry = parse_entry(&name)?.ok_or_else(|| unsafe_entry(&name))?;
        declared = declared.saturating_add(f.size);
        if declared > limits.max_total_bytes {
            return Err(too_big());
        }
        if f.reuse.is_none() && !f.blob.is_file() {
            return Err(Error::Archive(format!("Part of this backup is missing ({:?}), so it was not restored. Nothing was changed.", f.rel)));
        }
        parsed.push((name, entry));
    }
    let (mut staged, real) = begin_staging(targets)?;
    progress(0, declared);
    let mut lines: Vec<(u32, String, String)> = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    for (f, (name, entry)) in files.iter().zip(&parsed) {
        if let Some(reuse) = &f.reuse {
            if let Some(slot) = real.get(&entry.source_index) {
                let dest = staged.roots[*slot].new_dir().join(&entry.rel_path);
                if reuse_file(&mut staged, reuse, &dest, f, name, limits)? {
                    progress(staged.total_bytes, declared);
                    lines.push((entry.source_index, entry.rel.clone(), hash_line(entry.source_index, &entry.rel, f.size, &f.hash)));
                    continue;
                }
                // Not linked: copied below, every byte hashed against the record.
            }
            // Every byte copied is hashed against the record, so only the file itself is
            // checked here (its change time moves if another restored file is linked to it).
            let mut source = File::open(&reuse.path).map_err(|_| changed_meanwhile(&f.rel))?;
            if let Some(stamp) = &reuse.stamp {
                if !crate::hashcache::FileStamp::of(&source).is_ok_and(|now| now.same_content_as(stamp)) {
                    return Err(changed_meanwhile(&f.rel));
                }
            }
            let (size, file_hash) = stage_entry(&mut staged, &real, entry, name, &mut source, f.modified, limits, &mut buf, &|done| progress(done, declared))?;
            if file_hash != f.hash || size != f.size {
                return Err(changed_meanwhile(&f.rel));
            }
            lines.push((entry.source_index, entry.rel.clone(), hash_line(entry.source_index, &entry.rel, size, &file_hash)));
            continue;
        }
        let mut reader = flate2::read::ZlibDecoder::new(BufReader::new(File::open(&f.blob)?));
        let (size, file_hash) = stage_entry(&mut staged, &real, entry, name, &mut reader, f.modified, limits, &mut buf, &|done| progress(done, declared))?;
        if file_hash != f.hash || size != f.size {
            return Err(Error::Archive(format!(
                "The backup is damaged and was not restored: the stored copy of {:?} does not match its record. Nothing was changed.",
                f.rel
            )));
        }
        lines.push((entry.source_index, entry.rel.clone(), hash_line(entry.source_index, &entry.rel, size, &file_hash)));
    }
    staged.hash = content_of(lines);
    Ok(staged)
}

/// Stage `dest` as another name of the reused file, if it may be linked and still is
/// exactly as it was when it was hashed. `Ok(false)`: not linked (not allowed, or the
/// volume cannot), so the caller copies instead. Nothing is read: the content is the
/// one hashed moments ago, and a write since would have moved the file's change time.
fn reuse_file(staged: &mut Staged, reuse: &Reuse, dest: &Path, f: &BlobFile, name: &str, limits: &Limits) -> Result<bool> {
    let Some(stamp) = reuse.stamp.filter(|_| reuse.link) else { return Ok(false) };
    if crate::hashcache::FileStamp::of_path(&reuse.path).ok() != Some(stamp) || stamp.size != f.size {
        return Err(changed_meanwhile(&f.rel));
    }
    if staged.total_bytes.saturating_add(f.size) > limits.max_total_bytes {
        return Err(too_big());
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::hard_link(&reuse.path, dest) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(Error::Archive(format!("Backup contains the same file twice: {name:?}"))),
        Err(_) => return Ok(false),
    }
    // The link is the same file: same id, size and last-write time (adding a name moves
    // only its change time). Anything else and the link is not trusted.
    match crate::hashcache::FileStamp::of_path(dest) {
        Ok(now) if now.same_content_as(&stamp) => {}
        _ => {
            let _ = fs::remove_file(dest);
            return Err(changed_meanwhile(&f.rel));
        }
    }
    staged.total_bytes += f.size;
    staged.files_written += 1;
    Ok(true)
}

fn content_of(mut lines: Vec<(u32, String, String)>) -> String {
    lines.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut content = Sha256::new();
    for (_, _, line) in &lines {
        content.update(line.as_bytes());
    }
    hex(&content.finalize())
}

/// Resolve the real folders behind `targets`, make sure none of them hides a link, and
/// create an empty staging folder beside each. Returns the staging (with nothing in it
/// yet) and, per source index, which of its folders receives that source.
fn begin_staging(targets: &BTreeMap<u32, PathBuf>) -> Result<(Staged, BTreeMap<u32, usize>)> {
    let mut real: BTreeMap<u32, usize> = BTreeMap::new();
    let mut planned: Vec<(PathBuf, PathBuf)> = Vec::new(); // (real root, where staging goes)
    for (index, root) in targets {
        let (real_root, exists) = real_location(root)?;
        if exists && !real_root.is_dir() {
            return Err(Error::validation(format!("The save folder \"{}\" is not a folder.", root.display())));
        }
        // Always directly beside the save folder, so that an interrupted restore can be
        // found again from the save folder alone.
        let beside = real_root
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| Error::validation(format!("The save folder \"{}\" has no parent folder to work in.", root.display())))?;
        if planned.iter().any(|(other, _)| other.starts_with(&real_root) || real_root.starts_with(other)) {
            return Err(Error::validation("Two of this game's save folders lead to the same place on disk. Remove one of them and try again."));
        }
        refuse_links(&real_root)?;
        real.insert(*index, planned.len());
        planned.push((real_root, beside));
    }

    let mut staged = Staged { roots: Vec::new(), files_written: 0, total_bytes: 0, hash: String::new(), keep: false };
    for (root, beside) in planned {
        // The archive and the targets have passed every check; an empty parent folder
        // for a save folder that does not exist yet is the first thing created.
        fs::create_dir_all(&beside)?;
        let stage = beside.join(format!("{STAGING_PREFIX}{}", random_hex(6)));
        fs::create_dir(&stage)?;
        staged.roots.push(StagedRoot { root, stage });
        fs::create_dir(staged.roots.last().expect("just pushed").new_dir())?;
    }
    Ok((staged, real))
}

/// Unpack one file into its staging folder (or, for a source that is not being
/// restored, just read it so the whole backup is verified), counting real bytes against
/// the limits. Returns its size and content hash.
#[allow(clippy::too_many_arguments)]
fn stage_entry(
    staged: &mut Staged,
    real: &BTreeMap<u32, usize>,
    entry: &ParsedEntry,
    name: &str,
    source: &mut dyn Read,
    modified: Option<SystemTime>,
    limits: &Limits,
    buf: &mut [u8],
    progress: &dyn Fn(u64),
) -> Result<(u64, String)> {
    let mut out = match real.get(&entry.source_index) {
        Some(slot) => {
            let dest = staged.roots[*slot].new_dir().join(&entry.rel_path);
            if let Some(dir) = dest.parent() {
                fs::create_dir_all(dir)?;
            }
            match OpenOptions::new().write(true).create_new(true).open(&dest) {
                Ok(f) => Some(f),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(Error::Archive(format!("Backup contains the same file twice: {name:?}")))
                }
                Err(e) => return Err(e.into()),
            }
        }
        None => None,
    };
    let budget = limits.max_total_bytes - staged.total_bytes;
    // One byte past the budget, so "exactly at the limit" and "over it" can be told apart.
    let mut reader = source.take(budget.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    loop {
        let n = reader.read(buf).map_err(|e| Error::Archive(format!("The backup is damaged and was not restored ({name:?}: {e}).")))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > budget {
            return Err(too_big());
        }
        hasher.update(&buf[..n]);
        if let Some(f) = out.as_mut() {
            f.write_all(&buf[..n])?;
        }
        progress(staged.total_bytes + size);
    }
    staged.total_bytes += size;
    if let Some(f) = out.take() {
        if let Some(t) = modified {
            let _ = f.set_modified(t);
        }
        f.sync_all()?;
        staged.files_written += 1;
    }
    Ok((size, hex(&hasher.finalize())))
}

impl Staged {
    /// Swap the staged files in: each save folder ends up holding exactly what the
    /// backup held. The folder itself stays (only its contents are exchanged). On any
    /// failure everything already moved is moved back.
    pub fn commit(mut self) -> std::result::Result<u64, CommitFailure> {
        self.commit_with(&|from, to| fs::rename(from, to))
    }

    fn commit_with(&mut self, mv: &dyn Fn(&Path, &Path) -> io::Result<()>) -> std::result::Result<u64, CommitFailure> {
        let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut created: Vec<PathBuf> = Vec::new();
        let mut journal: Option<SwapJournal> = None;
        let journal_files: Vec<PathBuf> = self.roots.iter().map(|r| r.stage.join(JOURNAL_NAME)).collect();
        let swap = (|| -> Result<()> {
            for r in &self.roots {
                if !r.root.is_dir() {
                    fs::create_dir_all(&r.root)?;
                    created.push(r.root.clone());
                }
                // Checked again right before the swap: nothing may have slipped in since staging.
                refuse_links(&r.root)?;
            }
            // One journal for the whole restore, on disk in every staging folder
            // before anything moves.
            let mut folders = Vec::new();
            for r in &self.roots {
                folders.push(JournalFolder {
                    root: path_string(&r.root),
                    stage: path_string(&r.stage),
                    originals: journal_entries(&r.root)?,
                    incoming: journal_entries(&r.new_dir())?,
                });
            }
            let record = SwapJournal { version: 2, done: false, folders };
            let text = serde_json::to_string_pretty(&record)?;
            for file in &journal_files {
                crate::fsutil::write_atomic(file, text.as_bytes())?;
            }
            journal = Some(record);
            for r in &self.roots {
                let old_dir = r.old_dir();
                fs::create_dir(&old_dir)?;
                for from in children(&r.root)? {
                    let to = old_dir.join(from.file_name().expect("directory entries have names"));
                    mv(&from, &to)?;
                    moves.push((from, to));
                }
                for from in children(&r.new_dir())? {
                    let to = r.root.join(from.file_name().expect("directory entries have names"));
                    mv(&from, &to)?;
                    moves.push((from, to));
                }
            }
            Ok(())
        })();
        let Err(error) = swap else {
            // Every folder is swapped. This one write makes the whole restore final:
            // from here on, an interrupted clean-up deletes leftovers instead of
            // undoing anything.
            if let (Some(mut record), Some(main)) = (journal, journal_files.first()) {
                record.done = true;
                let text = serde_json::to_string_pretty(&record).ok();
                // The first copy is the instant of finality...
                let marked = text.as_ref().and_then(|text| crate::fsutil::write_atomic(main, text.as_bytes()).ok());
                if marked.is_some() {
                    // ...and then every other copy says so too, so that each staging
                    // folder can vouch for itself if the first is later out of reach.
                    for file in journal_files.iter().skip(1) {
                        if let Some(text) = &text {
                            let _ = crate::fsutil::write_atomic(file, text.as_bytes());
                        }
                    }
                } else {
                    // Could not mark it; removing the journals says the same thing. The
                    // first one goes last: while it is there it decides, so the restore
                    // is never left with only some of its copies saying "undo".
                    for file in journal_files.iter().rev() {
                        let _ = fs::remove_file(file);
                    }
                }
            }
            return Ok(self.files_written);
        };

        let mut rolled_back = true;
        for (from, to) in moves.iter().rev() {
            if mv(to, from).is_err() {
                rolled_back = false;
            }
        }
        if rolled_back {
            for file in &journal_files {
                let _ = fs::remove_file(file);
            }
            for root in created.iter().rev() {
                let _ = fs::remove_dir(root);
            }
            return Err(CommitFailure { error, rolled_back: true, originals: Vec::new() });
        }
        // Original files are stranded in the staging folders: never delete those. The
        // journal stays too: it is what lets the rollback be completed later, and what
        // keeps the game from being restored, backed up or played until it has been.
        self.keep = true;
        let originals = self
            .roots
            .iter()
            .map(StagedRoot::old_dir)
            .filter(|d| fs::read_dir(d).map(|mut r| r.next().is_some()).unwrap_or(false))
            .collect();
        Err(CommitFailure { error, rolled_back: false, originals })
    }
}

/// Writing zip backups. Fireplace has made incremental backups since 0.1.1 and only ever
/// reads zips now (listing, restoring and deleting old ones); the writer stays for the
/// tests, which need zips to read.
#[cfg(test)]
mod zip_writer {
    use super::*;
    use chrono::{Datelike, Timelike, Utc};
    use std::io::BufWriter;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    pub(crate) fn hash_file(path: &Path) -> Result<(u64, String)> {
        let mut hasher = Sha256::new();
        let mut reader = BufReader::new(File::open(path)?);
        let mut buf = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            hasher.update(&buf[..n]);
        }
        Ok((size, hex(&hasher.finalize())))
    }

    /// Content hash of the files as they are on disk right now. Used to decide cheaply
    /// whether anything changed; the hash recorded in a backup comes from
    /// [`write_backup_zip`], which hashes the bytes it actually stores.
    pub fn hash_entries(entries: &[FileEntry]) -> Result<String> {
        let mut hasher = Sha256::new();
        for e in entries {
            let (size, file_hash) = hash_file(&e.abs)?;
            hasher.update(hash_line(e.source_index, &e.rel, size, &file_hash).as_bytes());
        }
        Ok(hex(&hasher.finalize()))
    }

    pub fn entry_name(e: &FileEntry) -> String {
        format!("saves/{}/{}", e.source_index, e.rel)
    }

    fn zip_time(t: SystemTime) -> Option<zip::DateTime> {
        let dt: DateTime<Utc> = t.into();
        zip::DateTime::from_date_and_time(
            u16::try_from(dt.year()).ok()?,
            dt.month() as u8,
            dt.day() as u8,
            dt.hour() as u8,
            dt.minute() as u8,
            dt.second() as u8,
        )
        .ok()
    }

    /// Write the backup zip. Each file is read exactly once: the same bytes go into the
    /// zip and into the content hash, so the manifest always describes what the zip holds
    /// even if a file changes while the backup runs. The manifest is written last, with
    /// the counts, sizes and hash of what was actually stored, and is returned.
    ///
    /// `manifest` supplies everything else (game, time, kind, source paths); its counts
    /// and hash are ignored. `entries` must be in the order [`collect`] returns them.
    pub fn write_backup_zip(zip_path: &Path, manifest: &BackupManifest, entries: &[FileEntry]) -> Result<BackupManifest> {
        write_backup_zip_reporting(zip_path, manifest, entries, &|_, _| {})
    }

    /// [`write_backup_zip`], calling `progress(bytes read, bytes expected)` as it goes.
    pub fn write_backup_zip_reporting(
        zip_path: &Path,
        manifest: &BackupManifest,
        entries: &[FileEntry],
        progress: &dyn Fn(u64, u64),
    ) -> Result<BackupManifest> {
        let expected: u64 = entries.iter().map(|e| e.size).sum();
        progress(0, expected);
        if let Some(dir) = zip_path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut written = manifest.clone();
        written.file_count = 0;
        written.total_bytes = 0;
        for s in &mut written.sources {
            s.file_count = 0;
            s.total_bytes = 0;
        }
        let mut zip = ZipWriter::new(BufWriter::new(File::create(zip_path)?));
        let base = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut content = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        for e in entries {
            let mut file = match File::open(&e.abs) {
                Ok(f) => f,
                // Deleted since it was listed: the backup simply does not contain it.
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            let meta = file.metadata().ok();
            // Decided before the bytes are read, so leave room for a file that is still growing.
            let listed = meta.as_ref().map_or(e.size, |m| m.len().max(e.size));
            let mut options = base.large_file(listed >= 1024 * 1024 * 1024);
            if let Some(t) = meta.and_then(|m| m.modified().ok()).and_then(zip_time) {
                options = options.last_modified_time(t);
            }
            zip.start_file(entry_name(e), options)?;
            let mut hasher = Sha256::new();
            let mut size = 0u64;
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                zip.write_all(&buf[..n])?;
                size += n as u64;
                progress(written.total_bytes + size, expected);
            }
            content.update(hash_line(e.source_index, &e.rel, size, &hex(&hasher.finalize())).as_bytes());
            written.file_count += 1;
            written.total_bytes += size;
            if let Some(s) = written.sources.iter_mut().find(|s| s.index == e.source_index) {
                s.file_count += 1;
                s.total_bytes += size;
            }
        }
        written.hash = hex(&content.finalize());
        zip.start_file(MANIFEST_NAME, base)?;
        zip.write_all(serde_json::to_string_pretty(&written)?.as_bytes())?;
        let mut inner = zip.finish()?;
        inner.flush()?;
        inner.get_ref().sync_all()?;
        Ok(written)
    }

    /// Stage and swap in one go, with the default limits and no manifest hash to compare
    /// against. Real restores go through [`stage_backup`] so they can verify the hash and
    /// take a safety backup between the two steps.
    pub fn extract_backup(zip_path: &Path, targets: &BTreeMap<u32, PathBuf>) -> Result<u64> {
        stage_backup(zip_path, targets, &Limits::default())?.commit().map_err(|f| f.error)
    }
}

#[cfg(test)]
pub use zip_writer::{entry_name, extract_backup, hash_entries, write_backup_zip, write_backup_zip_reporting};

/// For tests here and in the app crate: produce, on disk, exactly what a restore
/// leaves behind when it is cut off part-way through its swap.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use super::*;
    use std::cell::Cell;

    /// Stage `zip_path` for `targets`, perform the first `completed_moves` moves of the
    /// swap, and stop dead: no rollback, no clean-up, the journal left unfinished.
    pub fn leave_interrupted(zip_path: &Path, targets: &BTreeMap<u32, PathBuf>, completed_moves: usize) -> Result<()> {
        interrupt(stage_backup(zip_path, targets, &Limits::default())?, completed_moves)
    }

    /// [`leave_interrupted`] for an incremental backup's files.
    pub fn leave_interrupted_blobs(files: &[BlobFile], targets: &BTreeMap<u32, PathBuf>, completed_moves: usize) -> Result<()> {
        interrupt(stage_blobs_reporting(files, targets, &Limits::default(), &|_, _| {})?, completed_moves)
    }

    fn interrupt(mut staged: Staged, completed_moves: usize) -> Result<()> {
        let moves = Cell::new(0usize);
        // Every move after the cut-off fails, including the ones that would undo.
        let outcome = staged.commit_with(&|from, to| {
            if moves.get() >= completed_moves {
                return Err(io::Error::other("interrupted"));
            }
            moves.set(moves.get() + 1);
            fs::rename(from, to)
        });
        staged.keep = true;
        match outcome {
            Ok(_) => Err(Error::Other("the swap completed; nothing was interrupted".into())),
            Err(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};
    use std::cell::Cell;

    fn write(path: &Path, data: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn manifest(entries: &[FileEntry]) -> BackupManifest {
        BackupManifest {
            format_version: 1,
            app: APP_TAG.into(),
            game_id: "g1".into(),
            game_name: "Game".into(),
            backup_key: "Game".into(),
            created_at: "2026-01-02T03:04:05Z".into(),
            kind: BackupKind::Manual,
            sources: vec![ManifestSource { index: 0, path: "%APPDATA%\\Game".into(), file_count: entries.len() as u64, total_bytes: 0 }],
            file_count: 0,
            total_bytes: 0,
            hash: String::new(),
            skipped_links: Vec::new(),
        }
    }

    fn targets(root: &Path) -> BTreeMap<u32, PathBuf> {
        [(0u32, root.to_path_buf())].into_iter().collect()
    }

    /// Build a zip with arbitrary (possibly hostile) entry names.
    fn raw_zip(path: &Path, names: &[&str]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for n in names {
            zip.start_file(*n, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    /// A backup of `files` (relative path, contents) for source 0.
    fn backup_of(dir: &Path, files: &[(&str, &[u8])]) -> (PathBuf, BackupManifest) {
        let src = dir.join(format!("src-{}", random_hex(3)));
        fs::create_dir_all(&src).unwrap();
        for (rel, data) in files {
            write(&src.join(rel), data);
        }
        let entries = collect_files(&[(0, src)]).unwrap();
        let zip_path = dir.join(format!("backup-{}.zip", random_hex(3)));
        let m = write_backup_zip(&zip_path, &manifest(&entries), &entries).unwrap();
        (zip_path, m)
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn make_junction(link: &Path, target: &Path) {
        fs::create_dir_all(target).unwrap();
        let status = std::process::Command::new(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()))
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }

    #[test]
    fn collect_is_sorted_and_hash_tracks_content_not_location() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for root in [a.path(), b.path()] {
            write(&root.join("slot2/save.dat"), b"two");
            write(&root.join("slot1/save.dat"), b"one");
            write(&root.join("options.ini"), b"vsync=1");
        }
        let ea = collect_files(&[(0, a.path().to_path_buf())]).unwrap();
        let eb = collect_files(&[(0, b.path().to_path_buf())]).unwrap();
        let rels: Vec<_> = ea.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(rels, vec!["options.ini", "slot1/save.dat", "slot2/save.dat"]);
        assert_eq!(hash_entries(&ea).unwrap(), hash_entries(&eb).unwrap());

        write(&b.path().join("slot1/save.dat"), b"ONE");
        let eb = collect_files(&[(0, b.path().to_path_buf())]).unwrap();
        assert_ne!(hash_entries(&ea).unwrap(), hash_entries(&eb).unwrap());

        assert!(collect_files(&[(0, a.path().join("missing"))]).unwrap().is_empty());
    }

    #[test]
    fn zip_round_trip_restores_bytes_and_manifest() {
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        write(&src.path().join("a.sav"), b"alpha");
        write(&src.path().join("deep/er/b.sav"), &vec![7u8; 100_000]);
        write(&src.path().join("empty.cfg"), b"");
        let entries = collect_files(&[(0, src.path().to_path_buf())]).unwrap();
        let hash = hash_entries(&entries).unwrap();
        let zip_path = out.path().join("b.zip");
        let written = write_backup_zip(&zip_path, &manifest(&entries), &entries).unwrap();
        assert_eq!(written.hash, hash, "the streamed hash equals the hash of the files on disk");
        assert_eq!((written.file_count, written.total_bytes), (3, 100_005));
        assert_eq!((written.sources[0].file_count, written.sources[0].total_bytes), (3, 100_005));

        let m = read_manifest(&zip_path).unwrap();
        assert_eq!(m, written);
        assert_eq!(m.sources[0].path, "%APPDATA%\\Game");

        let dest = out.path().join("restored");
        let staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        assert_eq!(staged.hash, hash, "extraction recomputes the same hash from the zip's bytes");
        assert_eq!(staged.total_bytes, 100_005);
        assert!(!dest.exists(), "staging does not touch the save folder");
        assert_eq!(staged.commit().unwrap(), 3);
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"alpha");
        assert_eq!(fs::read(dest.join("deep/er/b.sav")).unwrap().len(), 100_000);
        let restored = collect_files(&[(0, dest.clone())]).unwrap();
        assert_eq!(hash_entries(&restored).unwrap(), hash);
        assert_eq!(restored.len(), 3);
        assert_eq!(names_in(out.path()), vec!["b.zip", "restored"], "no staging folder left behind");
    }

    #[test]
    fn manifest_hash_describes_the_bytes_in_the_zip_even_if_the_listing_is_stale() {
        let src = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        write(&src.path().join("a.sav"), b"short");
        write(&src.path().join("gone.sav"), b"x");
        let entries = collect_files(&[(0, src.path().to_path_buf())]).unwrap();
        let stale = hash_entries(&entries).unwrap();
        // The game writes again after the files were listed and hashed.
        write(&src.path().join("a.sav"), b"a much longer save than before");
        fs::remove_file(src.path().join("gone.sav")).unwrap();

        let zip_path = out.path().join("b.zip");
        let written = write_backup_zip(&zip_path, &manifest(&entries), &entries).unwrap();
        assert_ne!(written.hash, stale);
        assert_eq!((written.file_count, written.total_bytes), (1, 30));
        let staged = stage_backup(&zip_path, &targets(&out.path().join("d")), &Limits::default()).unwrap();
        assert_eq!(staged.hash, written.hash, "manifest hash matches what is stored");
    }

    #[test]
    fn restore_is_a_rollback_extra_files_and_folders_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("slot1.sav", b"one"), ("profile/settings.ini", b"v=1")]);
        let dest = tmp.path().join("saves");
        write(&dest.join("slot1.sav"), b"newer");
        write(&dest.join("slot2.sav"), b"made after the backup");
        write(&dest.join("profile/extra.ini"), b"x");
        write(&dest.join("screenshots/1.png"), b"png");
        assert_eq!(extract_backup(&zip_path, &targets(&dest)).unwrap(), 2);
        let after: Vec<String> = collect_files(&[(0, dest.clone())]).unwrap().into_iter().map(|e| e.rel).collect();
        assert_eq!(after, vec!["profile/settings.ini", "slot1.sav"]);
        assert_eq!(fs::read(dest.join("slot1.sav")).unwrap(), b"one");
        assert_eq!(names_in(&dest), vec!["profile", "slot1.sav"]);
        assert!(names_in(tmp.path()).iter().all(|n| !n.starts_with(STAGING_PREFIX)));
    }

    #[test]
    fn a_damaged_archive_is_caught_before_any_save_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let payload = vec![0xABu8; 4000];
        let zip_path = tmp.path().join("b.zip");
        let mut zip = ZipWriter::new(File::create(&zip_path).unwrap());
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("saves/0/a.sav", stored).unwrap();
        zip.write_all(b"first file is fine").unwrap();
        zip.start_file("saves/0/b.sav", stored).unwrap();
        zip.write_all(&payload).unwrap();
        zip.finish().unwrap();
        // Flip one byte in the middle of the second file's data.
        let mut bytes = fs::read(&zip_path).unwrap();
        let at = bytes.windows(64).position(|w| w.iter().all(|b| *b == 0xAB)).unwrap() + 2000;
        bytes[at] ^= 0xFF;
        fs::write(&zip_path, bytes).unwrap();

        let dest = tmp.path().join("saves");
        write(&dest.join("a.sav"), b"current a");
        write(&dest.join("keep.sav"), b"current keep");
        let err = extract_backup(&zip_path, &targets(&dest));
        assert!(matches!(&err, Err(Error::Archive(m)) if m.contains("damaged")), "{err:?}");
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"current a", "nothing replaced");
        assert_eq!(names_in(&dest), vec!["a.sav", "keep.sav"]);
        assert_eq!(names_in(tmp.path()), vec!["b.zip", "saves"], "staging cleaned up");
    }

    #[test]
    fn size_and_entry_limits_count_real_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        // Highly compressible: a few KB on disk, 3 MB when read.
        let (zip_path, m) = backup_of(tmp.path(), &[("a.bin", &vec![0u8; 2_000_000]), ("b.bin", &vec![0u8; 1_000_000])]);
        assert!(fs::metadata(&zip_path).unwrap().len() < 100_000);
        let dest = tmp.path().join("saves");
        write(&dest.join("mine.sav"), b"mine");
        let t = targets(&dest);

        let exact = Limits { max_entries: 10, max_total_bytes: m.total_bytes };
        assert_eq!(stage_backup(&zip_path, &t, &exact).unwrap().total_bytes, 3_000_000);

        let small = Limits { max_entries: 10, max_total_bytes: m.total_bytes - 1 };
        assert!(matches!(stage_backup(&zip_path, &t, &small), Err(Error::Archive(_))));
        let few = Limits { max_entries: 2, max_total_bytes: u64::MAX };
        assert!(matches!(stage_backup(&zip_path, &t, &few), Err(Error::Archive(_))));

        // An archive whose headers understate its size: the declared-size check passes,
        // the byte counter still stops it.
        let mut bytes = fs::read(&zip_path).unwrap();
        let declared = 2_000_000u32.to_le_bytes();
        let mut patched = 0;
        let mut i = 0;
        while i + 4 <= bytes.len() {
            if bytes[i..i + 4] == declared {
                bytes[i..i + 4].copy_from_slice(&10u32.to_le_bytes());
                patched += 1;
                i += 4;
            } else {
                i += 1;
            }
        }
        assert!(patched >= 1, "expected to find the declared size in the zip headers");
        let lying = tmp.path().join("lying.zip");
        fs::write(&lying, bytes).unwrap();
        let cap = Limits { max_entries: 10, max_total_bytes: 1_500_000 };
        assert!(validate_backup(&lying, &t, &cap).is_ok(), "the headers claim it is small");
        let err = stage_backup(&lying, &t, &cap).map(|s| s.total_bytes);
        assert!(matches!(err, Err(Error::Archive(_))), "{err:?}");

        assert_eq!(names_in(&dest), vec!["mine.sav"]);
        assert!(names_in(tmp.path()).iter().all(|n| !n.starts_with(STAGING_PREFIX)), "every failed attempt cleaned up");
    }

    #[test]
    fn links_are_reported_by_backup_and_refused_by_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let saves = tmp.path().join("saves");
        write(&saves.join("slot1.sav"), b"one");
        let elsewhere = tmp.path().join("elsewhere");
        write(&elsewhere.join("cloud.sav"), b"lives somewhere else");
        fs::create_dir_all(saves.join("sub")).unwrap();
        make_junction(&saves.join("sub").join("linked"), &elsewhere);

        let collected = collect(&[(0, saves.clone())]).unwrap();
        assert_eq!(collected.entries.iter().map(|e| e.rel.as_str()).collect::<Vec<_>>(), vec!["slot1.sav"]);
        assert_eq!(collected.skipped_links.len(), 1);
        assert_eq!(collected.skipped_links[0].rel, "sub/linked");
        assert_eq!(find_links(&saves).unwrap(), vec![saves.join("sub").join("linked")]);

        // Restoring into a folder that holds a link is refused before anything is written.
        let (zip_path, _) = backup_of(tmp.path(), &[("slot1.sav", b"old")]);
        let before = names_in(tmp.path());
        let err = extract_backup(&zip_path, &targets(&saves));
        assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("link")), "{err:?}");
        assert_eq!(fs::read(saves.join("slot1.sav")).unwrap(), b"one");
        assert_eq!(fs::read(elsewhere.join("cloud.sav")).unwrap(), b"lives somewhere else");
        assert_eq!(names_in(tmp.path()), before, "no staging folder was even created");

        // A save folder that is itself a junction is restored at its real location.
        let real = tmp.path().join("real-saves");
        write(&real.join("stale.sav"), b"stale");
        let via = tmp.path().join("via-link");
        make_junction(&via, &real);
        assert_eq!(extract_backup(&zip_path, &targets(&via)).unwrap(), 1);
        assert_eq!(names_in(&real), vec!["slot1.sav"]);
        assert!(fs::symlink_metadata(&via).unwrap().file_type().is_symlink(), "the junction itself is untouched");
        let _ = fs::remove_dir(&via);
        let _ = fs::remove_dir(saves.join("sub").join("linked"));
    }

    #[test]
    fn a_locked_save_file_fails_the_swap_and_everything_is_put_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a"), ("z.sav", b"backup z")]);
        let dest = tmp.path().join("saves");
        write(&dest.join("a.sav"), b"current a");
        write(&dest.join("m/inner.sav"), b"current inner");
        write(&dest.join("z.sav"), b"current z");
        // Held open with no sharing, as a running game or a sync client might.
        let lock = OpenOptions::new().read(true).share_mode(0).open(dest.join("z.sav")).unwrap();

        let staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        let failure = staged.commit().unwrap_err();
        assert!(failure.rolled_back, "{failure:?}");
        assert!(failure.originals.is_empty());
        drop(lock);
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"current a");
        assert_eq!(fs::read(dest.join("m/inner.sav")).unwrap(), b"current inner");
        assert_eq!(fs::read(dest.join("z.sav")).unwrap(), b"current z");
        assert_eq!(names_in(&dest), vec!["a.sav", "m", "z.sav"]);
        assert!(names_in(tmp.path()).iter().all(|n| !n.starts_with(STAGING_PREFIX)), "staging cleaned up after rollback");
    }

    #[test]
    fn if_putting_files_back_also_fails_the_originals_are_kept_and_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a")]);
        let dest = tmp.path().join("saves");
        write(&dest.join("a.sav"), b"current a");
        write(&dest.join("b.sav"), b"current b");

        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        // The first move works, then the disk "goes away": every later move fails,
        // including the ones that would put things back.
        let moves = Cell::new(0);
        let failure = staged
            .commit_with(&|from, to| {
                moves.set(moves.get() + 1);
                if moves.get() == 1 {
                    fs::rename(from, to)
                } else {
                    Err(io::Error::other("device not ready"))
                }
            })
            .unwrap_err();
        assert!(!failure.rolled_back);
        assert_eq!(failure.originals.len(), 1);
        let kept = failure.originals[0].clone();
        drop(staged);
        assert_eq!(fs::read(kept.join("a.sav")).unwrap(), b"current a", "the stranded original survives the cleanup");
        assert_eq!(fs::read(dest.join("b.sav")).unwrap(), b"current b");
    }

    /// A backup with two sources, staged against two save folders that already hold
    /// other files. Returns the staged restore and both folders.
    fn two_folder_restore(tmp: &Path) -> (Staged, PathBuf, PathBuf) {
        let (src_a, src_b) = (tmp.join("src-a"), tmp.join("src-b"));
        write(&src_a.join("a.sav"), b"backup a");
        write(&src_a.join("dir/b.sav"), b"backup b");
        write(&src_b.join("config.ini"), b"backup config");
        let entries = collect_files(&[(0, src_a), (1, src_b)]).unwrap();
        let zip_path = tmp.join("backup.zip");
        let mut m = manifest(&entries);
        m.sources.push(ManifestSource { index: 1, path: "%APPDATA%\\Other".into(), file_count: 0, total_bytes: 0 });
        write_backup_zip(&zip_path, &m, &entries).unwrap();

        let (first, second) = (tmp.join("one").join("saves"), tmp.join("two").join("config"));
        write(&first.join("a.sav"), b"current a");
        write(&first.join("dir/b.sav"), b"current b");
        write(&first.join("mine.sav"), b"current mine");
        write(&second.join("config.ini"), b"current config");
        write(&second.join("z/deep/q.ini"), b"current q");
        let targets: BTreeMap<u32, PathBuf> = [(0u32, first.clone()), (1u32, second.clone())].into_iter().collect();
        (stage_backup(&zip_path, &targets, &Limits::default()).unwrap(), first, second)
    }

    fn stagings(dir: &Path) -> Vec<String> {
        names_in(dir).into_iter().filter(|n| n.starts_with(STAGING_PREFIX)).collect()
    }

    fn state_of(folders: &[&PathBuf]) -> String {
        let sources: Vec<(u32, PathBuf)> = folders.iter().enumerate().map(|(i, f)| (i as u32, (*f).clone())).collect();
        let entries = collect_files(&sources).unwrap();
        format!("{:?} {}", entries.iter().map(|e| (e.source_index, e.rel.clone())).collect::<Vec<_>>(), hash_entries(&entries).unwrap())
    }

    /// Run the swap and "cut the power" (panic) after `completed` moves: no rollback, no clean-up.
    fn crash_after(staged: &mut Staged, completed: usize) -> bool {
        let moves = Cell::new(0usize);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            staged.commit_with(&|from, to| {
                if moves.get() >= completed {
                    panic!("simulated power cut after {completed} moves");
                }
                moves.set(moves.get() + 1);
                fs::rename(from, to)
            })
        }));
        staged.keep = true;
        outcome.is_ok()
    }

    #[test]
    fn a_restore_interrupted_at_any_point_is_undone_as_a_whole() {
        // Nine moves make up this restore: folder one (3 originals out, 2 staged in),
        // then folder two (2 out, 1 in... plus its own). Cut the power after every
        // possible number of them, including between the two folders and after the
        // last move but before the restore is marked final.
        let total_moves = {
            let tmp = tempfile::tempdir().unwrap();
            let (mut staged, ..) = two_folder_restore(tmp.path());
            let count = Cell::new(0usize);
            staged.commit_with(&|from, to| { count.set(count.get() + 1); fs::rename(from, to) }).unwrap();
            count.get()
        };
        assert_eq!(total_moves, 8);
        for completed in 0..=total_moves {
            let tmp = tempfile::tempdir().unwrap();
            let (mut staged, first, second) = two_folder_restore(tmp.path());
            let before = state_of(&[&first, &second]);
            let finished = crash_after(&mut staged, completed);
            drop(staged);
            assert_eq!(finished, completed == total_moves);
            assert_eq!(restore_unfinished(&first), !finished, "after {completed} moves");

            // While the leftovers are there, a backup of the parent folders ignores them.
            let around = collect_files(&[(0, tmp.path().to_path_buf())]).unwrap();
            assert!(around.iter().all(|e| !e.rel.contains(STAGING_PREFIX)), "after {completed} moves");

            // Recovery may be started from either save folder; it settles the whole restore.
            let from = if completed % 2 == 0 { &first } else { &second };
            let recovered = recover_interrupted(from);
            if finished {
                assert_eq!(recovered, None, "a finished restore is not undone");
                assert_eq!(fs::read(first.join("a.sav")).unwrap(), b"backup a");
                assert_eq!(fs::read(second.join("config.ini")).unwrap(), b"backup config");
                assert!(!first.join("mine.sav").exists() && !second.join("z").exists());
            } else {
                let roots = vec![fs::canonicalize(&first).unwrap(), fs::canonicalize(&second).unwrap()];
                assert_eq!(recovered, Some(Recovery::RolledBack { roots, kept: vec![] }), "after {completed} moves");
                assert_eq!(state_of(&[&first, &second]), before, "after {completed} moves: both folders exactly as before");
            }
            // Nothing is left to find from either folder, and nothing fires a second time.
            assert!(!restore_unfinished(&first) && !restore_unfinished(&second));
            assert_eq!(recover_interrupted(&second), None);
            assert_eq!(recover_interrupted(&first), None);
            assert!(stagings(&tmp.path().join("one")).is_empty() && stagings(&tmp.path().join("two")).is_empty(), "after {completed} moves: leftovers removed");
        }
    }

    #[test]
    fn a_restore_is_final_at_one_instant_for_all_its_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut staged, first, second) = two_folder_restore(tmp.path());
        let before = state_of(&[&first, &second]);
        // Folder one is completely swapped (5 moves), folder two not started.
        assert!(!crash_after(&mut staged, 5));
        drop(staged);
        assert_eq!(fs::read(first.join("a.sav")).unwrap(), b"backup a", "folder one really was swapped");
        assert_eq!(fs::read(second.join("config.ini")).unwrap(), b"current config");
        // Half a restore is not kept: folder one is rolled back with the rest.
        assert!(matches!(recover_interrupted(&second), Some(Recovery::RolledBack { .. })));
        assert_eq!(state_of(&[&first, &second]), before);

        // The single mark: only the first staging folder's journal carries `done`.
        let tmp = tempfile::tempdir().unwrap();
        let (mut staged, first, second) = two_folder_restore(tmp.path());
        assert!(crash_after(&mut staged, usize::MAX));
        let journals: Vec<SwapJournal> = staged.roots.iter().map(|r| SwapJournal::read(&r.stage.join(JOURNAL_NAME)).unwrap()).collect();
        assert_eq!(journals.iter().map(|j| j.done).collect::<Vec<_>>(), vec![true, true], "every copy says so once it is final");
        assert_eq!(journals[0].folders, journals[1].folders, "the same record in every staging folder");
        drop(staged);
        assert!(!restore_unfinished(&second), "found from the second folder too, and recognised as finished");
        assert_eq!(recover_interrupted(&second), None);
        assert_eq!(fs::read(second.join("config.ini")).unwrap(), b"backup config");
        assert!(stagings(&tmp.path().join("one")).is_empty() && stagings(&tmp.path().join("two")).is_empty());
        let _ = first;
    }

    #[test]
    fn clean_up_cut_short_at_any_step_never_undoes_a_finished_restore() {
        let finished = |first: &Path, second: &Path| {
            assert_eq!(fs::read(first.join("a.sav")).unwrap(), b"backup a");
            assert_eq!(fs::read(second.join("config.ini")).unwrap(), b"backup config");
            assert!(!first.join("mine.sav").exists() && !second.join("z").exists());
        };
        // 0, 1 or 2 staging folders deleted before the power went.
        for steps in 0..=2usize {
            let tmp = tempfile::tempdir().unwrap();
            let (mut staged, first, second) = two_folder_restore(tmp.path());
            assert!(crash_after(&mut staged, usize::MAX), "the swap itself completes");
            staged.clean_up(steps);
            let main_stage = staged.roots[0].stage.clone();
            let other_stage = staged.roots[1].stage.clone();
            drop(staged);
            // The first staging folder is the last to go.
            assert_eq!((main_stage.exists(), other_stage.exists()), (steps < 2, steps < 1), "after {steps} steps");
            for from in [&first, &second] {
                assert!(!restore_unfinished(from), "after {steps} steps");
                assert_eq!(recover_interrupted(from), None, "after {steps} steps: a finished restore is never undone");
                finished(&first, &second);
            }
            assert!(stagings(&tmp.path().join("one")).is_empty() && stagings(&tmp.path().join("two")).is_empty(), "after {steps} steps: leftovers cleared");
        }
        // A clean-up that died inside the first staging folder (its journal already
        // gone, files still there), with the other folder's leftovers still around:
        // that folder's own copy vouches for it.
        let tmp = tempfile::tempdir().unwrap();
        let (mut staged, first, second) = two_folder_restore(tmp.path());
        assert!(crash_after(&mut staged, usize::MAX));
        fs::remove_file(staged.roots[0].stage.join(JOURNAL_NAME)).unwrap();
        drop(staged);
        assert!(!restore_unfinished(&second) && recover_interrupted(&second).is_none());
        finished(&first, &second);
        assert!(stagings(&tmp.path().join("two")).is_empty());
    }

    /// A two-folder restore that finished its swap and was cut off right after the
    /// first journal copy was marked done: the second copy still says not-done.
    fn finished_but_only_the_first_copy_says_so(tmp: &Path) -> (Vec<JournalFolder>, PathBuf, PathBuf) {
        let (mut staged, first, second) = two_folder_restore(tmp);
        assert!(crash_after(&mut staged, usize::MAX));
        let copy_file = staged.roots[1].stage.join(JOURNAL_NAME);
        let mut copy = SwapJournal::read(&copy_file).unwrap();
        copy.done = false;
        fs::write(&copy_file, serde_json::to_string(&copy).unwrap()).unwrap();
        let folders = SwapJournal::read(&staged.roots[0].stage.join(JOURNAL_NAME)).unwrap().folders;
        drop(staged);
        (folders, first, second)
    }

    #[test]
    fn recovery_clean_up_cut_short_at_any_step_never_leaves_a_finished_restore_held() {
        let finished = |first: &Path, second: &Path| {
            assert_eq!(fs::read(first.join("a.sav")).unwrap(), b"backup a");
            assert_eq!(fs::read(second.join("config.ini")).unwrap(), b"backup config");
        };
        // Steps of recovery's clean-up here: mark the second copy, delete the second
        // staging folder, delete the first. Lose power after each possible number.
        for steps in 0..=3usize {
            let tmp = tempfile::tempdir().unwrap();
            let (folders, first, second) = finished_but_only_the_first_copy_says_so(tmp.path());
            assert!(!restore_unfinished(&first) && !restore_unfinished(&second), "finished, by the first copy's word");
            finish_clean_up(&folders, steps);
            let (main_stage, other_stage) = (Path::new(&folders[0].stage), Path::new(&folders[1].stage));
            // The first staging folder never goes before the second.
            assert!(main_stage.exists() || !other_stage.exists(), "after {steps} steps");
            if steps >= 1 && other_stage.exists() {
                assert!(SwapJournal::read(&other_stage.join(JOURNAL_NAME)).unwrap().done, "after {steps} steps: marked before anything is deleted");
            }
            // Whatever the cut left behind, the game is not held, from either folder...
            for from in [&first, &second] {
                assert!(!restore_unfinished(from), "after {steps} steps: a finished restore must never hold the game");
            }
            // ...and the next recovery completes the clean-up without undoing anything.
            for from in [&second, &first] {
                assert_eq!(recover_interrupted(from), None, "after {steps} steps");
                assert!(!restore_unfinished(from));
            }
            finished(&first, &second);
            assert!(stagings(&tmp.path().join("one")).is_empty() && stagings(&tmp.path().join("two")).is_empty(), "after {steps} steps: all cleared in the end");
        }

        // The second folder's drive is unplugged while recovery cleans up: it cannot
        // be marked or deleted, so the first staging folder (the proof that the
        // restore finished) is kept for when the drive is back.
        let tmp = tempfile::tempdir().unwrap();
        let (folders, first, second) = finished_but_only_the_first_copy_says_so(tmp.path());
        let parked = tmp.path().join("unplugged");
        fs::rename(tmp.path().join("two"), &parked).unwrap();
        assert_eq!(recover_interrupted(&first), None);
        assert!(Path::new(&folders[0].stage).exists(), "the first staging folder must outlive an unreachable second one");
        fs::rename(&parked, tmp.path().join("two")).unwrap();
        assert!(!restore_unfinished(&second), "the drive is back and the game is not held");
        assert_eq!(recover_interrupted(&second), None);
        assert!(!restore_unfinished(&first) && !restore_unfinished(&second));
        finished(&first, &second);
        assert!(stagings(&tmp.path().join("one")).is_empty() && stagings(&tmp.path().join("two")).is_empty());
    }

    #[test]
    fn a_missing_first_staging_folder_is_never_taken_as_proof_the_restore_finished() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut staged, first, second) = two_folder_restore(tmp.path());
        let before = state_of(&[&first, &second]);
        // Cut off with folder one swapped and folder two half-way: its originals are in `old\`.
        assert!(!crash_after(&mut staged, 7));
        let second_old = staged.roots[1].old_dir();
        drop(staged);
        let displaced = entry_names(&second_old).unwrap();
        assert!(!displaced.is_empty());
        // The drive (here: the parent folder) holding the first save folder goes away.
        let parked = tmp.path().join("unplugged");
        fs::rename(tmp.path().join("one"), &parked).unwrap();

        // Asking is read-only, and the answer is "not settled": nothing is deleted.
        for _ in 0..3 {
            assert!(restore_unfinished(&second));
        }
        assert_eq!(entry_names(&second_old).unwrap(), displaced, "the user's originals are still there");
        // Recovery cannot do half a restore's undo either: it reports, and deletes nothing.
        let recovered = recover_interrupted(&second);
        assert!(matches!(&recovered, Some(Recovery::Failed { reason, .. }) if reason.contains("cannot be reached")), "{recovered:?}");
        assert_eq!(entry_names(&second_old).unwrap(), displaced);
        assert!(restore_unfinished(&second));

        // The drive comes back: now the whole restore is undone, both folders together.
        fs::rename(&parked, tmp.path().join("one")).unwrap();
        assert!(matches!(recover_interrupted(&second), Some(Recovery::RolledBack { kept, .. }) if kept.is_empty()));
        assert_eq!(state_of(&[&first, &second]), before);
    }

    #[test]
    fn a_deleted_save_folder_does_not_stop_its_files_being_put_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a")]);
        let dest = tmp.path().join("game").join("saves");
        write(&dest.join("a.sav"), b"original a");
        write(&dest.join("b.sav"), b"original b");
        let before = state_of(&[&dest]);
        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        // Both originals moved aside, nothing moved in yet.
        assert!(!crash_after(&mut staged, 2));
        drop(staged);
        // Someone deletes the (now empty) save folder.
        fs::remove_dir(&dest).unwrap();
        assert!(restore_unfinished(&dest));
        assert!(matches!(recover_interrupted(&dest), Some(Recovery::RolledBack { .. })));
        assert_eq!(state_of(&[&dest]), before, "the folder is back, with its files");
        assert!(!restore_unfinished(&dest));
    }

    #[test]
    fn a_stale_journal_never_rolls_back_a_folder_that_has_moved_on() {
        // The reviewer's case. A restore's swap fails half-way and cannot be undone on
        // the spot (the drive "went away"), so its journal and staging folder stay.
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a"), ("b.sav", b"backup b")]);
        let dest = tmp.path().join("game").join("saves");
        write(&dest.join("a.sav"), b"original a");
        write(&dest.join("b.sav"), b"original b");
        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        let moves = Cell::new(0);
        let failure = staged
            .commit_with(&|from, to| {
                moves.set(moves.get() + 1);
                if moves.get() <= 3 { fs::rename(from, to) } else { Err(io::Error::other("device not ready")) }
            })
            .unwrap_err();
        assert!(!failure.rolled_back);
        drop(staged);
        assert!(restore_unfinished(&dest), "the game is blocked until this is settled");

        // Somehow the folder moves on regardless: the files are replaced with newer progress.
        std::thread::sleep(Duration::from_millis(20));
        write(&dest.join("a.sav"), b"NEWER progress a");
        write(&dest.join("c.sav"), b"a brand new save");
        let now = state_of(&[&dest]);

        let recovered = recover_interrupted(&dest).unwrap();
        let Recovery::MovedOn { leftovers, .. } = &recovered else { panic!("{recovered:?}") };
        assert_eq!(state_of(&[&dest]), now, "current saves are not moved aside, replaced or deleted");
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"NEWER progress a");
        // The files from before the interrupted restore are kept, where the result says.
        assert_eq!(leftovers.len(), 1);
        assert!(leftovers[0].file_name().unwrap().to_string_lossy().starts_with(LEFTOVERS_PREFIX));
        let kept: Vec<String> = collect_files(&[(0, leftovers[0].clone())]).unwrap().into_iter().map(|e| e.rel).collect();
        assert!(kept.contains(&"old/a.sav".to_string()) || kept.contains(&"old/b.sav".to_string()), "{kept:?}");
        // Exactly once: nothing fires again, and nothing blocks the game any more.
        assert!(!restore_unfinished(&dest));
        assert_eq!(recover_interrupted(&dest), None);
        assert_eq!(state_of(&[&dest]), now);
        // A backup of the folder above does not sweep the set-aside files up as saves...
        // (they sit beside the save folder, not in it)
        assert!(collect_files(&[(0, dest.clone())]).unwrap().iter().all(|e| !e.rel.contains("old/")));
    }

    #[test]
    fn a_rollback_that_could_not_finish_is_completed_later_when_nothing_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a"), ("b.sav", b"backup b")]);
        let dest = tmp.path().join("game").join("saves");
        write(&dest.join("a.sav"), b"original a");
        write(&dest.join("b.sav"), b"original b");
        let before = state_of(&[&dest]);
        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        let moves = Cell::new(0);
        staged
            .commit_with(&|from, to| {
                moves.set(moves.get() + 1);
                if moves.get() <= 3 { fs::rename(from, to) } else { Err(io::Error::other("device not ready")) }
            })
            .unwrap_err();
        drop(staged);

        // Still failing: reported, nothing deleted, still pending.
        let failed = recover_with(&dest, false, &|_, _| Err(io::Error::other("still not ready"))).unwrap();
        assert!(matches!(&failed, Recovery::Failed { originals, .. } if originals.len() == 1), "{failed:?}");
        assert!(restore_unfinished(&dest));
        // The drive is back: the rollback completes, exactly to the state before the restore.
        assert!(matches!(recover_interrupted(&dest), Some(Recovery::RolledBack { kept, .. }) if kept.is_empty()));
        assert_eq!(state_of(&[&dest]), before);
        assert!(!restore_unfinished(&dest) && stagings(dest.parent().unwrap()).is_empty());

        // Giving up instead: the folder stays as it is, the leftovers are set aside, not deleted.
        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        assert!(!crash_after(&mut staged, 3));
        drop(staged);
        let half = state_of(&[&dest]);
        let aside = abandon_interrupted(&dest);
        assert_eq!(aside.len(), 1);
        assert!(aside[0].join("old").is_dir() && !aside[0].join(JOURNAL_NAME).exists());
        assert_eq!(state_of(&[&dest]), half);
        assert!(!restore_unfinished(&dest) && recover_interrupted(&dest).is_none());
        assert!(abandon_interrupted(&dest).is_empty());
    }

    #[test]
    fn recovery_only_deletes_what_it_can_account_for() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("saves");
        write(&dest.join("a.sav"), b"a");
        // A crash while still unpacking: no journal, only unpacked files.
        write(&tmp.path().join(format!("{STAGING_PREFIX}aaaaaa")).join("new").join("x.sav"), b"x");
        // Things with our prefix that we cannot account for: left alone.
        write(&tmp.path().join(format!("{STAGING_PREFIX}bbbbbb")).join("old").join("precious.sav"), b"p");
        write(&tmp.path().join(format!("{STAGING_PREFIX}cccccc")).join("notes.txt"), b"n");
        // A journal for some other folder, and one in a format this version does not know.
        let other = tmp.path().join(format!("{STAGING_PREFIX}dddddd"));
        let foreign = SwapJournal {
            version: 2,
            done: false,
            folders: vec![JournalFolder { root: "C:\\Somewhere\\Else".into(), stage: path_string(&other), originals: vec![], incoming: vec![] }],
        };
        write(&other.join(JOURNAL_NAME), serde_json::to_string(&foreign).unwrap().as_bytes());
        write(&other.join("old").join("a.sav"), b"someone else's");
        let unknown = tmp.path().join(format!("{STAGING_PREFIX}eeeeee"));
        write(&unknown.join(JOURNAL_NAME), br#"{"version":1,"root":"x","originals":["a.sav"],"incoming":["a.sav"]}"#);
        write(&unknown.join("old").join("a.sav"), b"from an older version");

        // While the app runs, a journal-less staging folder may be a restore that is
        // unpacking this very moment: it is not touched.
        assert_eq!(recover_interrupted(&dest), None);
        assert!(!restore_unfinished(&dest));
        assert!(names_in(tmp.path()).contains(&format!("{STAGING_PREFIX}aaaaaa")));
        // At startup nothing can be in progress, so it is cleared away.
        assert_eq!(recover_at_startup(&dest), None);
        let left = names_in(tmp.path());
        assert!(!left.contains(&format!("{STAGING_PREFIX}aaaaaa")), "the harmless leftover is removed");
        for kept in ["bbbbbb", "cccccc", "dddddd", "eeeeee"] {
            assert!(left.contains(&format!("{STAGING_PREFIX}{kept}")), "{kept} must be left alone");
        }
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"a");
        assert_eq!(recover_interrupted(&tmp.path().join("no-such-folder").join("saves")), None);

        // After an undo, a staging folder holding something extra is set aside, not deleted.
        let tmp = tempfile::tempdir().unwrap();
        let (zip_path, _) = backup_of(tmp.path(), &[("a.sav", b"backup a")]);
        let dest = tmp.path().join("game").join("saves");
        write(&dest.join("a.sav"), b"original a");
        let mut staged = stage_backup(&zip_path, &targets(&dest), &Limits::default()).unwrap();
        assert!(!crash_after(&mut staged, 1));
        let stage = staged.roots[0].stage.clone();
        drop(staged);
        write(&stage.join("something-else.txt"), b"not ours to delete");
        let Some(Recovery::RolledBack { kept, .. }) = recover_interrupted(&dest) else { panic!() };
        assert_eq!(kept.len(), 1);
        assert_eq!(fs::read(kept[0].join("something-else.txt")).unwrap(), b"not ours to delete");
        assert_eq!(fs::read(dest.join("a.sav")).unwrap(), b"original a");
        assert!(!restore_unfinished(&dest));
    }

    #[test]
    fn sources_without_a_target_are_skipped() {
        let out = tempfile::tempdir().unwrap();
        let zip_path = out.path().join("b.zip");
        raw_zip(&zip_path, &["manifest.json", "saves/0/a.sav", "saves/1/b.sav", "saves/1/sub/"]);
        let dest = out.path().join("d");
        assert_eq!(extract_backup(&zip_path, &targets(&dest)).unwrap(), 1);
        assert!(dest.join("a.sav").exists());
    }

    #[test]
    fn traversal_and_odd_names_are_rejected_before_anything_is_written() {
        let out = tempfile::tempdir().unwrap();
        for bad in [
            "saves/0/../escape.txt",
            "saves/0/a/../../escape.txt",
            "saves/0/C:/Windows/evil.dll",
            "saves/0/sub\\..\\..\\evil",
            "/abs/evil",
            "../evil",
            "saves/0//double",
            "saves/0/nul",
            "saves/0/COM1.txt",
            "saves/0/file:stream",
            "saves/x/a",
            "saves/0/trailingdot.",
            "other/thing.txt",
            // The same file twice (names differ only in case on Windows).
            "saves/0/GOOD.sav",
        ] {
            let zip_path = out.path().join("bad.zip");
            raw_zip(&zip_path, &["saves/0/good.sav", bad]);
            let dest = out.path().join("dest");
            let err = extract_backup(&zip_path, &targets(&dest));
            assert!(matches!(err, Err(Error::Archive(_))), "{bad}: {err:?}");
            assert!(!dest.exists(), "{bad}: nothing may be written when the archive is rejected");
            assert_eq!(names_in(out.path()), vec!["bad.zip"], "{bad}: no staging left behind");
        }
        assert!(!out.path().join("escape.txt").exists());
    }

    #[test]
    fn resolve_only_maps_inside_the_target() {
        let t = targets(Path::new("C:\\Saves\\Game"));
        let (root, target) = resolve_entry_target("saves/0/slot/a.sav", &t).unwrap().unwrap();
        assert_eq!(root, PathBuf::from("C:\\Saves\\Game"));
        assert_eq!(target, PathBuf::from("C:\\Saves\\Game\\slot\\a.sav"));
        assert_eq!(resolve_entry_target("manifest.json", &t).unwrap(), None);
        assert_eq!(resolve_entry_target("saves/7/a.sav", &t).unwrap(), None);
        assert!(resolve_entry_target("saves/0/..", &t).is_err());
    }

    #[test]
    fn foreign_zip_is_not_a_backup() {
        let out = tempfile::tempdir().unwrap();
        let zip_path = out.path().join("x.zip");
        raw_zip(&zip_path, &["hello.txt"]);
        assert!(matches!(read_manifest(&zip_path), Err(Error::Archive(_))));
        assert!(parse_manifest(r#"{"formatVersion":1,"app":"other","createdAt":"2026-01-01T00:00:00Z","kind":"manual","sources":[],"hash":"x"}"#).is_err());
        assert!(parse_manifest(r#"{"formatVersion":1,"app":"fireplace","createdAt":"nope","kind":"manual","sources":[],"hash":"x"}"#).is_err());
        fs::write(&zip_path, b"not a zip at all").unwrap();
        assert!(read_manifest(&zip_path).is_err());
    }
}
