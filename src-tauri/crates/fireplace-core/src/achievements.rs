//! Achievements: what a game has unlocked, read from the local files that Steam
//! emulators write, joined with the names and descriptions from Steam's public list.
//!
//! Everything here is read-only towards those files, and treats both them and Steam's
//! answer as untrusted: sizes are capped, parsing never fails (a file that makes no
//! sense simply contributes nothing), numbers are bounded, and links are not followed.
//! The only thing sent to Steam is the app id.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::artwork::{is_allowed_url, SteamClient, MAX_JSON_BYTES};
use crate::error::{Error, Result};
use crate::library::iso;
use crate::model::{Achievement, AchievementProgress};
use crate::paths::KnownDirs;

pub const LIST_URL: &str = "https://api.steampowered.com/IPlayerService/GetGameAchievements/v1/";
/// Achievement icons: `<base><app id>/<file name from the list>`.
pub const ICON_BASE: &str = "https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/";
pub const MAX_ICON_BYTES: u64 = 1024 * 1024;
/// No unlock file is anywhere near this large; anything bigger is not read.
pub const MAX_LOCAL_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ACHIEVEMENTS: usize = 5000;
const MAX_ID_CHARS: usize = 128;
/// Unlock times outside 2000-01-01 .. 2100-01-01 are treated as "time not known".
const MIN_TIME: i64 = 946_684_800;
const MAX_TIME: i64 = 4_102_444_800;

/// One achievement as Steam describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamAchievement {
    pub id: String,
    pub name: String,
    pub description: String,
    pub hidden: bool,
    pub percent: Option<f64>,
    /// File names of the colour and grey icons (validated; never a path).
    pub icon: Option<String>,
    pub icon_gray: Option<String>,
}

/// What one local file says about one achievement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUnlock {
    pub id: String,
    pub unlocked: bool,
    /// Seconds since 1970, when sensible.
    pub unlocked_at: Option<i64>,
    pub progress: Option<(u64, u64)>,
}

fn clean_id(raw: &str) -> Option<String> {
    let id = raw.trim();
    (!id.is_empty() && id.chars().count() <= MAX_ID_CHARS && !id.chars().any(char::is_control)).then(|| id.to_string())
}

fn sensible_time(seconds: i64) -> Option<i64> {
    (MIN_TIME..=MAX_TIME).contains(&seconds).then_some(seconds)
}

fn truthy(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
}

fn progress_of(current: Option<u64>, max: Option<u64>) -> Option<(u64, u64)> {
    match (current, max) {
        (Some(current), Some(max)) if max > 0 && max <= 1_000_000_000_000 => Some((current.min(max), max)),
        _ => None,
    }
}

/// Text from bytes that may be UTF-8 (with or without BOM) or UTF-16 with a BOM.
/// Bytes that are not valid text become replacement characters rather than an error.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |units: Vec<u16>| String::from_utf16_lossy(&units);
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect()),
        [0xFE, 0xFF, rest @ ..] => utf16(rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect()),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The Goldberg / GSE format: a JSON object keyed by achievement name,
/// `{ "CH1": { "earned": true, "earned_time": 1782649458 }, … }`, optionally with
/// `progress` / `max_progress`. Anything else in the file is ignored.
pub fn parse_json_unlocks(bytes: &[u8]) -> Vec<LocalUnlock> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&decode_text(bytes)) else { return Vec::new() };
    let number = |v: &Value| v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0 && f.is_finite()).map(|f| f as u64));
    map.iter()
        .take(MAX_ACHIEVEMENTS)
        .filter_map(|(key, value)| {
            let entry = value.as_object()?;
            let unlocked = match entry.get("earned") {
                Some(Value::Bool(b)) => *b,
                Some(Value::Number(n)) => n.as_i64() == Some(1),
                Some(Value::String(s)) => truthy(s),
                _ => false,
            };
            let time = entry.get("earned_time").and_then(|t| t.as_i64().or_else(|| t.as_f64().map(|f| f as i64))).and_then(sensible_time);
            Some(LocalUnlock {
                id: clean_id(key)?,
                unlocked,
                unlocked_at: time.filter(|_| unlocked),
                progress: progress_of(entry.get("progress").and_then(number), entry.get("max_progress").and_then(number)),
            })
        })
        .collect()
}

/// The INI formats. One section per achievement, named after it:
///
/// - CODEX / RUNE: `Achieved=1`, `CurProgress=0`, `MaxProgress=0`, `UnlockTime=1782649458`,
///   plus an index section `[SteamAchievements]` (`Count=…`, `00000=NAME`) that is skipped;
/// - OnlineFix: `achieved=true`, `timestamp=1783549233` (only unlocked ones are listed).
///
/// Keys are matched without regard to case, so one parser reads them all. Lines that
/// are not `[section]` or `key=value` are ignored.
pub fn parse_ini_unlocks(bytes: &[u8]) -> Vec<LocalUnlock> {
    #[derive(Default)]
    struct Section {
        achieved: Option<bool>,
        time: Option<i64>,
        current: Option<u64>,
        max: Option<u64>,
    }
    let mut out: Vec<LocalUnlock> = Vec::new();
    let flush = |id: Option<String>, s: Section, out: &mut Vec<LocalUnlock>| {
        // A section with no "achieved" key is not an achievement (it is an index, or junk).
        if let (Some(id), Some(unlocked)) = (id, s.achieved) {
            if out.len() < MAX_ACHIEVEMENTS && !out.iter().any(|u| u.id == id) {
                out.push(LocalUnlock { id, unlocked, unlocked_at: s.time.filter(|_| unlocked), progress: progress_of(s.current, s.max) });
            }
        }
    };
    let (mut current, mut section) = (None::<String>, Section::default());
    for line in decode_text(bytes).lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            flush(current.take(), std::mem::take(&mut section), &mut out);
            current = clean_id(name).filter(|n| !n.eq_ignore_ascii_case("SteamAchievements"));
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "achieved" => section.achieved = Some(truthy(value)),
            "unlocktime" | "timestamp" => section.time = value.parse::<i64>().ok().and_then(sensible_time),
            "curprogress" => section.current = value.parse().ok(),
            "maxprogress" => section.max = value.parse().ok(),
            _ => {}
        }
    }
    flush(current, section, &mut out);
    out
}

/// One of the places unlock files are written, per Steam app id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockLocation {
    /// Shown to the user as where the unlocks came from.
    pub label: &'static str,
    /// The folder holding one sub-folder per app id.
    pub root: PathBuf,
    /// The file inside `<root>\<app id>\`.
    pub file: &'static str,
    pub json: bool,
}

impl UnlockLocation {
    pub fn path(&self, app_id: u32) -> PathBuf {
        self.root.join(app_id.to_string()).join(self.file)
    }
}

/// The five known locations, for the folders this user has.
/// The list of emulator roots is shared with the save-folder suggestions
/// ([`crate::emulators::emulator_roots`]); only the roots with an unlock file are read here.
pub fn unlock_locations(known: &KnownDirs) -> Vec<UnlockLocation> {
    crate::emulators::emulator_roots(known)
        .into_iter()
        .filter_map(|r| r.unlocks.map(|(file, json)| UnlockLocation { label: r.label, root: r.root, file, json }))
        .collect()
}

/// A plain file reached without passing through any link, or nothing.
fn plain_file(location: &UnlockLocation, app_id: u32) -> Option<(PathBuf, fs::Metadata)> {
    // Every step from the location's root down to the file is checked: a junction or
    // symlink anywhere on the way could lead the read somewhere else entirely.
    let mut path = location.root.join(app_id.to_string());
    let mut steps: Vec<&str> = location.file.split('\\').collect();
    let file_name = steps.pop()?;
    let is_real_dir = |p: &Path| fs::symlink_metadata(p).map(|m| m.is_dir() && !m.file_type().is_symlink()).unwrap_or(false);
    if !is_real_dir(&path) {
        return None;
    }
    for step in steps {
        path.push(step);
        if !is_real_dir(&path) {
            return None;
        }
    }
    path.push(file_name);
    let meta = fs::symlink_metadata(&path).ok()?;
    (meta.is_file() && !meta.file_type().is_symlink()).then_some((path, meta))
}

/// What the files said the last time they were looked at: enough to tell cheaply
/// (one `stat` per location) whether any of them has changed since.
pub type Stamp = Vec<Option<(SystemTime, u64)>>;

pub fn stamp(locations: &[UnlockLocation], app_id: u32) -> Stamp {
    locations.iter().map(|l| plain_file(l, app_id).map(|(_, m)| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))).collect()
}

/// Everything the local files say about one app, merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalData {
    /// Labels of the locations that had a readable file, in a fixed order.
    pub sources: Vec<&'static str>,
    /// By lower-cased achievement id.
    pub unlocks: BTreeMap<String, LocalUnlock>,
}

impl LocalData {
    pub fn source_label(&self) -> Option<String> {
        (!self.sources.is_empty()).then(|| self.sources.join(", "))
    }

    /// Lower-cased ids of everything unlocked.
    pub fn earned(&self) -> BTreeSet<String> {
        self.unlocks.iter().filter(|(_, u)| u.unlocked).map(|(id, _)| id.clone()).collect()
    }
}

/// Fold one file's entries into the merged view: an achievement is unlocked if any
/// file says so, its time is the earliest sensible one, its progress the furthest.
fn merge_into(data: &mut LocalData, entries: Vec<LocalUnlock>) {
    for entry in entries {
        match data.unlocks.get_mut(&entry.id.to_lowercase()) {
            None => {
                data.unlocks.insert(entry.id.to_lowercase(), entry);
            }
            Some(existing) => {
                existing.unlocked |= entry.unlocked;
                existing.unlocked_at = match (existing.unlocked_at, entry.unlocked_at) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                existing.progress = match (existing.progress, entry.progress) {
                    (Some(a), Some(b)) => Some(if b.0 > a.0 { b } else { a }),
                    (a, b) => a.or(b),
                };
            }
        }
    }
}

/// Read every location's file for this app id. Never fails: a file that is missing,
/// too large, behind a link or unparseable contributes nothing.
pub fn read_local(locations: &[UnlockLocation], app_id: u32) -> LocalData {
    let mut data = LocalData::default();
    for location in locations {
        let Some((path, meta)) = plain_file(location, app_id) else { continue };
        if meta.len() > MAX_LOCAL_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        if bytes.len() as u64 > MAX_LOCAL_FILE_BYTES {
            continue;
        }
        let entries = if location.json { parse_json_unlocks(&bytes) } else { parse_ini_unlocks(&bytes) };
        // A file that is there counts as a source even with nothing unlocked in it.
        data.sources.push(location.label);
        merge_into(&mut data, entries);
    }
    data
}

fn icon_file_name(value: &Value) -> Option<String> {
    let name = value.as_str()?.trim();
    let ok = !name.is_empty()
        && name.len() <= 100
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && [".jpg", ".jpeg", ".png"].iter().any(|ext| name.to_ascii_lowercase().ends_with(ext));
    ok.then(|| name.to_string())
}

fn clean_text(value: &Value, max: usize) -> String {
    value.as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// Steam's public list of a game's achievements. Only the app id is sent (with a fixed
/// language). A game without achievements, or an unknown app id, is an empty list.
pub fn fetch_list(steam: &SteamClient, app_id: u32) -> Result<Vec<SteamAchievement>> {
    let url = format!("{LIST_URL}?appid={app_id}&language=english");
    let bytes = steam.get(&url, MAX_JSON_BYTES)?;
    let json: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Remote { status: 200, message: "Steam sent a response that could not be read.".into() })?;
    let items = json["response"]["achievements"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut seen = BTreeSet::new();
    Ok(items
        .iter()
        .take(MAX_ACHIEVEMENTS)
        .filter_map(|item| {
            let id = clean_id(item["internal_name"].as_str()?)?;
            if !seen.insert(id.to_lowercase()) {
                return None;
            }
            let name = clean_text(&item["localized_name"], 200);
            // Steam sends the percentage as text ("88.9").
            let percent = item["player_percent_unlocked"]
                .as_str()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .or_else(|| item["player_percent_unlocked"].as_f64())
                .filter(|p| p.is_finite() && (0.0..=100.0).contains(p));
            Some(SteamAchievement {
                name: if name.is_empty() { id.clone() } else { name },
                description: clean_text(&item["localized_desc"], 1000),
                hidden: item["hidden"].as_bool().unwrap_or(false),
                percent,
                icon: icon_file_name(&item["icon"]),
                icon_gray: icon_file_name(&item["icon_gray"]),
                id,
            })
        })
        .collect())
}

/// Where an icon is, or `None` if the name does not make an allowed address.
pub fn icon_url(app_id: u32, file: &str) -> Option<String> {
    let url = format!("{ICON_BASE}{app_id}/{file}");
    (icon_file_name(&Value::String(file.to_string())).is_some() && is_allowed_url(&url)).then_some(url)
}

fn when(seconds: Option<i64>) -> Option<String> {
    seconds.and_then(|s| Utc.timestamp_opt(s, 0).single()).map(iso)
}

fn unlocked_view(local: Option<&LocalUnlock>) -> (bool, Option<String>, Option<AchievementProgress>) {
    match local {
        Some(l) => (l.unlocked, when(l.unlocked_at), l.progress.map(|(current, max)| AchievementProgress { current, max })),
        None => (false, None, None),
    }
}

/// Join Steam's list with what the local files say.
///
/// With a Steam list, that list decides what exists and in which order; local entries
/// it does not know are left out. Without one (Steam unreachable), the local entries
/// are shown under their ids, so that unlocks are still visible.
pub fn combine(steam: Option<&[SteamAchievement]>, local: &LocalData) -> Vec<Achievement> {
    match steam {
        Some(list) => list
            .iter()
            .map(|a| {
                let (unlocked, unlocked_at, progress) = unlocked_view(local.unlocks.get(&a.id.to_lowercase()));
                Achievement {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    description: a.description.clone(),
                    hidden: a.hidden,
                    unlocked,
                    unlocked_at,
                    global_percent: a.percent,
                    progress,
                }
            })
            .collect(),
        None => local
            .unlocks
            .values()
            .map(|l| {
                let (unlocked, unlocked_at, progress) = unlocked_view(Some(l));
                Achievement { id: l.id.clone(), name: l.id.clone(), description: String::new(), hidden: false, unlocked, unlocked_at, global_percent: None, progress }
            })
            .collect(),
    }
}

/// More unlocks than this appearing at once, the first time any file is seen for a
/// game, is not the player earning them just now: it is an existing file being found.
const FIRST_SIGHT_BURST: usize = 3;

/// Follows one game's unlock files while it runs and reports what is newly earned.
pub struct UnlockWatcher {
    app_id: u32,
    locations: Vec<UnlockLocation>,
    stamp: Stamp,
    earned: BTreeSet<String>,
    /// Whether any file has been seen yet.
    seen_any: bool,
    /// The furthest progress seen per lower-cased id, for achievements still locked.
    progress: BTreeMap<String, (u64, u64)>,
    /// Ids whose progress passed a milestone at the last look (see [`progress_step`]).
    progressed: Vec<String>,
}

/// How far along a counting achievement is, in the steps worth announcing: every one
/// when there are only a few (5 or fewer), otherwise each quarter of the way.
/// Finishing is not a step: the unlock itself is announced.
pub fn progress_step(current: u64, max: u64) -> u64 {
    if max == 0 || current >= max {
        return 0;
    }
    if max <= 5 {
        current
    } else {
        current.saturating_mul(4) / max
    }
}

fn progress_of_locked(local: &LocalData) -> BTreeMap<String, (u64, u64)> {
    local.unlocks.iter().filter(|(_, u)| !u.unlocked).filter_map(|(id, u)| u.progress.map(|p| (id.clone(), p))).collect()
}

impl UnlockWatcher {
    /// Start watching. Whatever is already unlocked now is the baseline: it is never reported.
    pub fn start(locations: Vec<UnlockLocation>, app_id: u32) -> Self {
        let stamp = stamp(&locations, app_id);
        let local = read_local(&locations, app_id);
        UnlockWatcher { app_id, earned: local.earned(), seen_any: !local.sources.is_empty(), progress: progress_of_locked(&local), progressed: Vec::new(), locations, stamp }
    }

    /// Look again. Costs one `stat` per location unless a file changed. Returns the
    /// merged data when something changed, with the lower-cased ids newly unlocked
    /// since the last look (each is reported exactly once).
    pub fn poll(&mut self) -> Option<(LocalData, Vec<String>)> {
        let now = stamp(&self.locations, self.app_id);
        if now == self.stamp {
            return None;
        }
        self.stamp = now;
        let local = read_local(&self.locations, self.app_id);
        let earned = local.earned();
        let mut new: Vec<String> = earned.difference(&self.earned).cloned().collect();
        let first_sight = !self.seen_any && !local.sources.is_empty();
        self.seen_any |= !local.sources.is_empty();
        // Unlocks are never taken back: a file that briefly reads as empty mid-write
        // must not make everything "new" again on the next look.
        self.earned.extend(earned);
        if first_sight && new.len() > FIRST_SIGHT_BURST {
            new.clear();
        }
        // Counting achievements that got a step further. The first file seen is a
        // baseline, like the unlocks in it; so is a game's first value for an id.
        let now_progress = progress_of_locked(&local);
        self.progressed = now_progress
            .iter()
            .filter(|(id, (current, max))| {
                !first_sight
                    && !self.earned.contains(*id)
                    && self.progress.get(*id).is_some_and(|(was, was_max)| *current > *was && progress_step(*current, *max) > progress_step((*was).min(*max), *max) && was_max == max)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for (id, value) in now_progress {
            let entry = self.progress.entry(id).or_insert(value);
            // Progress only goes forward (a half-written file must not reset it).
            if value.0 > entry.0 || value.1 != entry.1 {
                *entry = value;
            }
        }
        Some((local, new))
    }

    /// Lower-cased ids of counting achievements that passed a milestone at the last
    /// look that found a change. Each is handed out once.
    pub fn take_progressed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.progressed)
    }
}

/// How long a stored Steam list is used before it is fetched again.
pub fn list_is_fresh(fetched_at: &str, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(fetched_at).map(|t| (now - t.with_timezone(&Utc)).num_days() < 7 && now >= t.with_timezone(&Utc)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artwork::testing::MockSteam;
    use std::sync::Arc;

    fn find<'a>(list: &'a [LocalUnlock], id: &str) -> &'a LocalUnlock {
        list.iter().find(|u| u.id == id).unwrap_or_else(|| panic!("{id} missing"))
    }

    #[test]
    fn goldberg_and_gse_json_is_read() {
        // The shape found on disk (CRLF line ends in one of the files, LF in the others).
        let text = "{\r\n  \"BSIDE1\": {\r\n    \"earned\": true,\r\n    \"earned_time\": 1782649458\r\n  },\r\n  \"BSIDE2\": {\r\n    \"earned\": false,\r\n    \"earned_time\": 0\r\n  },\r\n  \"KILLS\": { \"earned\": false, \"earned_time\": 0, \"progress\": 12, \"max_progress\": 50 }\r\n}";
        let list = parse_json_unlocks(text.as_bytes());
        assert_eq!(list.len(), 3);
        assert_eq!(find(&list, "BSIDE1"), &LocalUnlock { id: "BSIDE1".into(), unlocked: true, unlocked_at: Some(1782649458), progress: None });
        assert_eq!(find(&list, "BSIDE2"), &LocalUnlock { id: "BSIDE2".into(), unlocked: false, unlocked_at: None, progress: None });
        assert_eq!(find(&list, "KILLS").progress, Some((12, 50)));
        // With a BOM, and as UTF-16.
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(text.as_bytes());
        assert_eq!(parse_json_unlocks(&bom).len(), 3);
        let mut wide = vec![0xFF, 0xFE];
        wide.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse_json_unlocks(&wide).len(), 3);
    }

    #[test]
    fn odd_json_degrades_to_nothing_or_to_what_makes_sense() {
        for junk in ["", "not json", "[1,2,3]", "\"text\"", "{", "null", "{\"a\": 5, \"b\": \"x\", \"c\": [true]}"] {
            assert!(parse_json_unlocks(junk.as_bytes()).is_empty(), "{junk}");
        }
        assert!(parse_json_unlocks(&[0xFF, 0x00, 0xC3, 0x28, 0x80]).is_empty());
        let odd = r#"{
            "NUM": { "earned": 1, "earned_time": 1782649458.0 },
            "STR": { "earned": "true" },
            "FUTURE": { "earned": true, "earned_time": 99999999999999 },
            "NEGATIVE": { "earned": true, "earned_time": -5 },
            "ZERO": { "earned": true, "earned_time": 0 },
            "LOCKED_WITH_TIME": { "earned": false, "earned_time": 1782649458 },
            "NO_FIELDS": {},
            "": { "earned": true },
            "PROGRESS_JUNK": { "earned": false, "progress": -3, "max_progress": "many" },
            "PROGRESS_OVER": { "earned": false, "progress": 80, "max_progress": 50 }
        }"#;
        let list = parse_json_unlocks(odd.as_bytes());
        assert!(find(&list, "NUM").unlocked && find(&list, "NUM").unlocked_at == Some(1782649458));
        assert!(find(&list, "STR").unlocked);
        for id in ["FUTURE", "NEGATIVE", "ZERO"] {
            assert_eq!((find(&list, id).unlocked, find(&list, id).unlocked_at), (true, None), "{id}: unlocked, time not believable");
        }
        assert_eq!(find(&list, "LOCKED_WITH_TIME"), &LocalUnlock { id: "LOCKED_WITH_TIME".into(), unlocked: false, unlocked_at: None, progress: None });
        assert!(!find(&list, "NO_FIELDS").unlocked);
        assert!(list.iter().all(|u| !u.id.is_empty()));
        assert_eq!(find(&list, "PROGRESS_JUNK").progress, None);
        assert_eq!(find(&list, "PROGRESS_OVER").progress, Some((50, 50)));
        let long_key = format!("{{\"{}\": {{\"earned\": true}}}}", "x".repeat(500));
        assert!(parse_json_unlocks(long_key.as_bytes()).is_empty());
    }

    #[test]
    fn codex_and_rune_ini_is_read() {
        // As on disk: CRLF, one section per achievement, and an index section at the end.
        let text = "[1]\r\nAchieved=1\r\nCurProgress=0\r\nMaxProgress=0\r\nUnlockTime=1782649458\r\n\r\n[10]\r\nAchieved=1\r\nCurProgress=0\r\nMaxProgress=0\r\nUnlockTime=1782750706\r\n\r\n[BG3_Quest03]\r\nAchieved=0\r\nCurProgress=3\r\nMaxProgress=10\r\nUnlockTime=0\r\n\r\n[SteamAchievements]\r\n00000=1\r\n00001=10\r\n00002=BG3_Quest03\r\nCount=3\r\n";
        let list = parse_ini_unlocks(text.as_bytes());
        assert_eq!(list.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), vec!["1", "10", "BG3_Quest03"], "the index section is not an achievement");
        assert_eq!(find(&list, "1"), &LocalUnlock { id: "1".into(), unlocked: true, unlocked_at: Some(1782649458), progress: None });
        assert_eq!(find(&list, "BG3_Quest03"), &LocalUnlock { id: "BG3_Quest03".into(), unlocked: false, unlocked_at: None, progress: Some((3, 10)) });
        // The file an emulator writes before anything is earned.
        assert!(parse_ini_unlocks(b"[SteamAchievements]\r\nCount=0\r\n").is_empty());
    }

    #[test]
    fn onlinefix_ini_is_read() {
        // As on disk: lower-case keys, true/false, "timestamp", blank lines between sections.
        let text = "[ACH_FIRST_ARREST]\r\nachieved=true\r\ntimestamp=1783549233\r\n\r\n\r\n[ACHIEVEMENT_A12]\r\nachieved=true\r\ntimestamp=1783556486\r\n";
        let list = parse_ini_unlocks(text.as_bytes());
        assert_eq!(list.len(), 2);
        assert_eq!(find(&list, "ACH_FIRST_ARREST"), &LocalUnlock { id: "ACH_FIRST_ARREST".into(), unlocked: true, unlocked_at: Some(1783549233), progress: None });
        assert_eq!(find(&list, "ACHIEVEMENT_A12").unlocked_at, Some(1783556486));
        assert!(!parse_ini_unlocks(b"[X]\nachieved=false\ntimestamp=1783556486\n")[0].unlocked);
    }

    #[test]
    fn odd_ini_degrades_gracefully() {
        for junk in ["", "\r\n\r\n", "no sections here", "=", "[", "]", "[]\nachieved=1", "[Unclosed\nachieved=1", "{\"json\": true}"] {
            assert!(parse_ini_unlocks(junk.as_bytes()).is_empty(), "{junk:?}");
        }
        assert!(parse_ini_unlocks(&[0x00, 0xFF, 0xFE, 0x5B, 0xC3, 0x28]).is_empty());
        let odd = "\u{feff}; a comment\n  [ Spaced Name ]  \n  ACHIEVED = TRUE \n UnlockTime = soon \n\n[NoAchievedKey]\nUnlockTime=1782649458\n[Dup]\nAchieved=1\n[Dup]\nAchieved=0\n[Later]\nachieved=yes\ntimestamp=-1\nMaxProgress=abc\nrandom line without equals\n[Progress]\nachieved=0\nCurProgress=7\nMaxProgress=9";
        let list = parse_ini_unlocks(odd.as_bytes());
        assert_eq!(list.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), vec!["Spaced Name", "Dup", "Later", "Progress"]);
        assert_eq!(find(&list, "Spaced Name"), &LocalUnlock { id: "Spaced Name".into(), unlocked: true, unlocked_at: None, progress: None });
        assert!(find(&list, "Dup").unlocked, "the first of two sections with one name counts");
        assert_eq!((find(&list, "Later").unlocked, find(&list, "Later").unlocked_at), (true, None));
        assert_eq!(find(&list, "Progress").progress, Some((7, 9)));
        // UTF-16 with a BOM, as some tools save INI files.
        let mut wide = vec![0xFF, 0xFE];
        wide.extend("[A]\r\nachieved=true\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse_ini_unlocks(&wide).len(), 1);
    }

    fn dirs(tmp: &Path) -> KnownDirs {
        KnownDirs {
            app_data: Some(tmp.join("Roaming").to_string_lossy().into_owned()),
            public: Some(tmp.join("Public").to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_five_locations_are_where_the_emulators_write() {
        let known = KnownDirs { app_data: Some("C:\\Users\\Ann\\AppData\\Roaming".into()), public: Some("C:\\Users\\Public".into()), ..Default::default() };
        let paths: Vec<String> = unlock_locations(&known).iter().map(|l| l.path(1086940).to_string_lossy().into_owned()).collect();
        assert_eq!(
            paths,
            vec![
                "C:\\Users\\Ann\\AppData\\Roaming\\Goldberg SteamEmu Saves\\1086940\\achievements.json",
                "C:\\Users\\Ann\\AppData\\Roaming\\GSE Saves\\1086940\\achievements.json",
                "C:\\Users\\Public\\Documents\\Steam\\CODEX\\1086940\\achievements.ini",
                "C:\\Users\\Public\\Documents\\Steam\\RUNE\\1086940\\achievements.ini",
                "C:\\Users\\Public\\Documents\\OnlineFix\\1086940\\Stats\\Achievements.ini",
            ]
        );
        assert!(unlock_locations(&KnownDirs::default()).is_empty());
    }

    #[test]
    fn several_files_for_one_game_are_merged() {
        let tmp = tempfile::tempdir().unwrap();
        let locations = unlock_locations(&dirs(tmp.path()));
        assert_eq!(read_local(&locations, 42), LocalData::default());
        put(&locations[1].path(42), r#"{"A": {"earned": true, "earned_time": 1782650000}, "B": {"earned": false, "earned_time": 0}, "C": {"earned": true, "earned_time": 0}}"#);
        put(&locations[3].path(42), "[a]\nAchieved=1\nUnlockTime=1782640000\n[B]\nAchieved=1\nUnlockTime=1782660000\nCurProgress=2\nMaxProgress=4\n[D]\nAchieved=0\n");
        put(&locations[4].path(42), "[C]\nachieved=true\ntimestamp=1782670000\n");
        // Another app's files are not this app's.
        put(&locations[0].path(43), r#"{"Z": {"earned": true}}"#);

        let data = read_local(&locations, 42);
        assert_eq!(data.sources, vec!["GSE Saves", "RUNE", "OnlineFix"]);
        assert_eq!(data.source_label().as_deref(), Some("GSE Saves, RUNE, OnlineFix"));
        let get = |id: &str| data.unlocks.get(id).unwrap();
        assert_eq!((get("a").unlocked, get("a").unlocked_at), (true, Some(1782640000)), "ids match whatever their case; the earliest time wins");
        assert_eq!((get("b").unlocked, get("b").unlocked_at, get("b").progress), (true, Some(1782660000), Some((2, 4))), "unlocked if any file says so");
        assert_eq!(get("c").unlocked_at, Some(1782670000), "a missing time is filled from the file that has one");
        assert!(!get("d").unlocked);
        assert_eq!(data.earned().into_iter().collect::<Vec<_>>(), vec!["a", "b", "c"]);
        assert!(!data.unlocks.contains_key("z"));
    }

    #[test]
    fn files_that_are_too_large_or_behind_links_are_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let locations = unlock_locations(&dirs(tmp.path()));
        // Too large.
        let big = format!("{{\"A\": {{\"earned\": true}}, \"pad\": \"{}\"}}", "x".repeat(MAX_LOCAL_FILE_BYTES as usize));
        put(&locations[0].path(7), &big);
        assert_eq!(read_local(&locations, 7), LocalData::default());
        // A folder where the file should be.
        fs::create_dir_all(locations[2].path(7)).unwrap();
        assert_eq!(read_local(&locations, 7), LocalData::default());
        // The app's folder is a junction to somewhere else entirely.
        let elsewhere = tmp.path().join("elsewhere");
        put(&elsewhere.join("achievements.ini"), "[SECRET]\nAchieved=1\n");
        let link = locations[3].root.join("8");
        fs::create_dir_all(&locations[3].root).unwrap();
        let made = std::process::Command::new(std::env::var("ComSpec").unwrap())
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&elsewhere)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success());
        assert!(link.join("achievements.ini").is_file(), "the link does lead to a file");
        assert_eq!(read_local(&locations, 8), LocalData::default(), "but it is not followed");
        assert_eq!(stamp(&locations, 8), vec![None; 5]);
        // The same for the "Stats" folder inside OnlineFix's app folder.
        let stats = locations[4].root.join("9").join("Stats");
        fs::create_dir_all(stats.parent().unwrap()).unwrap();
        let other_place = tmp.path().join("other-place");
        put(&other_place.join("Achievements.ini"), "[SECRET]\nachieved=true\n");
        let made = std::process::Command::new(std::env::var("ComSpec").unwrap())
            .args(["/c", "mklink", "/J"])
            .arg(&stats)
            .arg(&other_place)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(read_local(&locations, 9), LocalData::default());
        fs::remove_dir(&link).unwrap();
        fs::remove_dir(&stats).unwrap();
        // Reading never wrote anything.
        assert_eq!(fs::read_to_string(elsewhere.join("achievements.ini")).unwrap(), "[SECRET]\nAchieved=1\n");
    }

    fn steam_answer() -> String {
        serde_json::json!({ "response": { "achievements": [
            { "internal_name": "CH1", "localized_name": "Chapter One", "localized_desc": "Finish the first chapter.", "icon": "0cb31fd9ec036550a374aa702a37464a98da3bfa.jpg",
              "icon_gray": "0950821dd57b97eb5ce309530dd61f0e3f2e3a6d.jpg", "hidden": false, "player_percent_unlocked": "88.9", "internal_key": 256 },
            { "internal_name": "48", "localized_name": "The Secret", "localized_desc": "Shh.", "icon": "aa.jpg", "icon_gray": "bb.jpg", "hidden": true, "player_percent_unlocked": "3.1" },
            { "internal_name": "ODD", "localized_name": "", "localized_desc": 5, "icon": "../../evil.jpg", "icon_gray": "https://evil.example/x.jpg", "player_percent_unlocked": "lots" },
            { "internal_name": "ch1", "localized_name": "A duplicate id" },
            { "localized_name": "No id at all" },
            { "internal_name": "PCT", "localized_name": "Number percent", "player_percent_unlocked": 250 }
        ] } })
        .to_string()
    }

    #[test]
    fn steams_list_is_fetched_with_only_the_app_id_and_cleaned() {
        let mock = Arc::new(MockSteam::new());
        let steam = SteamClient::new(mock.clone());
        mock.on("GetGameAchievements", 200, steam_answer());
        let list = fetch_list(&steam, 1086940).unwrap();
        assert_eq!(list.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), vec!["CH1", "48", "ODD", "PCT"]);
        assert_eq!(
            list[0],
            SteamAchievement {
                id: "CH1".into(),
                name: "Chapter One".into(),
                description: "Finish the first chapter.".into(),
                hidden: false,
                percent: Some(88.9),
                icon: Some("0cb31fd9ec036550a374aa702a37464a98da3bfa.jpg".into()),
                icon_gray: Some("0950821dd57b97eb5ce309530dd61f0e3f2e3a6d.jpg".into()),
            }
        );
        assert!(list[1].hidden && list[1].name == "The Secret", "hidden ones keep their real name");
        assert_eq!((list[2].name.as_str(), list[2].description.as_str(), list[2].percent), ("ODD", "", None), "a missing name falls back to the id");
        assert_eq!((list[2].icon.clone(), list[2].icon_gray.clone()), (None, None), "icon names that are paths or addresses are dropped");
        assert_eq!(list[3].percent, None, "a percentage outside 0-100 is not believed");

        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://api.steampowered.com/IPlayerService/GetGameAchievements/v1/?appid=1086940&language=english");
        assert_eq!(requests[0].headers.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["Accept"]);
        assert!(requests[0].body.is_none() && requests[0].max_body == Some(MAX_JSON_BYTES));

        // A game with no achievements, or an unknown app id: Steam answers `{"response":{}}`.
        let mock = Arc::new(MockSteam::new());
        let steam = SteamClient::new(mock.clone());
        mock.on("appid=5&", 200, r#"{"response":{}}"#);
        assert!(fetch_list(&steam, 5).unwrap().is_empty());
        mock.on("appid=6&", 200, "<html>maintenance</html>");
        assert!(matches!(fetch_list(&steam, 6), Err(Error::Remote { .. })));
        mock.on("appid=7&", 429, "");
        assert!(matches!(fetch_list(&steam, 7), Err(Error::Remote { status: 429, .. })));
        mock.redirect("appid=8&", "https://evil.example/list");
        assert!(fetch_list(&steam, 8).is_err());
        assert!(mock.urls().iter().all(|u| !u.contains("evil.example")));
        mock.on("appid=9&", 200, vec![b' '; MAX_JSON_BYTES as usize + 1]);
        assert!(fetch_list(&steam, 9).is_err(), "over the size cap");
        mock.set_offline(true);
        assert!(matches!(fetch_list(&steam, 10), Err(Error::Network(_))));
    }

    #[test]
    fn icon_addresses_are_built_only_from_plain_file_names() {
        assert_eq!(
            icon_url(1086940, "0cb31fd9ec036550a374aa702a37464a98da3bfa.jpg").as_deref(),
            Some("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/1086940/0cb31fd9ec036550a374aa702a37464a98da3bfa.jpg")
        );
        for bad in ["", "../x.jpg", "a/b.jpg", "a\\b.jpg", "x.jpg?y=1", "x.exe", "https://evil.example/x.jpg", "x .jpg"] {
            assert_eq!(icon_url(70, bad), None, "{bad}");
        }
    }

    fn steam_list() -> Vec<SteamAchievement> {
        let item = |id: &str, name: &str, hidden: bool| SteamAchievement {
            id: id.into(),
            name: name.into(),
            description: format!("About {name}."),
            hidden,
            percent: Some(50.0),
            icon: None,
            icon_gray: None,
        };
        vec![item("CH1", "Chapter One", false), item("CH2", "Chapter Two", false), item("SECRET", "The Secret", true)]
    }

    #[test]
    fn steams_list_and_the_local_files_are_joined() {
        let mut local = LocalData { sources: vec!["GSE Saves"], ..Default::default() };
        merge_into(
            &mut local,
            vec![
                LocalUnlock { id: "ch1".into(), unlocked: true, unlocked_at: Some(1782649458), progress: None },
                LocalUnlock { id: "SECRET".into(), unlocked: false, unlocked_at: None, progress: Some((2, 5)) },
                LocalUnlock { id: "NOT_ON_STEAM".into(), unlocked: true, unlocked_at: None, progress: None },
            ],
        );
        let joined = combine(Some(&steam_list()), &local);
        assert_eq!(joined.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), vec!["CH1", "CH2", "SECRET"], "Steam's list, in Steam's order");
        assert_eq!((joined[0].unlocked, joined[0].unlocked_at.as_deref()), (true, Some("2026-06-28T12:24:18Z")));
        assert_eq!((joined[0].name.as_str(), joined[0].global_percent), ("Chapter One", Some(50.0)));
        assert_eq!((joined[1].unlocked, joined[1].unlocked_at.clone(), joined[1].progress.clone()), (false, None, None));
        assert!(joined[2].hidden && joined[2].name == "The Secret" && joined[2].description == "About The Secret.");
        assert_eq!(joined[2].progress, Some(AchievementProgress { current: 2, max: 5 }));

        // A Steam list and no local file at all: everything locked.
        let none = combine(Some(&steam_list()), &LocalData::default());
        assert!(none.len() == 3 && none.iter().all(|a| !a.unlocked && a.unlocked_at.is_none()));
        // Local files but no Steam list: ids stand in for names, unlocks still show.
        let nameless = combine(None, &local);
        assert_eq!(nameless.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.unlocked)).collect::<Vec<_>>(), vec![("ch1", "ch1", true), ("NOT_ON_STEAM", "NOT_ON_STEAM", true), ("SECRET", "SECRET", false)]);
        assert!(nameless.iter().all(|a| a.description.is_empty() && a.global_percent.is_none() && !a.hidden));
        assert!(combine(None, &LocalData::default()).is_empty());
    }

    #[test]
    fn only_achievements_earned_while_watching_are_reported_and_each_once() {
        let tmp = tempfile::tempdir().unwrap();
        let locations = unlock_locations(&dirs(tmp.path()));
        let file = locations[4].path(42);
        // Two were earned before the game was started this time.
        put(&file, "[OLD_1]\nachieved=true\ntimestamp=1783549233\n[OLD_2]\nachieved=true\ntimestamp=1783549300\n");
        let mut watcher = UnlockWatcher::start(locations.clone(), 42);
        assert_eq!(watcher.poll(), None, "nothing changed: one stat per location and no read");

        // One more is earned.
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(&file, "[OLD_1]\nachieved=true\ntimestamp=1783549233\n[OLD_2]\nachieved=true\ntimestamp=1783549300\n[NEW_1]\nachieved=true\ntimestamp=1783550000\n");
        let (local, new) = watcher.poll().expect("the file changed");
        assert_eq!(new, vec!["new_1"], "only the new one; the two from before are never reported");
        assert_eq!(local.earned().len(), 3);
        assert_eq!(watcher.poll(), None, "nothing on a re-read");

        // The file is rewritten with the same unlocks (a different size, so it is read again): no repeat.
        put(&file, "[OLD_1]\nachieved=true\ntimestamp=1783549233\n\n[OLD_2]\nachieved=true\ntimestamp=1783549300\n\n[NEW_1]\nachieved=true\ntimestamp=1783550000\n");
        assert_eq!(watcher.poll().map(|(_, new)| new), Some(vec![]));
        // Caught mid-write as an empty file, then whole again with one more: only that one.
        put(&file, "");
        assert_eq!(watcher.poll().map(|(_, new)| new), Some(vec![]));
        put(&file, "[OLD_1]\nachieved=true\n[OLD_2]\nachieved=true\n[NEW_1]\nachieved=true\n[NEW_2]\nachieved=true\n");
        assert_eq!(watcher.poll().map(|(_, new)| new), Some(vec!["new_2".to_string()]));
        // A second location starts reporting the same game: its unlocks merge in.
        put(&locations[1].path(42), r#"{"NEW_2": {"earned": true}, "NEW_3": {"earned": true, "earned_time": 1783551111}, "LOCKED": {"earned": false}}"#);
        assert_eq!(watcher.poll().map(|(_, new)| new), Some(vec!["new_3".to_string()]));
        assert_eq!(watcher.poll(), None);
    }

    #[test]
    fn progress_is_announced_at_milestones_only() {
        assert_eq!((progress_step(0, 4), progress_step(3, 4), progress_step(4, 4)), (0, 3, 0), "few steps: each one, but not the finish");
        assert_eq!((progress_step(24, 100), progress_step(25, 100), progress_step(99, 100)), (0, 1, 3));
        assert_eq!(progress_step(5, 0), 0);

        let tmp = tempfile::tempdir().unwrap();
        let locations = unlock_locations(&dirs(tmp.path()));
        let file = locations[1].path(42);
        let write = |kills: u64, pages: u64| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            put(&file, &format!(r#"{{"KILLS": {{"earned": false, "progress": {kills}, "max_progress": 100}}, "PAGES": {{"earned": false, "progress": {pages}, "max_progress": 3}}, "DONE": {{"earned": true}}}}"#));
        };
        write(10, 0);
        let mut watcher = UnlockWatcher::start(locations.clone(), 42);
        write(20, 1);
        watcher.poll().unwrap();
        assert_eq!(watcher.take_progressed(), vec!["pages"], "10 -> 20 of 100 passes no quarter; 0 -> 1 of 3 is a step");
        assert!(watcher.take_progressed().is_empty(), "each is handed out once");
        write(26, 1);
        watcher.poll().unwrap();
        assert_eq!(watcher.take_progressed(), vec!["kills"]);
        // A half-written file reads lower, then the real value comes back: not a new step.
        write(0, 0);
        watcher.poll().unwrap();
        write(27, 1);
        watcher.poll().unwrap();
        assert!(watcher.take_progressed().is_empty());
        // Earned: announced as an unlock, not as progress.
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(&file, r#"{"KILLS": {"earned": false, "progress": 30, "max_progress": 100}, "PAGES": {"earned": true, "progress": 3, "max_progress": 3}, "DONE": {"earned": true}}"#);
        let (_, new) = watcher.poll().unwrap();
        assert_eq!(new, vec!["pages"]);
        assert!(watcher.take_progressed().is_empty());
    }

    #[test]
    fn a_file_found_for_the_first_time_is_not_a_burst_of_unlocks() {
        let tmp = tempfile::tempdir().unwrap();
        let locations = unlock_locations(&dirs(tmp.path()));
        // No file yet when the game starts.
        let mut watcher = UnlockWatcher::start(locations.clone(), 42);
        assert_eq!(watcher.poll(), None);
        // The emulator writes its file for the first time, carrying a whole history.
        let many: String = (0..12).map(|i| format!("[ACH_{i}]\nachieved=true\ntimestamp=17835492{i:02}\n")).collect();
        put(&locations[4].path(42), &many);
        let (local, new) = watcher.poll().unwrap();
        assert_eq!(local.earned().len(), 12);
        assert!(new.is_empty(), "twelve at once on first sight is an existing file, not twelve unlocks: {new:?}");
        // From then on, real unlocks are reported.
        put(&locations[4].path(42), &format!("{many}[ACH_NEW]\nachieved=true\ntimestamp=1783550000\n"));
        assert_eq!(watcher.poll().map(|(_, new)| new), Some(vec!["ach_new".to_string()]));

        // The usual first sight, though, is the file being created by the first unlock.
        let mut fresh = UnlockWatcher::start(locations.clone(), 77);
        put(&locations[4].path(77), "[FIRST_EVER]\nachieved=true\ntimestamp=1783550000\n");
        assert_eq!(fresh.poll().map(|(_, new)| new), Some(vec!["first_ever".to_string()]));
    }

    #[test]
    fn a_stored_list_is_used_for_a_week() {
        let now = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();
        assert!(list_is_fresh("2026-12-04T11:00:00Z", now));
        assert!(list_is_fresh("2026-11-28T13:00:00Z", now));
        assert!(!list_is_fresh("2026-11-27T11:00:00Z", now));
        assert!(!list_is_fresh("2027-01-01T00:00:00Z", now), "a time in the future is not trusted");
        assert!(!list_is_fresh("yesterday", now));
    }

    /// Steam's real servers. Needs internet: `cargo test -p fireplace-core -- --ignored`.
    #[test]
    #[ignore = "needs internet"]
    fn live_steam_achievement_list_and_icons() {
        let steam = SteamClient::new(Arc::new(crate::http::UreqClient::new()));
        let list = fetch_list(&steam, 1086940).unwrap();
        assert!(list.len() >= 50, "Baldur's Gate 3 has dozens of achievements: {}", list.len());
        let first = list.iter().find(|a| a.id == "BG3_Quest01").expect("the id the local files use");
        assert!(!first.name.is_empty() && first.name != first.id && !first.description.is_empty());
        assert!(first.percent.is_some());
        assert!(list.iter().any(|a| a.hidden));
        for file in [first.icon.as_deref().unwrap(), first.icon_gray.as_deref().unwrap()] {
            let bytes = steam.get(&icon_url(1086940, file).unwrap(), MAX_ICON_BYTES).unwrap();
            assert!(bytes.starts_with(&[0xFF, 0xD8]), "a JPEG");
        }
        // Unknown app id, and a game without achievements: an empty list, not an error.
        assert!(fetch_list(&steam, 999_999_999).unwrap().is_empty());
        assert!(fetch_list(&steam, 70).unwrap().is_empty());
    }

    /// Reads the unlock files really present on this PC (read only) and asks Steam for
    /// each app's list, then prints counts only. Needs internet; run on request:
    /// `cargo test -p fireplace-core real_files -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this PC's files and needs internet"]
    fn real_files_on_this_machine_counts_only() {
        let steam = SteamClient::new(Arc::new(crate::http::UreqClient::new()));
        let locations = unlock_locations(&KnownDirs::from_env());
        let mut apps = BTreeSet::new();
        for location in &locations {
            for entry in fs::read_dir(&location.root).into_iter().flatten().flatten() {
                if let Ok(id) = entry.file_name().to_string_lossy().parse::<u32>() {
                    apps.insert(id);
                }
            }
        }
        println!("app id | sources | local entries | locally unlocked | Steam lists | unlocked ids Steam knows");
        for app in apps {
            let local = read_local(&locations, app);
            let list = fetch_list(&steam, app);
            let known = list.as_ref().map(|l| combine(Some(l), &local).iter().filter(|a| a.unlocked).count().to_string()).unwrap_or_else(|_| "-".into());
            let listed = list.as_ref().map(|l| l.len().to_string()).unwrap_or_else(|e| format!("error: {e}"));
            println!("{app} | {} | {} | {} | {listed} | {known}", local.source_label().unwrap_or_else(|| "no file".into()), local.unlocks.len(), local.earned().len());
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
}
