//! An in-memory stand-in for Google's token endpoint and the parts of Drive v3 the app
//! uses. Test-only. It is strict where strictness catches client bugs:
//! - the token endpoint checks the client id, the client secret, the redirect URI and
//!   the PKCE verifier against the authorization that issued the code;
//! - bearer tokens must be current, and must never be sent to a non-API host;
//! - upload chunks must start exactly where the session left off and be multiples of
//!   256 KiB (except the last);
//! - a trashed folder behaves as it does on Drive: it still answers, lists as empty,
//!   and accepts uploads, which then sit in the trash.

use std::collections::HashMap;
use std::sync::Mutex;

use regex::Regex;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::http::{HttpClient, HttpRequest, HttpResponse};
use crate::oauth::{Pkce, DRIVE_FILE_SCOPE, REVOKE_ENDPOINT, TOKEN_ENDPOINT};

/// The OAuth client the fake "has registered". Anything else is rejected.
pub const CLIENT_ID: &str = "client-123";
pub const CLIENT_SECRET: &str = "shh";
const CHUNK_UNIT: usize = 256 * 1024;
const DOWNLOAD_HOST: &str = "doc-0s-9k-docs.googleusercontent.com";
/// Line break of a multipart body.
const CRLF: &str = "\u{000D}\u{000A}";

#[derive(Debug, Clone)]
pub struct FakeFile {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub mime: String,
    pub trashed: bool,
    pub content: Vec<u8>,
    pub app_properties: Value,
    pub created_time: String,
}

struct Session {
    meta: Value,
    total: usize,
    received: Vec<u8>,
}

/// A planned failure for the next matching requests.
struct Fault {
    method: &'static str,
    url_part: String,
    /// `Some(status)` answers with that status; `None` is a dropped connection.
    status: Option<u16>,
    /// Apply the request's effect first, then fail (a response lost on the way back).
    after_effect: bool,
    remaining: usize,
    body: Value,
    headers: Vec<(String, String)>,
}

#[derive(Default)]
struct State {
    files: Vec<FakeFile>,
    sessions: HashMap<String, Session>,
    next_id: u32,
    valid_access: Vec<String>,
    token_counter: u32,
    grant_revoked: bool,
    omit_refresh: bool,
    offline: bool,
    token_forms: Vec<HashMap<String, String>>,
    revoked: Vec<String>,
    faults: Vec<Fault>,
    log: Vec<(String, String)>,
    page_size: usize,
    /// Authorization codes issued and not yet redeemed: code -> (redirect URI, PKCE challenge).
    codes: HashMap<String, (String, String)>,
    code_counter: u32,
    granted_scope: String,
    current_refresh: String,
    refresh_counter: u32,
    rotate_refresh: bool,
    redirect_downloads: bool,
    upload_location_host: Option<String>,
    omit_upload_name: bool,
    /// Requests that carried a bearer token to a host that must never see one.
    bearer_leaks: Vec<String>,
    /// Answer the next chunk with a 308 that claims every byte is stored.
    claim_all_stored: bool,
    /// Chunks whose Content-Range could not be parsed or made no sense.
    bad_ranges: usize,
    /// Google's clock, as an offset from this PC's: when set, every answer carries a
    /// `Date` header and new files are dated by it.
    server_clock: Option<chrono::Duration>,
}

pub struct FakeDrive {
    state: Mutex<State>,
}

fn respond(status: u16, body: Value) -> HttpResponse {
    HttpResponse { status, headers: vec![("Content-Type".into(), "application/json".into())], body: body.to_string().into_bytes() }
}

/// As Google's APIs do: JSON comes back indented unless the request says `prettyPrint=false`.
fn shaped(request: &HttpRequest, mut response: HttpResponse) -> HttpResponse {
    let json = response.header("Content-Type").is_some_and(|t| t.starts_with("application/json"));
    if json && params(&request.url).get("prettyPrint").map(String::as_str) != Some("false") {
        if let Ok(value) = serde_json::from_slice::<Value>(&response.body) {
            if let Ok(pretty) = serde_json::to_vec_pretty(&value) {
                response.body = pretty;
            }
        }
    }
    response
}

/// The listed fields of each file, as Drive returns only what `fields=files(...)` asks for.
fn only_fields(request: &HttpRequest, file: Value) -> Value {
    let fields = params(&request.url).get("fields").cloned().unwrap_or_default();
    let Some(inner) = fields.split_once("files(").and_then(|(_, rest)| rest.split_once(')')).map(|(inner, _)| inner.to_string()) else {
        return file;
    };
    let wanted: Vec<&str> = inner.split(',').map(str::trim).collect();
    match file {
        Value::Object(map) => Value::Object(map.into_iter().filter(|(k, _)| wanted.contains(&k.as_str())).collect()),
        other => other,
    }
}

/// App properties as Drive would show them: without the fake's own bookkeeping.
fn public_properties(props: &Value) -> Value {
    match props {
        Value::Object(map) => Value::Object(map.iter().filter(|(k, _)| !k.starts_with('_')).map(|(k, v)| (k.clone(), v.clone())).collect()),
        other => other.clone(),
    }
}

fn error_body(status: u16, reason: &str, message: &str) -> Value {
    json!({ "error": { "code": status, "message": message, "errors": [{ "reason": reason, "message": message }] } })
}

fn params(url: &str) -> HashMap<String, String> {
    url::Url::parse(url).map(|u| u.query_pairs().into_owned().collect()).unwrap_or_default()
}

fn path(url: &str) -> String {
    url::Url::parse(url).map(|u| u.path().to_string()).unwrap_or_default()
}

impl Default for FakeDrive {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDrive {
    pub fn new() -> Self {
        FakeDrive {
            state: Mutex::new(State {
                page_size: 1000,
                granted_scope: DRIVE_FILE_SCOPE.into(),
                current_refresh: "refresh-1".into(),
                refresh_counter: 1,
                ..Default::default()
            }),
        }
    }

    /// What the browser step does: the user approves, and Google issues a one-time
    /// code bound to this redirect URI and PKCE challenge.
    pub fn authorize(&self, redirect_uri: &str, challenge: &str) -> String {
        let mut s = self.state.lock().unwrap();
        s.code_counter += 1;
        let code = format!("4/code-{}", s.code_counter);
        s.codes.insert(code.clone(), (redirect_uri.to_string(), challenge.to_string()));
        code
    }

    /// The scopes the user ticked on the consent screen.
    pub fn grant_scope(&self, scope: &str) {
        self.state.lock().unwrap().granted_scope = scope.into();
    }

    /// Every refresh hands out a new refresh token and retires the old one.
    pub fn rotate_refresh_tokens(&self, rotate: bool) {
        self.state.lock().unwrap().rotate_refresh = rotate;
    }

    /// Downloads answer with a redirect to a content host, as Drive may.
    pub fn redirect_downloads(&self, redirect: bool) {
        self.state.lock().unwrap().redirect_downloads = redirect;
    }

    /// Start upload sessions on some other host (a misbehaving or spoofed server).
    pub fn set_upload_location_host(&self, host: &str) {
        self.state.lock().unwrap().upload_location_host = Some(host.into());
    }

    /// Leave `name` out of the final upload response.
    pub fn omit_upload_name(&self, omit: bool) {
        self.state.lock().unwrap().omit_upload_name = omit;
    }

    /// Move a file or folder to the trash, as the user would in Drive's web UI.
    pub fn trash(&self, id: &str) {
        let mut s = self.state.lock().unwrap();
        if let Some(f) = s.files.iter_mut().find(|f| f.id == id) {
            f.trashed = true;
        }
    }

    /// Misbehave once: accept the next chunk but answer 308 with a Range covering the whole file.
    pub fn claim_all_stored_once(&self) {
        self.state.lock().unwrap().claim_all_stored = true;
    }

    pub fn bad_ranges(&self) -> usize {
        self.state.lock().unwrap().bad_ranges
    }

    pub fn bearer_leaks(&self) -> Vec<String> {
        self.state.lock().unwrap().bearer_leaks.clone()
    }

    /// True when the file itself or any folder above it is in the trash.
    fn in_trash(files: &[FakeFile], id: &str) -> bool {
        let mut current = id.to_string();
        while let Some(f) = files.iter().find(|f| f.id == current) {
            if f.trashed {
                return true;
            }
            current = f.parent.clone();
        }
        false
    }

    pub fn is_in_trash(&self, id: &str) -> bool {
        Self::in_trash(&self.state.lock().unwrap().files, id)
    }

    // ---- knobs -------------------------------------------------------------------

    pub fn set_offline(&self, offline: bool) {
        self.state.lock().unwrap().offline = offline;
    }

    /// The user removed the app's access: refresh fails with `invalid_grant`.
    pub fn revoke_grant(&self) {
        let mut s = self.state.lock().unwrap();
        s.grant_revoked = true;
        s.valid_access.clear();
    }

    pub fn restore_grant(&self) {
        self.state.lock().unwrap().grant_revoked = false;
    }

    /// Access tokens handed out so far stop working (as if an hour had passed).
    pub fn expire_access_tokens(&self) {
        self.state.lock().unwrap().valid_access.clear();
    }

    pub fn omit_refresh_token(&self, omit: bool) {
        self.state.lock().unwrap().omit_refresh = omit;
    }

    pub fn set_page_size(&self, n: usize) {
        self.state.lock().unwrap().page_size = n;
    }

    pub fn fail(&self, method: &'static str, url_part: &str, status: u16, times: usize) {
        self.fail_with(method, url_part, status, times, error_body(status, "backendError", "Injected failure"));
    }

    pub fn fail_with(&self, method: &'static str, url_part: &str, status: u16, times: usize, body: Value) {
        self.fail_with_headers(method, url_part, status, times, body, &[]);
    }

    pub fn fail_with_headers(&self, method: &'static str, url_part: &str, status: u16, times: usize, body: Value, headers: &[(&str, &str)]) {
        let headers = headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
        self.state.lock().unwrap().faults.push(Fault { method, url_part: url_part.into(), status: Some(status), after_effect: false, remaining: times, body, headers });
    }

    /// The connection drops before the request has any effect.
    pub fn drop_connection(&self, method: &'static str, url_part: &str, times: usize) {
        self.state.lock().unwrap().faults.push(Fault { method, url_part: url_part.into(), status: None, after_effect: false, remaining: times, body: Value::Null, headers: Vec::new() });
    }

    /// The request takes effect but its response never arrives.
    pub fn lose_response(&self, method: &'static str, url_part: &str, times: usize) {
        self.state.lock().unwrap().faults.push(Fault { method, url_part: url_part.into(), status: None, after_effect: true, remaining: times, body: Value::Null, headers: Vec::new() });
    }

    pub fn clear_faults(&self) {
        self.state.lock().unwrap().faults.clear();
    }

    // ---- inspection --------------------------------------------------------------

    pub fn token_calls(&self) -> usize {
        self.state.lock().unwrap().token_forms.len()
    }

    pub fn last_token_form(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().token_forms.last().cloned().unwrap_or_default()
    }

    pub fn revoked_tokens(&self) -> Vec<String> {
        self.state.lock().unwrap().revoked.clone()
    }

    pub fn files(&self) -> Vec<FakeFile> {
        self.state.lock().unwrap().files.clone()
    }

    pub fn live_files_named(&self, name: &str) -> Vec<FakeFile> {
        let files = self.files();
        files.iter().filter(|f| f.name == name && !Self::in_trash(&files, &f.id)).cloned().collect()
    }

    /// `(method, url)` of every request that reached the fake, in order.
    pub fn log(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn count(&self, method: &str, url_part: &str) -> usize {
        self.log().iter().filter(|(m, u)| m == method && u.contains(url_part)).count()
    }

    pub fn clear_log(&self) {
        self.state.lock().unwrap().log.clear();
    }

    /// Path of a file as a person would see it in Drive, e.g. `GameSaves/Test Game/x.zip`.
    pub fn path_of(&self, id: &str) -> String {
        let files = self.files();
        let mut parts = Vec::new();
        let mut current = id.to_string();
        while let Some(f) = files.iter().find(|f| f.id == current) {
            parts.push(f.name.clone());
            current = f.parent.clone();
        }
        parts.reverse();
        parts.join("/")
    }

    // ---- handlers ----------------------------------------------------------------

    fn token(s: &mut State, request: &HttpRequest) -> HttpResponse {
        let form: HashMap<String, String> =
            url::form_urlencoded::parse(request.body.as_deref().unwrap_or_default()).into_owned().collect();
        s.token_forms.push(form.clone());
        let mint = |s: &mut State| {
            s.token_counter += 1;
            let token = format!("access-{}", s.token_counter);
            s.valid_access.push(token.clone());
            token
        };
        if form.get("client_id").map(String::as_str) != Some(CLIENT_ID) {
            return respond(401, json!({ "error": "invalid_client", "error_description": "The OAuth client was not found." }));
        }
        match form.get("client_secret").map(String::as_str) {
            Some(CLIENT_SECRET) => {}
            None => return respond(400, json!({ "error": "invalid_request", "error_description": "client_secret is missing." })),
            Some(_) => return respond(401, json!({ "error": "invalid_client", "error_description": "Unauthorized" })),
        }
        let field = |name: &str| form.get(name).cloned().unwrap_or_default();
        match form.get("grant_type").map(String::as_str) {
            Some("authorization_code") => {
                // A code works once, and only with the redirect URI and verifier it was issued for.
                let Some((redirect, challenge)) = s.codes.remove(&field("code")) else {
                    return respond(400, json!({ "error": "invalid_grant", "error_description": "Malformed auth code." }));
                };
                if field("redirect_uri") != redirect {
                    return respond(400, json!({ "error": "redirect_uri_mismatch", "error_description": "Bad Request" }));
                }
                if Pkce::challenge_for(&field("code_verifier")) != challenge {
                    return respond(400, json!({ "error": "invalid_grant", "error_description": "Invalid code verifier." }));
                }
                s.grant_revoked = false;
                let access = mint(s);
                let mut body = json!({ "access_token": access, "expires_in": 3600, "token_type": "Bearer", "scope": s.granted_scope });
                if !s.omit_refresh {
                    body["refresh_token"] = json!(s.current_refresh);
                }
                respond(200, body)
            }
            Some("refresh_token") if s.grant_revoked || field("refresh_token") != s.current_refresh => {
                respond(400, json!({ "error": "invalid_grant", "error_description": "Token has been expired or revoked." }))
            }
            Some("refresh_token") => {
                let access = mint(s);
                let mut body = json!({ "access_token": access, "expires_in": 3600, "token_type": "Bearer" });
                if s.rotate_refresh {
                    s.refresh_counter += 1;
                    s.current_refresh = format!("refresh-{}", s.refresh_counter);
                    body["refresh_token"] = json!(s.current_refresh);
                }
                respond(200, body)
            }
            _ => respond(400, json!({ "error": "unsupported_grant_type" })),
        }
    }

    fn created_time(s: &State) -> String {
        match s.server_clock {
            Some(offset) => (chrono::Utc::now() + offset).to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            None => format!("2026-01-01T00:00:{:02}Z", s.next_id % 60),
        }
    }

    /// Run Google's clock `offset` from this PC's (e.g. this PC two days fast: minus two
    /// days). From now on answers carry a `Date` header and new files are dated by it.
    pub fn set_server_clock(&self, offset: chrono::Duration) {
        self.state.lock().unwrap().server_clock = Some(offset);
    }

    fn new_id(s: &mut State, prefix: &str) -> String {
        s.next_id += 1;
        format!("{prefix}_{:04}-x", s.next_id)
    }

    fn list(s: &State, request: &HttpRequest) -> HttpResponse {
        let p = params(&request.url);
        let q = p.get("q").cloned().unwrap_or_default();
        let grab = |pattern: &str| Regex::new(pattern).unwrap().captures(&q).map(|c| c[1].replace("\\'", "'").replace("\\\\", "\\"));
        let parent = grab(r"'((?:[^'\\]|\\.)*)' in parents");
        let name = grab(r"name = '((?:[^'\\]|\\.)*)'");
        let mime = grab(r"mimeType = '((?:[^'\\]|\\.)*)'");
        let matches: Vec<&FakeFile> = s
            .files
            .iter()
            .filter(|f| !Self::in_trash(&s.files, &f.id) || !q.contains("trashed = false"))
            .filter(|f| parent.as_ref().is_none_or(|p| &f.parent == p))
            .filter(|f| name.as_ref().is_none_or(|n| &f.name == n))
            .filter(|f| mime.as_ref().is_none_or(|m| &f.mime == m))
            .collect();
        let start: usize = p.get("pageToken").and_then(|t| t.parse().ok()).unwrap_or(0);
        let requested: usize = p.get("pageSize").and_then(|t| t.parse().ok()).unwrap_or(100);
        let size = requested.min(s.page_size).max(1);
        let page: Vec<Value> = matches
            .iter()
            .skip(start)
            .take(size)
            .map(|f| {
                only_fields(
                    request,
                    json!({
                        "id": f.id, "name": f.name, "size": f.content.len().to_string(),
                        "createdTime": f.created_time, "appProperties": public_properties(&f.app_properties),
                    }),
                )
            })
            .collect();
        let mut body = json!({ "files": page });
        if start + size < matches.len() {
            body["nextPageToken"] = json!((start + size).to_string());
        }
        respond(200, body)
    }

    fn put_chunk(s: &mut State, request: &HttpRequest, upload_id: &str) -> HttpResponse {
        let Some(range) = request.get_header("Content-Range").map(str::to_string) else {
            return respond(400, error_body(400, "badRequest", "Content-Range required"));
        };
        let body = request.body.clone().unwrap_or_default();
        if s.claim_all_stored && !range.starts_with("bytes */") {
            s.claim_all_stored = false;
            let total = s.sessions.get(upload_id).map_or(0, |x| x.total);
            return HttpResponse { status: 308, headers: vec![("Range".into(), format!("bytes=0-{}", total.saturating_sub(1)))], body: vec![] };
        }
        let mut bad = false;
        let Some(session) = s.sessions.get_mut(upload_id) else {
            return respond(404, error_body(404, "notFound", "Upload session not found"));
        };
        if !range.starts_with("bytes */") {
            let parsed = Regex::new(r"^bytes (\d+)-(\d+)/(\d+)$").unwrap().captures(&range).map(|c| {
                (c[1].parse::<usize>().unwrap(), c[2].parse::<usize>().unwrap(), c[3].parse::<usize>().unwrap())
            });
            match parsed {
                Some((_, end, total)) if end + 1 < total && !body.len().is_multiple_of(CHUNK_UNIT) => {
                    return respond(400, error_body(400, "badRequest", "Chunks other than the last must be a multiple of 256 KiB"));
                }
                Some((start, end, total))
                    if start == session.received.len() && end + 1 - start == body.len() && total == session.total && end < total =>
                {
                    session.received.extend_from_slice(&body);
                }
                _ => bad = true,
            }
        }
        if bad {
            let at = session.received.len();
            s.bad_ranges += 1;
            return respond(400, error_body(400, "badRequest", &format!("Bad chunk {range} at {at}")));
        }
        if session.received.len() < session.total {
            let mut r = HttpResponse { status: 308, headers: vec![], body: vec![] };
            if !session.received.is_empty() {
                r.headers.push(("Range".into(), format!("bytes=0-{}", session.received.len() - 1)));
            }
            return r;
        }
        // Complete: turn the session into a file (once; later status queries find the file).
        let meta = session.meta.clone();
        let name = meta["name"].as_str().unwrap_or("").to_string();
        let parent = meta["parents"][0].as_str().unwrap_or("root").to_string();
        let omit_name = s.omit_upload_name;
        let done = |id: &str, name: &str, size: usize| {
            let mut body = json!({ "id": id, "size": size.to_string() });
            if !omit_name {
                body["name"] = json!(name);
            }
            respond(200, body)
        };
        if let Some(existing) = s.files.iter().find(|f| f.app_properties["_session"] == json!(upload_id)) {
            return done(&existing.id, &existing.name, existing.content.len());
        }
        let content = s.sessions[upload_id].received.clone();
        let id = Self::new_id(s, "file");
        let mut props = meta["appProperties"].clone();
        props["_session"] = json!(upload_id);
        let created_time = Self::created_time(s);
        s.files.push(FakeFile { id: id.clone(), name: name.clone(), parent, mime: meta["mimeType"].as_str().unwrap_or("application/octet-stream").into(), trashed: false, content: content.clone(), app_properties: props, created_time });
        done(&id, &name, content.len())
    }

    /// `uploadType=multipart`: a `multipart/related` body of exactly two parts, the
    /// file's metadata as JSON and then its bytes.
    fn multipart(s: &mut State, request: &HttpRequest) -> HttpResponse {
        let bad = |why: &str| respond(400, error_body(400, "badRequest", why));
        let Some(boundary) = request.get_header("Content-Type").and_then(|t| t.strip_prefix("multipart/related; boundary=")).map(str::to_string) else {
            return bad("Content-Type must be multipart/related with a boundary");
        };
        let body = request.body.clone().unwrap_or_default();
        let find = |from: usize, needle: &[u8]| body[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from);
        let open = format!("--{boundary}{CRLF}").into_bytes();
        let between = format!("{CRLF}--{boundary}{CRLF}").into_bytes();
        let close = format!("{CRLF}--{boundary}--{CRLF}").into_bytes();
        if !body.starts_with(&open) || !body.ends_with(&close) {
            return bad("Malformed multipart body");
        }
        let Some(split) = find(open.len(), &between) else { return bad("Expected two parts") };
        let part = |from: usize, to: usize| -> Option<(String, Vec<u8>)> {
            let blank = format!("{CRLF}{CRLF}").into_bytes();
            let head_end = body[from..to].windows(4).position(|w| w == blank.as_slice())? + from;
            Some((String::from_utf8_lossy(&body[from..head_end]).into_owned(), body[head_end + 4..to].to_vec()))
        };
        let (Some((meta_head, meta)), Some((_, content))) = (part(open.len(), split), part(split + between.len(), body.len() - close.len())) else {
            return bad("Malformed part");
        };
        if !meta_head.to_ascii_lowercase().contains("application/json") {
            return bad("The first part must be the JSON metadata");
        }
        let meta: Value = serde_json::from_slice(&meta).unwrap_or(Value::Null);
        let id = Self::new_id(s, "file");
        let name = meta["name"].as_str().unwrap_or("").to_string();
        let created_time = Self::created_time(s);
        let size = content.len();
        s.files.push(FakeFile {
            id: id.clone(),
            name: name.clone(),
            parent: meta["parents"][0].as_str().unwrap_or("root").to_string(),
            mime: meta["mimeType"].as_str().unwrap_or("application/octet-stream").into(),
            trashed: false,
            content,
            app_properties: meta["appProperties"].clone(),
            created_time,
        });
        let mut answer = json!({ "id": id, "size": size.to_string() });
        if !s.omit_upload_name {
            answer["name"] = json!(name);
        }
        respond(200, answer)
    }

    fn route(s: &mut State, request: &HttpRequest) -> Result<HttpResponse> {
        let url_path = path(&request.url);
        let p = params(&request.url);
        if request.url == TOKEN_ENDPOINT {
            return Ok(Self::token(s, request));
        }
        if request.url == REVOKE_ENDPOINT {
            let form: HashMap<String, String> =
                url::form_urlencoded::parse(request.body.as_deref().unwrap_or_default()).into_owned().collect();
            s.revoked.push(form.get("token").cloned().unwrap_or_default());
            s.grant_revoked = true;
            return Ok(respond(200, json!({})));
        }

        // Content hosts serve a signed URL and must never be shown the sign-in token.
        let host = url::Url::parse(&request.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        if host != "www.googleapis.com" {
            if request.get_header("Authorization").is_some() {
                s.bearer_leaks.push(request.url.clone());
                return Ok(respond(400, error_body(400, "badRequest", "Authorization header not allowed here")));
            }
            let id = url_path.rsplit('/').next().unwrap_or_default();
            let file = s.files.iter().find(|f| f.id == id).filter(|_| host == DOWNLOAD_HOST && request.method == "GET");
            let Some(file) = file else {
                return Ok(respond(404, error_body(404, "notFound", &format!("No route for {} {}", request.method, request.url))));
            };
            if let Some(dest) = &request.save_to {
                std::fs::write(dest, &file.content)?;
                return Ok(HttpResponse { status: 200, headers: vec![], body: vec![] });
            }
            return Ok(HttpResponse { status: 200, headers: vec![], body: file.content.clone() });
        }

        let bearer = request.get_header("Authorization").and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        if !s.valid_access.iter().any(|t| t == bearer) {
            return Ok(respond(401, error_body(401, "authError", "Invalid Credentials")));
        }

        match (request.method, url_path.as_str()) {
            ("GET", "/drive/v3/about") => Ok(respond(200, json!({ "user": { "displayName": "Ann", "emailAddress": "ann@example.com" } }))),
            ("GET", "/drive/v3/files") => Ok(Self::list(s, request)),
            ("POST", "/drive/v3/files") => {
                let meta: Value = serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap_or(Value::Null);
                let id = Self::new_id(s, "folder");
                s.files.push(FakeFile {
                    id: id.clone(),
                    name: meta["name"].as_str().unwrap_or("").into(),
                    parent: meta["parents"][0].as_str().unwrap_or("root").into(),
                    mime: meta["mimeType"].as_str().unwrap_or("").into(),
                    trashed: false,
                    content: vec![],
                    app_properties: Value::Null,
                    created_time: "2026-01-01T00:00:00Z".into(),
                });
                Ok(respond(200, json!({ "id": id })))
            }
            ("POST", "/upload/drive/v3/files") if p.get("uploadType").map(String::as_str) == Some("resumable") => {
                let meta: Value = serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap_or(Value::Null);
                let total: usize = request.get_header("X-Upload-Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
                let upload_id = Self::new_id(s, "session");
                s.sessions.insert(upload_id.clone(), Session { meta, total, received: vec![] });
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![(
                        "Location".into(),
                        format!(
                            "https://{}/upload/drive/v3/files?uploadType=resumable&upload_id={upload_id}",
                            s.upload_location_host.as_deref().unwrap_or("www.googleapis.com")
                        ),
                    )],
                    body: vec![],
                })
            }
            ("POST", "/upload/drive/v3/files") if p.get("uploadType").map(String::as_str) == Some("multipart") => Ok(Self::multipart(s, request)),
            ("PUT", "/upload/drive/v3/files") => {
                let upload_id = p.get("upload_id").cloned().unwrap_or_default();
                Ok(Self::put_chunk(s, request, &upload_id))
            }
            (method, file_path) if file_path.starts_with("/drive/v3/files/") => {
                let id = &file_path["/drive/v3/files/".len()..];
                let in_trash = Self::in_trash(&s.files, id);
                let redirect = s.redirect_downloads;
                let Some(file) = s.files.iter_mut().find(|f| f.id == id) else {
                    return Ok(respond(404, error_body(404, "notFound", &format!("File not found: {id}."))));
                };
                match method {
                    "GET" if p.get("alt").map(String::as_str) == Some("media") && redirect => Ok(HttpResponse {
                        status: 302,
                        headers: vec![("Location".into(), format!("https://{DOWNLOAD_HOST}/docs/securesc/{id}"))],
                        body: vec![],
                    }),
                    // Metadata. A trashed folder is still found; it just says so.
                    "GET" if !p.contains_key("alt") => Ok(respond(200, json!({ "id": id, "name": file.name, "trashed": in_trash }))),
                    "GET" if p.get("alt").map(String::as_str) == Some("media") => {
                        if let Some(dest) = &request.save_to {
                            std::fs::write(dest, &file.content)?;
                            Ok(HttpResponse { status: 200, headers: vec![], body: vec![] })
                        } else {
                            Ok(HttpResponse { status: 200, headers: vec![], body: file.content.clone() })
                        }
                    }
                    "PATCH" => {
                        let patch: Value = serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap_or(Value::Null);
                        if let Some(t) = patch["trashed"].as_bool() {
                            file.trashed = t;
                        }
                        // As Drive does: the given properties are merged in, and a null removes one.
                        if let Some(props) = patch["appProperties"].as_object() {
                            if !file.app_properties.is_object() {
                                file.app_properties = json!({});
                            }
                            let own = file.app_properties.as_object_mut().expect("just made an object");
                            for (k, v) in props {
                                if v.is_null() {
                                    own.remove(k);
                                } else {
                                    own.insert(k.clone(), v.clone());
                                }
                            }
                        }
                        Ok(respond(200, json!({ "id": id })))
                    }
                    _ => Ok(respond(405, error_body(405, "methodNotAllowed", "Unsupported in fake"))),
                }
            }
            _ => Ok(respond(404, error_body(404, "notFound", &format!("No route for {} {}", request.method, request.url)))),
        }
    }
}

impl HttpClient for FakeDrive {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
        let mut s = self.state.lock().unwrap();
        if s.offline {
            return Err(Error::Network("Could not reach the server (offline). Check your internet connection.".into()));
        }
        assert!(request.url.starts_with("https://"), "every request must use https: {}", request.url);
        s.log.push((request.method.to_string(), request.url.clone()));

        let fault = s.faults.iter_mut().find(|f| f.remaining > 0 && f.method == request.method && request.url.contains(&f.url_part)).map(|f| {
            f.remaining -= 1;
            (f.status, f.after_effect, (f.body.clone(), f.headers.clone()))
        });
        match fault {
            Some((Some(status), _, (body, headers))) => {
                let mut response = respond(status, body);
                response.headers.extend(headers);
                Ok(response)
            }
            Some((None, false, _)) => Err(Error::Network("Could not reach the server (connection reset). Check your internet connection.".into())),
            Some((None, true, _)) => {
                Self::route(&mut s, &request)?;
                Err(Error::Network("Could not reach the server (connection reset). Check your internet connection.".into()))
            }
            None => Self::route(&mut s, &request).map(|response| {
                let mut response = shaped(&request, response);
                if let Some(offset) = s.server_clock {
                    response.headers.push(("Date".into(), (chrono::Utc::now() + offset).format("%a, %d %b %Y %H:%M:%S GMT").to_string()));
                }
                response
            }),
        }
    }
}
