//! Google Drive as a backup destination, using the Drive v3 REST API with the
//! `drive.file` scope. Backups live in `<root folder>/<game>/` in the user's My Drive;
//! the facts needed for listing are stored in each file's `appProperties`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use url::form_urlencoded;

use crate::error::{Error, Result};
use crate::http::{HttpClient, HttpRequest, HttpResponse};
use crate::model::BackupKind;
use crate::oauth::DriveAuth;
use crate::provider::{check_backup_file_name, check_game_key, is_backup_file_name, BackupMeta, BackupProvider, StoredBackup};

pub const API_BASE: &str = "https://www.googleapis.com/drive/v3";
pub const UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
/// Drive requires resumable chunks to be multiples of 256 KiB (except the last).
pub const CHUNK_UNIT: usize = 256 * 1024;
pub const DEFAULT_CHUNK_SIZE: usize = 8 * 1024 * 1024;
const MAX_CHUNK_RETRIES: u32 = 4;
/// How often a request that hit a temporary error (5xx, rate limit) is sent again.
const MAX_RETRIES: u32 = 4;
const MAX_BACKOFF: Duration = Duration::from_secs(32);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

type Sleeper = Box<dyn Fn(Duration) + Send + Sync>;

pub struct DriveProvider {
    http: Arc<dyn HttpClient>,
    auth: Arc<DriveAuth>,
    root_folder: String,
    /// Folder ids found so far: "" is the root folder, anything else a game key.
    folders: Mutex<HashMap<String, String>>,
    /// Held while a folder is looked up or created, so two uploads starting together
    /// cannot both decide the folder is missing and create it twice.
    resolving: Mutex<()>,
    chunk_size: usize,
    retry_delay: Duration,
    sleep: Sleeper,
}

/// Whether a request may simply be sent again after a temporary failure.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Retry {
    /// Repeating it is harmless: reads, and writes that end in the same state.
    Transient,
    /// The caller has its own recovery (upload chunks), or a repeat could duplicate something.
    Never,
}

fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    // Plain https to the host itself: no embedded credentials, no unusual port.
    if parsed.scheme() != "https" || parsed.port().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.host_str().map(str::to_ascii_lowercase)
}

/// Google's API hosts: the only places the sign-in token is ever sent.
pub fn is_google_api_url(url: &str) -> bool {
    host_of(url).is_some_and(|h| h == "googleapis.com" || h.ends_with(".googleapis.com"))
}

/// Google's file-content hosts. A redirect there carries its own signed URL.
pub fn is_google_content_url(url: &str) -> bool {
    host_of(url).is_some_and(|h| h.ends_with(".googleusercontent.com"))
}

fn error_reason(response: &HttpResponse) -> String {
    response.json().ok().and_then(|j| j["error"]["errors"][0]["reason"].as_str().map(str::to_string)).unwrap_or_default()
}

/// 5xx, 429, and the 403s Drive uses for rate limiting. Worth another try shortly.
fn is_transient(response: &HttpResponse) -> bool {
    match response.status {
        429 => true,
        s if s >= 500 => true,
        403 => matches!(error_reason(response).as_str(), "userRateLimitExceeded" | "rateLimitExceeded"),
        _ => false,
    }
}

/// `Retry-After` in whole seconds (the form Google sends).
fn retry_after(response: &HttpResponse) -> Option<Duration> {
    response.header("Retry-After").and_then(|v| v.trim().parse::<u64>().ok()).map(Duration::from_secs)
}

fn jitter(max: Duration) -> Duration {
    let max_ms = max.as_millis() as u64;
    if max_ms == 0 {
        return Duration::ZERO;
    }
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    Duration::from_millis(u64::from_le_bytes(bytes) % (max_ms + 1))
}

/// Escape a value for use inside single quotes in a Drive `q` expression.
pub fn escape_query_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

fn query(pairs: &[(&str, &str)]) -> String {
    let mut s = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

fn is_drive_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The message of the error Drive gives when the account has no room left.
pub const STORAGE_FULL: &str = "Your Google Drive storage is full. Free up space in Google Drive (or buy more) and the backup will upload.";

/// What an upload session said when asked how far it has got.
enum UploadState {
    /// This many bytes are stored.
    Stored(u64),
    /// The upload is complete; this is the final response.
    Done(HttpResponse),
    /// A temporary failure; ask again after a wait.
    Busy(Error, Option<Duration>),
}

/// The Cloud project number Google names in an "API disabled" message, if any.
fn project_number(raw: &str) -> Option<&str> {
    let rest = &raw[raw.find("project ")? + "project ".len()..];
    let digits = rest.find(|c: char| !c.is_ascii_digit()).map_or(rest, |end| &rest[..end]);
    (!digits.is_empty()).then_some(digits)
}

/// Say which project needs the Drive API, because people often enable it in another one.
fn api_disabled_message(raw: &str) -> String {
    match project_number(raw) {
        Some(n) => format!(
            "The Google Drive API is not enabled in Google Cloud project {n} (the project your Client ID belongs to). \
             Enable it at https://console.cloud.google.com/apis/api/drive.googleapis.com/overview?project={n}, \
             wait a few minutes, and try again."
        ),
        None if raw.is_empty() => "The Google Drive API is not enabled for your Google Cloud project. Enable it in the Cloud console and try again.".to_string(),
        None => format!("The Google Drive API is not enabled for your Google Cloud project. Enable it in the Cloud console and try again. Google said: {raw}"),
    }
}

/// Turn a non-2xx Drive response into a message a person can act on.
fn api_error(response: &HttpResponse) -> Error {
    let json = response.json().unwrap_or(Value::Null);
    let raw = json["error"]["message"].as_str().unwrap_or("").trim().to_string();
    let reason = json["error"]["errors"][0]["reason"].as_str().unwrap_or("");
    let status = response.status;
    let message = match (status, reason) {
        (_, "storageQuotaExceeded") => STORAGE_FULL.to_string(),
        (403, "accessNotConfigured" | "SERVICE_DISABLED") => api_disabled_message(&raw),
        (403, _) if raw.contains("has not been used in project") || raw.contains("is disabled") => api_disabled_message(&raw),
        (403, "userRateLimitExceeded" | "rateLimitExceeded") | (429, _) => {
            "Google Drive is rate-limiting requests. Try again in a moment.".to_string()
        }
        (404, _) => "Google Drive could not find that file or folder. It may have been deleted.".to_string(),
        (s, _) if s >= 500 => format!("Google Drive is temporarily unavailable (HTTP {s})."),
        _ if raw.is_empty() => format!("Google Drive returned an error (HTTP {status})."),
        _ => format!("Google Drive error (HTTP {status}): {raw}"),
    };
    Error::Remote { status, message }
}

fn parse_meta(file: &Value) -> BackupMeta {
    let props = &file["appProperties"];
    let text = |k: &str| props[k].as_str().unwrap_or("");
    let number = |k: &str| text(k).parse::<u64>().unwrap_or(0);
    BackupMeta {
        // Files that lost their properties still list, dated by Drive's own clock.
        created_at: if text("createdAt").is_empty() { file["createdTime"].as_str().unwrap_or("").to_string() } else { text("createdAt").to_string() },
        kind: BackupKind::parse(text("kind")).unwrap_or(BackupKind::Manual),
        hash: text("hash").to_string(),
        file_count: number("fileCount"),
        total_bytes: number("totalBytes"),
    }
}

fn stored_from(file: &Value, meta: BackupMeta) -> Option<StoredBackup> {
    let id = file["id"].as_str().filter(|id| is_drive_id(id))?;
    let name = file["name"].as_str().filter(|n| is_backup_file_name(n))?;
    // Drive reports `size` as a decimal string.
    let size = file["size"].as_str().and_then(|s| s.parse().ok()).or_else(|| file["size"].as_u64()).unwrap_or(0);
    Some(StoredBackup { id: id.to_string(), file_name: name.to_string(), size_bytes: size, meta })
}

/// `Range: bytes=0-N` on a 308 means bytes 0..=N are stored; no header means none are.
fn next_offset(response: &HttpResponse) -> u64 {
    response
        .header("Range")
        .and_then(|r| r.rsplit('-').next())
        .and_then(|end| end.trim().parse::<u64>().ok())
        .map_or(0, |end| end + 1)
}

impl DriveProvider {
    pub fn new(http: Arc<dyn HttpClient>, auth: Arc<DriveAuth>, root_folder: impl Into<String>) -> Result<Self> {
        let root_folder = root_folder.into();
        check_game_key(&root_folder).map_err(|_| Error::validation("Invalid Drive folder name."))?;
        Ok(DriveProvider {
            http,
            auth,
            root_folder,
            folders: Mutex::new(HashMap::new()),
            resolving: Mutex::new(()),
            chunk_size: DEFAULT_CHUNK_SIZE,
            retry_delay: Duration::from_secs(1),
            sleep: Box::new(std::thread::sleep),
        })
    }

    /// For tests: small chunks and no waiting between retries. The chunk size is
    /// rounded to the 256 KiB multiple Drive insists on.
    pub fn with_upload_tuning(mut self, chunk_size: usize, retry_delay: Duration) -> Self {
        self.chunk_size = (chunk_size / CHUNK_UNIT).max(1) * CHUNK_UNIT;
        self.retry_delay = retry_delay;
        self
    }

    /// For tests: observe the waits between retries instead of sleeping through them.
    pub fn with_sleeper(mut self, sleep: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.sleep = Box::new(sleep);
        self
    }

    /// How long to wait before retry number `attempt` (1-based): exponential, with
    /// jitter so several clients do not retry in step, and never sooner than the
    /// server's `Retry-After`.
    fn backoff(&self, attempt: u32, server_wait: Option<Duration>) -> Duration {
        let base = self.retry_delay.saturating_mul(1u32 << attempt.saturating_sub(1).min(8)).min(MAX_BACKOFF);
        let wait = base + jitter(base / 2);
        match server_wait {
            Some(asked) => wait.max(asked.min(MAX_RETRY_AFTER)),
            None => wait,
        }
    }

    /// Send an authorised request to a Google API host. A 401 triggers one token
    /// refresh and one retry; with [`Retry::Transient`], temporary failures are retried
    /// a few times with backoff.
    fn send(&self, retry: Retry, build: &dyn Fn() -> HttpRequest) -> Result<HttpResponse> {
        let mut token = self.auth.access_token(false)?;
        let mut refreshed = false;
        let mut attempt = 0u32;
        loop {
            let request = build();
            if !is_google_api_url(&request.url) {
                // The token is a key to the user's backups: it goes to Google's API and nowhere else.
                return Err(Error::Other("Refusing to send the Google sign-in to an unexpected address.".into()));
            }
            let response = self.http.execute(request.header("Authorization", format!("Bearer {token}")))?;
            if response.status == 401 {
                if refreshed {
                    return Err(Error::Auth("Google Drive rejected the sign-in. Reconnect Google Drive in Settings.".into()));
                }
                token = self.auth.access_token_after_rejection(&token)?;
                refreshed = true;
                continue;
            }
            if retry == Retry::Transient && attempt < MAX_RETRIES && is_transient(&response) {
                attempt += 1;
                (self.sleep)(self.backoff(attempt, retry_after(&response)));
                continue;
            }
            return Ok(response);
        }
    }

    fn send_ok(&self, retry: Retry, build: &dyn Fn() -> HttpRequest) -> Result<HttpResponse> {
        let response = self.send(retry, build)?;
        if response.is_success() {
            Ok(response)
        } else {
            if response.status == 404 {
                // A cached folder id may be stale (deleted in Drive's web UI).
                self.folders.lock().unwrap().clear();
            }
            Err(api_error(&response))
        }
    }

    /// The signed-in account's email address, for display.
    pub fn account_email(&self) -> Result<String> {
        let url = format!("{API_BASE}/about?{}", query(&[("fields", "user(displayName,emailAddress)")]));
        let json = self.send_ok(Retry::Transient, &|| HttpRequest::new("GET", url.clone()))?.json()?;
        Ok(json["user"]["emailAddress"].as_str().unwrap_or("").to_string())
    }

    fn find_folder(&self, name: &str, parent: &str) -> Result<Option<String>> {
        let q = format!(
            "name = '{}' and mimeType = '{FOLDER_MIME}' and '{}' in parents and trashed = false",
            escape_query_value(name),
            escape_query_value(parent)
        );
        let url = format!(
            "{API_BASE}/files?{}",
            query(&[("q", &q), ("fields", "files(id,name)"), ("spaces", "drive"), ("pageSize", "10"), ("orderBy", "createdTime")])
        );
        let json = self.send_ok(Retry::Transient, &|| HttpRequest::new("GET", url.clone()))?.json()?;
        Ok(json["files"]
            .as_array()
            .and_then(|files| files.iter().find_map(|f| f["id"].as_str()))
            .filter(|id| is_drive_id(id))
            .map(str::to_string))
    }

    fn create_folder(&self, name: &str, parent: &str) -> Result<String> {
        let url = format!("{API_BASE}/files?{}", query(&[("fields", "id")]));
        let body = json!({ "name": name, "mimeType": FOLDER_MIME, "parents": [parent] }).to_string().into_bytes();
        // Not retried: a create whose answer got lost would leave a second folder behind.
        let json = self
            .send_ok(Retry::Never, &|| HttpRequest::new("POST", url.clone()).header("Content-Type", "application/json; charset=UTF-8").body(body.clone()))?
            .json()?;
        json["id"].as_str().filter(|id| is_drive_id(id)).map(str::to_string).ok_or_else(|| Error::Remote {
            status: 200,
            message: "Google Drive did not return the new folder's id.".into(),
        })
    }

    /// Whether a folder id still names a folder that is not in the trash. Drive keeps
    /// answering for a trashed folder (listing it is empty, uploads into it "succeed"
    /// and land in the trash), so a remembered id has to be checked before it is used.
    /// A folder inside a trashed folder reports `trashed` too.
    fn folder_is_live(&self, id: &str) -> Result<bool> {
        let url = format!("{API_BASE}/files/{id}?{}", query(&[("fields", "id,trashed")]));
        let response = self.send(Retry::Transient, &|| HttpRequest::new("GET", url.clone()))?;
        match response.status {
            404 => Ok(false),
            _ if response.is_success() => Ok(response.json()?["trashed"].as_bool() != Some(true)),
            _ => Err(api_error(&response)),
        }
    }

    fn remembered(&self, cache_key: &str) -> Option<String> {
        self.folders.lock().unwrap().get(cache_key).cloned()
    }

    fn find_or_create(&self, cache_key: &str, name: &str, parent: &str, create: bool) -> Result<Option<String>> {
        let id = match self.find_folder(name, parent)? {
            Some(id) => id,
            None if create => self.create_folder(name, parent)?,
            None => return Ok(None),
        };
        self.folders.lock().unwrap().insert(cache_key.to_string(), id.clone());
        Ok(Some(id))
    }

    /// Id of `<root folder>/<game key>`, found or (when `create`) created. One caller
    /// at a time, and never an id that Drive has since trashed or deleted.
    fn game_folder(&self, game_key: &str, create: bool) -> Result<Option<String>> {
        check_game_key(game_key)?;
        let _one_at_a_time = self.resolving.lock().unwrap();
        if let Some(id) = self.remembered(game_key) {
            if self.folder_is_live(&id)? {
                return Ok(Some(id));
            }
            // Gone or trashed (possibly along with the root): start over from the top.
            self.folders.lock().unwrap().clear();
        }
        let root = match self.remembered("") {
            Some(id) if self.folder_is_live(&id)? => id,
            _ => {
                self.folders.lock().unwrap().clear();
                match self.find_or_create("", &self.root_folder, "root", create)? {
                    Some(id) => id,
                    None => return Ok(None),
                }
            }
        };
        self.find_or_create(game_key, game_key, &root, create)
    }

    fn start_upload_session(&self, folder: &str, file_name: &str, total: u64, meta: &BackupMeta) -> Result<String> {
        let url = format!("{UPLOAD_URL}?{}", query(&[("uploadType", "resumable"), ("fields", "id,name,size")]));
        let body = json!({
            "name": file_name,
            "parents": [folder],
            "mimeType": "application/zip",
            "appProperties": {
                "app": "fireplace",
                "createdAt": meta.created_at,
                "kind": meta.kind.as_str(),
                "hash": meta.hash,
                "fileCount": meta.file_count.to_string(),
                "totalBytes": meta.total_bytes.to_string(),
            },
        })
        .to_string()
        .into_bytes();
        // Starting a session twice is harmless: an unused one simply expires.
        let response = self.send_ok(Retry::Transient, &|| {
            HttpRequest::new("POST", url.clone())
                .header("Content-Type", "application/json; charset=UTF-8")
                .header("X-Upload-Content-Type", "application/zip")
                .header("X-Upload-Content-Length", total.to_string())
                .body(body.clone())
        })?;
        match response.header("Location") {
            // The backup and the sign-in token are sent to this address, so it must be Google's.
            Some(session) if is_google_api_url(session) => Ok(session.to_string()),
            Some(_) => Err(Error::Remote {
                status: response.status,
                message: "Google Drive pointed the upload at an unexpected address. Nothing was sent.".into(),
            }),
            None => Err(Error::Remote { status: response.status, message: "Google Drive did not start the upload.".into() }),
        }
    }

    /// Ask the upload session how many bytes it has. Only failures that can clear by
    /// themselves come back as [`UploadState::Busy`]; anything else (a full Drive, a
    /// lost session, a refused request) is an error to report as it is.
    fn query_upload(&self, session: &str, total: u64) -> Result<UploadState> {
        let sent = self.send(Retry::Never, &|| {
            HttpRequest::new("PUT", session.to_string()).header("Content-Range", format!("bytes */{total}")).body(Vec::new())
        });
        let response = match sent {
            Ok(response) => response,
            Err(e @ Error::Network(_)) => return Ok(UploadState::Busy(e, None)),
            Err(e) => return Err(e),
        };
        match response.status {
            308 => Ok(UploadState::Stored(next_offset(&response))),
            200 | 201 => Ok(UploadState::Done(response)),
            _ if is_transient(&response) => Ok(UploadState::Busy(api_error(&response), retry_after(&response))),
            _ => Err(api_error(&response)),
        }
    }

    /// Send the file in chunks. After a dropped connection or a 5xx the session is asked
    /// where it got to and the upload continues from there.
    fn upload_chunks(&self, session: &str, zip_path: &Path, total: u64, progress: &dyn Fn(u64, u64)) -> Result<HttpResponse> {
        let mut file = File::open(zip_path)?;
        let mut offset = 0u64;
        let mut failures = 0u32;
        loop {
            progress(offset, total);
            let len = (total - offset).min(self.chunk_size as u64) as usize;
            let mut chunk = vec![0u8; len];
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut chunk)?;
            let range = format!("bytes {}-{}/{}", offset, offset + len as u64 - 1, total);
            let sent = self.send(Retry::Never, &|| {
                HttpRequest::new("PUT", session.to_string())
                    .header("Content-Type", "application/zip")
                    .header("Content-Range", range.clone())
                    .body(chunk.clone())
            });
            let mut server_wait = None;
            let mut problem = match sent {
                Ok(r) if r.status == 200 || r.status == 201 => return Ok(r),
                Ok(r) if r.status == 308 => {
                    let next = next_offset(&r);
                    // A 308 means "not finished", so the stored count must have grown and
                    // must leave something to send (an empty chunk has no valid Content-Range).
                    if next <= offset || next >= total {
                        return Err(Error::Remote { status: 308, message: "Google Drive reported an unexpected upload position.".into() });
                    }
                    offset = next;
                    failures = 0;
                    continue;
                }
                Ok(r) if is_transient(&r) => {
                    server_wait = retry_after(&r);
                    api_error(&r)
                }
                Ok(r) => return Err(api_error(&r)),
                Err(e @ Error::Network(_)) => e,
                Err(e) => return Err(e),
            };
            // Never guess: ask the session how far it got before sending anything else.
            loop {
                failures += 1;
                if failures > MAX_CHUNK_RETRIES {
                    return Err(problem);
                }
                (self.sleep)(self.backoff(failures, server_wait.take()));
                match self.query_upload(session, total)? {
                    UploadState::Stored(stored) if stored < total => {
                        offset = stored;
                        break;
                    }
                    UploadState::Stored(_) => {
                        return Err(Error::Remote { status: 308, message: "Google Drive reported an unexpected upload position.".into() })
                    }
                    UploadState::Done(done) => return Ok(done),
                    // Keep the newest reason: that is the one to report if the retries run out.
                    UploadState::Busy(e, wait) => {
                        problem = e;
                        server_wait = wait;
                    }
                }
            }
        }
    }
}

impl BackupProvider for DriveProvider {
    fn label(&self) -> &'static str {
        "Google Drive"
    }

    fn list(&self, game_key: &str) -> Result<Vec<StoredBackup>> {
        let Some(folder) = self.game_folder(game_key, false)? else { return Ok(Vec::new()) };
        let q = format!("'{}' in parents and trashed = false", escape_query_value(&folder));
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut pairs = vec![
                ("q", q.as_str()),
                ("fields", "nextPageToken,files(id,name,size,createdTime,appProperties)"),
                ("spaces", "drive"),
                ("pageSize", "1000"),
            ];
            if let Some(token) = &page_token {
                pairs.push(("pageToken", token.as_str()));
            }
            let url = format!("{API_BASE}/files?{}", query(&pairs));
            let json = self.send_ok(Retry::Transient, &|| HttpRequest::new("GET", url.clone()))?.json()?;
            for file in json["files"].as_array().map(Vec::as_slice).unwrap_or_default() {
                if let Some(stored) = stored_from(file, parse_meta(file)) {
                    out.push(stored);
                }
            }
            match json["nextPageToken"].as_str() {
                Some(token) if !token.is_empty() => page_token = Some(token.to_string()),
                _ => break,
            }
        }
        Ok(out)
    }

    fn upload(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta) -> Result<StoredBackup> {
        self.upload_reporting(game_key, file_name, zip_path, meta, &|_, _| {})
    }

    /// Progress is reported after every chunk Drive has confirmed.
    fn upload_reporting(&self, game_key: &str, file_name: &str, zip_path: &Path, meta: &BackupMeta, progress: &dyn Fn(u64, u64)) -> Result<StoredBackup> {
        check_backup_file_name(file_name)?;
        let total = std::fs::metadata(zip_path)?.len();
        if total == 0 {
            return Err(Error::validation("Refusing to upload an empty backup."));
        }
        let folder = self.game_folder(game_key, true)?.expect("create = true always yields a folder");
        let session = self.start_upload_session(&folder, file_name, total, meta)?;
        let done = self.upload_chunks(&session, zip_path, total, progress)?;
        progress(total, total);
        let mut json = done.json()?;
        // The id is what proves the file exists. The name is the one we asked for; if
        // Drive leaves it out of the answer, that is not a failed upload.
        if json["name"].as_str().is_none() && json["id"].as_str().is_some() {
            json["name"] = Value::String(file_name.to_string());
        }
        let mut stored = stored_from(&json, meta.clone()).ok_or_else(|| Error::Remote {
            status: done.status,
            message: "Google Drive did not confirm the uploaded file.".into(),
        })?;
        if stored.size_bytes == 0 {
            stored.size_bytes = total;
        }
        Ok(stored)
    }

    fn download(&self, game_key: &str, id: &str, dest: &Path) -> Result<()> {
        check_game_key(game_key)?;
        if !is_drive_id(id) {
            return Err(Error::validation("Backup not found."));
        }
        let url = format!("{API_BASE}/files/{id}?{}", query(&[("alt", "media")]));
        let fetch = |from: &str| {
            let mut r = HttpRequest::new("GET", from.to_string());
            r.save_to = Some(dest.to_path_buf());
            r
        };
        let mut response = self.send(Retry::Transient, &|| fetch(&url))?;
        // Follow one redirect, if Drive sends one.
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.header("Location").map(str::to_string) {
                if is_google_api_url(&location) {
                    response = self.send(Retry::Transient, &|| fetch(&location))?;
                } else if is_google_content_url(&location) {
                    // Google's download hosts are not API hosts. The redirect URL is
                    // already signed for this one file, so the sign-in token stays home.
                    response = self.http.execute(fetch(&location))?;
                }
                // Anywhere else: not followed; reported below as the redirect it is.
            }
        }
        if response.is_success() {
            Ok(())
        } else {
            let _ = std::fs::remove_file(dest);
            Err(api_error(&response))
        }
    }

    /// Moves the file to Drive's trash, where Google keeps it for 30 days.
    fn remove(&self, game_key: &str, id: &str) -> Result<()> {
        check_game_key(game_key)?;
        if !is_drive_id(id) {
            return Err(Error::validation("Backup not found."));
        }
        let url = format!("{API_BASE}/files/{id}?{}", query(&[("fields", "id")]));
        let body = json!({ "trashed": true }).to_string().into_bytes();
        // Trashing twice ends in the same state, so this is safe to repeat.
        self.send_ok(Retry::Transient, &|| HttpRequest::new("PATCH", url.clone()).header("Content-Type", "application/json; charset=UTF-8").body(body.clone()))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "drive_tests.rs"]
mod tests;
