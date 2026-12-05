//! `fireplace.log`: a small, rotating record of what went wrong, kept in the data folder so a
//! user can send it along with a bug report ("Copy diagnostics" in Settings → About).
//!
//! What is written: start-up, every command that failed (with the message the user saw), panics,
//! and errors the interface reports. Everything passes through [`redact`] first, so OAuth tokens,
//! the client secret, sign-in codes, email addresses and the Windows user name never reach the file.
//! The log is capped at [`MAX_BYTES`]; the previous [`KEEP`] files are kept beside it.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Serialize;

use crate::app::AppCtx;

/// Size at which the log is rotated.
pub const MAX_BYTES: u64 = 1024 * 1024;
/// Rotated files kept: `fireplace.1.log` (newest) … `fireplace.<KEEP>.log`.
pub const KEEP: usize = 2;
/// One entry is cut to this length (a message never needs more; a runaway one cannot fill the file).
const MAX_ENTRY: usize = 8 * 1024;

struct Log {
    dir: PathBuf,
    file: Option<File>,
    size: u64,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

fn current(dir: &Path) -> PathBuf {
    dir.join("fireplace.log")
}

fn rotated(dir: &Path, n: usize) -> PathBuf {
    dir.join(format!("fireplace.{n}.log"))
}

/// Opens (or creates) `<data_dir>/logs/fireplace.log` and installs the panic hook. Safe to call
/// more than once; only the first call takes effect. Logging never fails the app: if the folder
/// cannot be written, entries are dropped.
pub fn init(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    let file = OpenOptions::new().create(true).append(true).open(current(&dir)).ok();
    let size = file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len()).unwrap_or(0);
    if LOG.set(Mutex::new(Log { dir, file, size })).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".into());
        error(format!("panic{place}: {what}"));
        previous(info);
    }));
}

/// Where the log is, once [`init`] has run.
pub fn log_path() -> Option<PathBuf> {
    LOG.get().map(|l| current(&l.lock().unwrap_or_else(|e| e.into_inner()).dir))
}

pub fn info(message: impl AsRef<str>) {
    write("INFO", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write("WARN", message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write("ERROR", message.as_ref());
}

fn write(level: &str, message: &str) {
    let Some(log) = LOG.get() else { return };
    // A panic while the lock was held must not stop later entries (the panic hook itself logs).
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    let mut text = redact(message).replace(['\r', '\n'], " ⏎ ");
    if text.len() > MAX_ENTRY {
        let mut cut = MAX_ENTRY;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str(" …");
    }
    let line = format!("{} {level:<5} {text}\n", chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    if log.size + line.len() as u64 > MAX_BYTES {
        rotate(&mut log);
    }
    if let Some(file) = log.file.as_mut() {
        if file.write_all(line.as_bytes()).is_ok() {
            log.size += line.len() as u64;
        }
    }
}

fn rotate(log: &mut Log) {
    log.file = None;
    let _ = fs::remove_file(rotated(&log.dir, KEEP));
    for n in (1..KEEP).rev() {
        let _ = fs::rename(rotated(&log.dir, n), rotated(&log.dir, n + 1));
    }
    let _ = fs::rename(current(&log.dir), rotated(&log.dir, 1));
    log.file = OpenOptions::new().create(true).append(true).open(current(&log.dir)).ok();
    log.size = 0;
}

/// The last `max_bytes` of the log (reaching into the previous file when the current one is short),
/// starting at a whole line.
pub fn tail(max_bytes: u64) -> String {
    let Some(log) = LOG.get() else { return String::new() };
    let dir = log.lock().unwrap_or_else(|e| e.into_inner()).dir.clone();
    tail_of(&dir, max_bytes)
}

fn tail_of(dir: &Path, max_bytes: u64) -> String {
    let read_end = |path: &Path, want: u64| -> String {
        let Ok(mut file) = File::open(path) else { return String::new() };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let start = len.saturating_sub(want);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return String::new();
        }
        let mut bytes = Vec::new();
        let _ = file.read_to_end(&mut bytes);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // Started mid-file: drop the partial first line.
        if start > 0 {
            text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default()
        } else {
            text
        }
    };
    let now = read_end(&current(dir), max_bytes);
    let room = max_bytes.saturating_sub(now.len() as u64);
    if room > 256 {
        let before = read_end(&rotated(dir, 1), room);
        if !before.is_empty() {
            return format!("{before}{now}");
        }
    }
    now
}

// ---- redaction ------------------------------------------------------------------------------

const TOKEN_CHARS: &str = "-._~+/=";

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || TOKEN_CHARS.contains(c)
}

/// Removes what must never be written down or copied into a bug report: Google access and refresh
/// tokens, client secrets, OAuth codes, `Bearer` credentials, `key=value` / `"key": "value"`
/// secrets, email addresses, and the Windows user's profile folder (shown as `%USERPROFILE%`).
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(profile) = std::env::var_os("USERPROFILE").map(|p| p.to_string_lossy().into_owned()) {
        out = replace_ignore_case(&out, &profile, "%USERPROFILE%");
        out = replace_ignore_case(&out, &profile.replace('\\', "/"), "%USERPROFILE%");
        out = replace_ignore_case(&out, &profile.replace('\\', "\\\\"), "%USERPROFILE%");
    }
    // Token shapes Google uses, wherever they appear.
    for (prefix, min) in [("ya29.", 8), ("1//", 16), ("GOCSPX-", 8), ("4/0", 16)] {
        out = redact_after(&out, prefix, min, |_| true);
    }
    for word in ["Bearer ", "bearer "] {
        out = redact_after(&out, word, 8, |_| true);
    }
    for key in ["access_token", "refresh_token", "id_token", "client_secret", "password", "authorization", "code", "token", "secret"] {
        out = redact_key(&out, key);
    }
    redact_emails(&out)
}

fn replace_ignore_case(text: &str, needle: &str, with: &str) -> String {
    if needle.len() < 4 {
        return text.to_string();
    }
    let lower = text.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find(&n) {
        out.push_str(&text[at..at + found]);
        out.push_str(with);
        at += found + n.len();
    }
    out.push_str(&text[at..]);
    out
}

/// Replaces the run of token characters following each `prefix` (if at least `min` long).
fn redact_after(text: &str, prefix: &str, min: usize, ok: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find(prefix) {
        let (head, tail) = rest.split_at(found);
        let body = &tail[prefix.len()..];
        let run = body.find(|c: char| !is_token_char(c)).unwrap_or(body.len());
        // A prefix glued to a longer word ("xya29.") is not a token start.
        let glued = head.chars().last().is_some_and(|c| c.is_ascii_alphanumeric()) && prefix.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
        out.push_str(head);
        if run >= min && !glued && ok(&body[..run]) {
            out.push_str(prefix);
            out.push_str("[redacted]");
        } else {
            out.push_str(&tail[..prefix.len() + run]);
        }
        rest = &body[run..];
    }
    out.push_str(rest);
    out
}

/// `key=value`, `key: value`, `"key":"value"` (any case): the value is replaced.
fn redact_key(text: &str, key: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find(key) {
        let start = search + found;
        let after_key = start + key.len();
        search = after_key;
        // Whole word only: "client_secret" must not match inside "client_secrets_file".
        let before_ok = lower[..start].chars().last().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'));
        let next = lower[after_key..].chars().next();
        if !before_ok || next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        // Optional closing quote of a JSON key, spaces, then `=` or `:`.
        let bytes = text.as_bytes();
        let mut i = after_key;
        if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        if i >= bytes.len() || !(bytes[i] == b'=' || bytes[i] == b':') {
            continue;
        }
        // "code" is too common a word ("exit code: 3"): only the URL form `code=` is a secret.
        if key == "code" && bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            i += 1;
        }
        let value_end = text[i..].find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ',' | '}' | ')' | ';')).map(|e| i + e).unwrap_or(text.len());
        if value_end > i {
            out.push_str(&text[at..i]);
            out.push_str("[redacted]");
            at = value_end;
            search = value_end;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// `someone@example.com` becomes `***@example.com`.
fn redact_emails(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find('@') {
        let (head, tail) = rest.split_at(found);
        let start = head.rfind(|c: char| !local(c)).map(|i| i + head[i..].chars().next().map_or(1, |c| c.len_utf8())).unwrap_or(0);
        let domain = &tail[1..];
        let end = domain.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')).unwrap_or(domain.len());
        let is_email = start < head.len() && domain[..end].contains('.');
        if is_email {
            out.push_str(&head[..start]);
            out.push_str("***@");
        } else {
            out.push_str(head);
            out.push('@');
        }
        out.push_str(&domain[..end]);
        rest = &domain[end..];
    }
    out.push_str(rest);
    out
}

// ---- diagnostics ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    pub version: String,
    /// The data folder, with the user's profile folder shortened to `%USERPROFILE%`.
    pub data_dir: String,
    pub log_path: String,
    /// Plain text to paste into a bug report: versions, a summary of the setup, the recent log.
    /// Already redacted.
    pub report: String,
}

/// What "Copy diagnostics" copies. Counts and switches only: no game names, no paths inside the
/// library, no account details.
pub fn diagnostics(ctx: &AppCtx, version: &str) -> Diagnostics {
    let state = ctx.snapshot();
    let s = &state.settings;
    let destination = match s.destination {
        fireplace_core::model::Destination::Gdrive => "Google Drive",
        fireplace_core::model::Destination::Local => "local folder",
    };
    let drive = &state.drive;
    let webview = tauri::webview_version().unwrap_or_else(|_| "unknown".into());
    let data_dir = redact(&ctx.data_dir().to_string_lossy());
    let log_path = log_path().map(|p| redact(&p.to_string_lossy())).unwrap_or_default();
    let mut report = String::new();
    let mut line = |k: &str, v: String| report.push_str(&format!("{k}: {v}\n"));
    line("Fireplace", version.to_string());
    line("OS", format!("{} {}", std::env::consts::OS, std::env::consts::ARCH));
    line("WebView2", webview);
    line("Data folder", data_dir.clone());
    line("Games", format!("{} ({} with save folders, {} with artwork)", state.games.len(), state.games.iter().filter(|g| !g.save_folders.is_empty()).count(), state.games.iter().filter(|g| g.artwork.is_some()).count()));
    line("Running / busy / uploading", format!("{} / {} / {}", state.running.len(), state.busy.len(), state.uploading.len()));
    line("Destination", format!("{destination} (ready: {})", state.destination_ready));
    line("Drive", format!("client id set: {}, secret saved: {}, signed in: {}, needs reconnect: {}", drive.has_client_id, drive.has_client_secret, drive.connected, drive.needs_reconnect));
    if let Some(problem) = &drive.problem {
        line("Drive problem", redact(problem));
    }
    line("Waiting to upload", format!("{} backups, {} bytes", state.pending_uploads, state.queue_bytes));
    line("Settings", format!("keep {}, back up on exit: {}, artwork: {}, achievements: {}, update check: {}", s.retention, s.auto_backup_on_exit, s.auto_artwork, s.achievements, s.auto_update_check));
    report.push_str("\n--- recent log ---\n");
    let log = tail(48 * 1024);
    report.push_str(if log.trim().is_empty() { "(empty)\n" } else { &log });
    Diagnostics { version: version.to_string(), data_dir, log_path, report }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_secrets_codes_and_emails() {
        let text = "POST token: access_token=ya29.a0AfB_byC1234567890abcdef&refresh_token=1//0gAbCdEfGhIjKlMnOpQrStUv \
                    {\"client_secret\": \"GOCSPX-abcdefgh12345678\", \"id_token\":\"eyJhbGciOi.x.y\"} \
                    Authorization: Bearer ya29.zzzzzzzzzzzzzzzz callback?code=4/0AY0e-g7abcdefghijklmnop&scope=drive.file \
                    signed in as Someone.Name+tag@gmail.com";
        let out = redact(text);
        for secret in ["a0AfB_byC1234567890abcdef", "0gAbCdEfGhIjKlMnOpQrStUv", "abcdefgh12345678", "eyJhbGciOi", "zzzzzzzzzzzzzzzz", "AY0e-g7abcdefghijklmnop", "Someone.Name+tag"] {
            assert!(!out.contains(secret), "{secret} survived in {out}");
        }
        assert!(out.contains("***@gmail.com"), "{out}");
        assert!(out.contains("scope=drive.file"), "{out}");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let text = "The game exited with code: 3. Backed up 25 files (10.2 MB) to Drive folder GameSaves/hades-1 at 12:30.";
        assert_eq!(redact(text), text);
        assert_eq!(redact("client_secrets_file=keep"), "client_secrets_file=keep");
        assert_eq!(redact("an @ sign alone, and user@localhost"), "an @ sign alone, and user@localhost");
    }

    #[test]
    fn rotates_and_tails_across_files() {
        let dir = std::env::temp_dir().join(format!("fireplace-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut log = Log { dir: dir.clone(), file: OpenOptions::new().create(true).append(true).open(current(&dir)).ok(), size: 0 };
        log.file.as_mut().unwrap().write_all(b"old line one\nold line two\n").unwrap();
        for _ in 0..KEEP + 1 {
            rotate(&mut log);
        }
        assert!(current(&dir).exists());
        assert!(rotated(&dir, KEEP).exists());
        assert!(!rotated(&dir, KEEP + 1).exists());
        fs::write(rotated(&dir, 1), "a previous line\n").unwrap();
        fs::write(current(&dir), "first\nsecond\nthird\n").unwrap();
        assert_eq!(tail_of(&dir, 1024), "a previous line\nfirst\nsecond\nthird\n");
        // A short tail starts at a whole line.
        assert_eq!(tail_of(&dir, 12), "third\n");
        fs::remove_dir_all(&dir).unwrap();
    }
}
