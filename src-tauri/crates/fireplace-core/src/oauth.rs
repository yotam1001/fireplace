//! Google OAuth 2.0 for installed apps: PKCE, a one-shot loopback redirect listener on
//! 127.0.0.1, code exchange, refresh, and revocation. Secrets go through [`SecretStore`];
//! nothing here writes a credential to an ordinary file.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use crate::error::{Error, Result};
use crate::http::{HttpClient, HttpRequest, HttpResponse};

pub const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const REVOKE_ENDPOINT: &str = "https://oauth2.googleapis.com/revoke";
/// Per-file access: the app can only see and change files it created itself.
pub const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

pub const SECRET_REFRESH_TOKEN: &str = "google-drive-refresh-token";
pub const SECRET_CLIENT_SECRET: &str = "google-drive-client-secret";

/// Where secrets live. The app backs this with Windows Credential Manager.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>>;
    fn set(&self, name: &str, value: &str) -> Result<()>;
    fn delete(&self, name: &str) -> Result<()>;
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemorySecretStore {
    values: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemorySecretStore {
    fn get(&self, name: &str) -> Result<Option<String>> {
        Ok(self.values.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        self.values.lock().unwrap().insert(name.to_string(), value.to_string());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<()> {
        self.values.lock().unwrap().remove(name);
        Ok(())
    }
}

/// URL-safe random text carrying `bytes` bytes of entropy.
pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("OS random source unavailable");
    URL_SAFE_NO_PAD.encode(buf)
}

#[derive(Debug, Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn generate() -> Self {
        // 64 random bytes -> 86 characters, inside RFC 7636's 43..=128 range.
        let verifier = random_token(64);
        let challenge = Self::challenge_for(&verifier);
        Pkce { verifier, challenge }
    }

    /// `BASE64URL(SHA256(verifier))` without padding (the S256 method).
    pub fn challenge_for(verifier: &str) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    }
}

pub fn build_auth_url(client_id: &str, redirect_uri: &str, challenge: &str, state: &str) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", DRIVE_FILE_SCOPE)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        // Ask for a refresh token, and ask every time so reconnecting always yields one.
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .finish();
    format!("{AUTH_ENDPOINT}?{query}")
}

/// What the browser brought back to the loopback address.
#[derive(Debug, PartialEq)]
pub enum Callback {
    Code(String),
    /// A request that is not the OAuth redirect (favicon, wrong path, wrong state).
    Ignore,
}

/// Parse the first line of the redirect request, e.g. `GET /?code=…&state=… HTTP/1.1`.
/// A missing or different `state` is never accepted.
pub fn parse_callback(request_line: &str, expected_state: &str) -> Result<Callback> {
    let mut parts = request_line.split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else { return Ok(Callback::Ignore) };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/" {
        return Ok(Callback::Ignore);
    }
    let params: HashMap<String, String> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    if params.get("state").map(String::as_str) != Some(expected_state) {
        return Ok(Callback::Ignore);
    }
    if let Some(error) = params.get("error") {
        return Err(Error::Auth(match error.as_str() {
            "access_denied" => "Google sign-in was cancelled.".into(),
            other => format!("Google sign-in failed: {}.", other.chars().filter(|c| !c.is_control()).take(80).collect::<String>()),
        }));
    }
    match params.get("code") {
        Some(code) if !code.is_empty() => Ok(Callback::Code(code.clone())),
        _ => Ok(Callback::Ignore),
    }
}

const PAGE_OK: &str = "<!doctype html><meta charset=utf-8><title>Fireplace</title><body style=\"font:16px system-ui;background:#14171c;color:#e6e8eb;display:grid;place-items:center;height:100vh;margin:0\"><div><h2>Sign-in received</h2><p>Return to Fireplace to finish connecting. It will tell you whether Google Drive is connected.</p></div>";
const PAGE_FAIL: &str = "<!doctype html><meta charset=utf-8><title>Fireplace</title><body style=\"font:16px system-ui;background:#14171c;color:#e6e8eb;display:grid;place-items:center;height:100vh;margin:0\"><div><h2>Sign-in did not complete</h2><p>Return to Fireplace and try again.</p></div>";

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// A listener on `127.0.0.1:<random port>` that waits for the single OAuth redirect.
pub struct LoopbackServer {
    listener: TcpListener,
    port: u16,
}

/// Browsers open spare connections that never send anything. Each connection gets its
/// own short-lived thread so an idle one cannot hold up the real redirect.
const MAX_OPEN_CONNECTIONS: usize = 16;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(3);

impl LoopbackServer {
    pub fn bind() -> Result<Self> {
        // Loopback only: never reachable from another machine.
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        Ok(LoopbackServer { listener, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Block until the redirect with the right `state` arrives, the timeout passes, or
    /// `cancel` is set. Cancel and timeout are noticed within a fraction of a second no
    /// matter what the connected sockets are doing.
    pub fn wait_for_code(&self, expected_state: &str, timeout: Duration, cancel: &AtomicBool) -> Result<String> {
        let deadline = Instant::now() + timeout;
        let (found, results) = mpsc::channel::<Result<String>>();
        let open = Arc::new(AtomicUsize::new(0));
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Auth("Google sign-in was cancelled.".into()));
            }
            if let Ok(result) = results.try_recv() {
                return result;
            }
            if Instant::now() >= deadline {
                return Err(Error::Auth("Timed out waiting for the Google sign-in to finish.".into()));
            }
            let stream = match self.listener.accept() {
                Ok((stream, peer)) if peer.ip().is_loopback() => stream,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(25));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if open.load(Ordering::SeqCst) >= MAX_OPEN_CONNECTIONS {
                continue; // dropped; a browser simply retries
            }
            open.fetch_add(1, Ordering::SeqCst);
            let (found, open, state) = (found.clone(), open.clone(), expected_state.to_string());
            std::thread::spawn(move || {
                let outcome = serve_connection(stream, &state);
                open.fetch_sub(1, Ordering::SeqCst);
                if let Some(result) = outcome {
                    let _ = found.send(result);
                }
            });
        }
    }
}

/// Answer one connection. `Some` when it carried the OAuth redirect (or its error).
fn serve_connection(mut stream: TcpStream, expected_state: &str) -> Option<Result<String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(CONNECTION_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECTION_TIMEOUT));
    let line = read_request_line(&stream)?;
    match parse_callback(&line, expected_state) {
        Ok(Callback::Code(code)) => {
            respond(&mut stream, "200 OK", PAGE_OK);
            Some(Ok(code))
        }
        Ok(Callback::Ignore) => {
            respond(&mut stream, "404 Not Found", PAGE_FAIL);
            None
        }
        Err(e) => {
            respond(&mut stream, "200 OK", PAGE_FAIL);
            Some(Err(e))
        }
    }
}

/// Read the request line, then drain the headers so the browser gets a clean response.
/// Everything is bounded: a local process cannot make this read without limit.
fn read_request_line(stream: &TcpStream) -> Option<String> {
    use std::io::Read;
    let mut reader = BufReader::new(stream.try_clone().ok()?).take(16 * 1024);
    let mut first = String::new();
    if !matches!(reader.read_line(&mut first), Ok(n) if n > 0) {
        return None;
    }
    let mut header = String::new();
    loop {
        header.clear();
        match reader.read_line(&mut header) {
            Ok(n) if n > 0 && !header.trim().is_empty() => continue,
            _ => break,
        }
    }
    Some(first)
}

#[derive(Debug, Clone)]
struct AccessToken {
    value: String,
    expires_at: Instant,
}

/// The result of a code exchange that has not been made permanent yet. The refresh
/// token is only written to the secret store by [`DriveAuth::save_grant`], after the
/// caller has proved the sign-in actually works against Drive.
pub struct Grant {
    refresh_token: String,
}

/// Never prints the token: a grant can end up in a log or an error report.
impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant").field("refresh_token", &"<redacted>").finish()
    }
}

/// Holds the OAuth client identity and hands out access tokens, refreshing as needed.
pub struct DriveAuth {
    http: Arc<dyn HttpClient>,
    secrets: Arc<dyn SecretStore>,
    client_id: String,
    access: Mutex<Option<AccessToken>>,
    /// Held across a refresh, so concurrent callers share one refresh instead of racing.
    refreshing: Mutex<()>,
}

/// The error text when Google completed the sign-in without the Drive permission.
pub const SCOPE_NOT_GRANTED: &str = "Google signed you in, but Fireplace was not given access to its files in Drive. Connect again and, on Google's permission screen, tick the box that lets Fireplace see and manage the Drive files it creates.";

pub const CLIENT_SECRET_HINT: &str = "Google needs the client secret for this OAuth client. In the Google Cloud console open the client (type \"Desktop app\"), copy its Client secret, paste it in Settings and save, then connect again.";

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut s = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish().into_bytes()
}

impl DriveAuth {
    pub fn new(http: Arc<dyn HttpClient>, secrets: Arc<dyn SecretStore>, client_id: impl Into<String>) -> Self {
        DriveAuth { http, secrets, client_id: client_id.into(), access: Mutex::new(None), refreshing: Mutex::new(()) }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn has_client_id(&self) -> bool {
        !self.client_id.is_empty()
    }

    /// True when a refresh token is stored. It may still turn out to be revoked.
    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.has_client_id() && matches!(self.secrets.get(SECRET_REFRESH_TOKEN), Ok(Some(t)) if !t.is_empty())
    }

    /// Google issues a secret for "Desktop app" clients and rejects a code exchange
    /// without it, so there is no point sending the user to the browser before one is set.
    pub fn require_client_secret(&self) -> Result<()> {
        match self.secrets.get(SECRET_CLIENT_SECRET)? {
            Some(s) if !s.is_empty() => Ok(()),
            _ => Err(Error::validation(format!("Enter the client secret first. {CLIENT_SECRET_HINT}"))),
        }
    }

    fn token_request(&self, mut pairs: Vec<(&str, String)>) -> Result<HttpResponse> {
        pairs.push(("client_id", self.client_id.clone()));
        // Not confidential for an installed app, but Google expects it all the same.
        if let Some(secret) = self.secrets.get(SECRET_CLIENT_SECRET)?.filter(|s| !s.is_empty()) {
            pairs.push(("client_secret", secret));
        }
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.http.execute(
            HttpRequest::new("POST", TOKEN_ENDPOINT)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Accept", "application/json")
                .body(form(&borrowed)),
        )
    }

    fn store_access(&self, json: &serde_json::Value) -> Result<String> {
        let token = json["access_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| Error::Auth("Google did not return an access token.".into()))?;
        let lifetime = json["expires_in"].as_u64().unwrap_or(3600);
        // Refresh a minute early so a token never expires mid-request.
        let expires_at = Instant::now() + Duration::from_secs(lifetime.saturating_sub(60));
        *self.access.lock().unwrap() = Some(AccessToken { value: token.to_string(), expires_at });
        Ok(token.to_string())
    }

    /// Trade the authorization code for tokens. The access token is usable right away
    /// (in memory); nothing is stored until [`save_grant`](Self::save_grant).
    pub fn begin_grant(&self, code: &str, verifier: &str, redirect_uri: &str) -> Result<Grant> {
        if !self.has_client_id() {
            return Err(Error::validation("Enter your Google OAuth Client ID first."));
        }
        self.require_client_secret()?;
        let response = self.token_request(vec![
            ("grant_type", "authorization_code".into()),
            ("code", code.to_string()),
            ("code_verifier", verifier.to_string()),
            ("redirect_uri", redirect_uri.to_string()),
        ])?;
        if !response.is_success() {
            return Err(token_error(&response, false));
        }
        let json = response.json()?;
        let refresh = json["refresh_token"].as_str().filter(|t| !t.is_empty());
        // Google's consent screen lets the user untick the permission. Without it every
        // Drive call would fail later, so say so now, before anything else about the
        // answer is judged. (A missing field means "as requested".)
        if let Some(granted) = json["scope"].as_str() {
            if !granted.split_whitespace().any(|s| s == DRIVE_FILE_SCOPE) {
                // Whatever was issued is of no use: take it back.
                *self.access.lock().unwrap() = None;
                if let Some(token) = refresh.or_else(|| json["access_token"].as_str().filter(|t| !t.is_empty())) {
                    self.revoke(token);
                }
                return Err(Error::Auth(SCOPE_NOT_GRANTED.into()));
            }
        }
        let grant = Grant {
            refresh_token: refresh
                .ok_or_else(|| {
                    Error::Auth("Google did not return a refresh token. Remove Fireplace's access at myaccount.google.com/permissions and connect again.".into())
                })?
                .to_string(),
        };
        self.store_access(&json)?;
        Ok(grant)
    }

    /// Make a verified sign-in permanent.
    pub fn save_grant(&self, grant: Grant) -> Result<()> {
        self.secrets.set(SECRET_REFRESH_TOKEN, &grant.refresh_token)
    }

    /// Throw away a sign-in that did not work out: forget its access token and ask
    /// Google to revoke it (best effort). Nothing was stored, so nothing is deleted.
    pub fn abandon_grant(&self, grant: Grant) {
        *self.access.lock().unwrap() = None;
        self.revoke(&grant.refresh_token);
    }

    /// [`begin_grant`](Self::begin_grant) and [`save_grant`](Self::save_grant) in one step.
    #[cfg(test)]
    pub fn exchange_code(&self, code: &str, verifier: &str, redirect_uri: &str) -> Result<()> {
        let grant = self.begin_grant(code, verifier, redirect_uri)?;
        self.save_grant(grant)
    }

    fn cached(&self, rejected: Option<&str>) -> Option<String> {
        self.access
            .lock()
            .unwrap()
            .as_ref()
            .filter(|t| Instant::now() < t.expires_at && Some(t.value.as_str()) != rejected)
            .map(|t| t.value.clone())
    }

    /// A valid access token, refreshed if missing, expired or `force_refresh` is set.
    pub fn access_token(&self, force_refresh: bool) -> Result<String> {
        self.obtain(force_refresh, None)
    }

    /// A token to retry with after the server answered 401 to `rejected`. If another
    /// thread has already replaced that token, its replacement is used instead of
    /// refreshing a second time.
    pub fn access_token_after_rejection(&self, rejected: &str) -> Result<String> {
        self.obtain(false, Some(rejected))
    }

    fn obtain(&self, force: bool, rejected: Option<&str>) -> Result<String> {
        if !force {
            if let Some(token) = self.cached(rejected) {
                return Ok(token);
            }
        }
        if !self.has_client_id() {
            return Err(Error::NotConnected);
        }
        let _one_at_a_time = self.refreshing.lock().unwrap();
        // Whoever held the lock before us may have done the work already.
        if !force {
            if let Some(token) = self.cached(rejected) {
                return Ok(token);
            }
        }
        let refresh = self.secrets.get(SECRET_REFRESH_TOKEN)?.filter(|t| !t.is_empty()).ok_or(Error::NotConnected)?;
        let response = self.token_request(vec![("grant_type", "refresh_token".into()), ("refresh_token", refresh.clone())])?;
        if !response.is_success() {
            *self.access.lock().unwrap() = None;
            return Err(token_error(&response, true));
        }
        let json = response.json()?;
        // Google may hand back a new refresh token; the old one can stop working, so keep the new one.
        if let Some(rotated) = json["refresh_token"].as_str().filter(|t| !t.is_empty() && *t != refresh) {
            self.secrets.set(SECRET_REFRESH_TOKEN, rotated)?;
        }
        self.store_access(&json)
    }

    fn revoke(&self, token: &str) {
        let _ = self.http.execute(
            HttpRequest::new("POST", REVOKE_ENDPOINT)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(form(&[("token", token)])),
        );
    }

    /// Revoke the grant at Google (best effort) and forget the tokens locally.
    pub fn disconnect(&self) -> Result<()> {
        if let Ok(Some(refresh)) = self.secrets.get(SECRET_REFRESH_TOKEN) {
            self.revoke(&refresh);
        }
        *self.access.lock().unwrap() = None;
        self.secrets.delete(SECRET_REFRESH_TOKEN)
    }
}

fn token_error(response: &HttpResponse, refreshing: bool) -> Error {
    let json = response.json().unwrap_or(serde_json::Value::Null);
    let code = json["error"].as_str().unwrap_or("");
    let detail = json["error_description"].as_str().unwrap_or("");
    // Google being busy says nothing about the sign-in: it must not look like "reconnect".
    if response.status >= 500 || response.status == 429 || code == "temporarily_unavailable" || code == "slow_down" {
        return Error::Remote { status: response.status, message: "Google's sign-in service is temporarily unavailable. Try again in a moment.".into() };
    }
    match code {
        "invalid_grant" if refreshing => {
            Error::Auth("Google Drive access has expired or was revoked. Reconnect Google Drive in Settings.".into())
        }
        "invalid_grant" => Error::Auth("Google rejected the sign-in code. Try connecting again.".into()),
        "invalid_request" if detail.to_ascii_lowercase().contains("client_secret") => Error::Auth(CLIENT_SECRET_HINT.into()),
        "invalid_client" | "unauthorized_client" => Error::Auth(
            "Google rejected the OAuth client. Check the Client ID and client secret in Settings (the client must be of type \"Desktop app\").".into(),
        ),
        _ => Error::Auth(format!(
            "Google sign-in failed ({}){}",
            if code.is_empty() { format!("HTTP {}", response.status) } else { code.to_string() },
            if detail.is_empty() { ".".to_string() } else { format!(": {detail}") }
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_drive::FakeDrive;
    use std::io::Read;

    #[test]
    fn a_grant_never_prints_its_token() {
        let grant = Grant { refresh_token: "1//very-secret-refresh-token".into() };
        let printed = format!("{grant:?}");
        assert!(!printed.contains("very-secret"), "{printed}");
        assert!(printed.contains("redacted"));
    }

    #[test]
    fn pkce_matches_rfc_7636_appendix_b() {
        assert_eq!(
            Pkce::challenge_for("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let a = Pkce::generate();
        let b = Pkce::generate();
        assert_ne!(a.verifier, b.verifier);
        assert!((43..=128).contains(&a.verifier.len()));
        assert!(a.verifier.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        assert_eq!(a.challenge, Pkce::challenge_for(&a.verifier));
    }

    #[test]
    fn auth_url_carries_pkce_state_scope_and_loopback_redirect() {
        let url = build_auth_url("my-id.apps.googleusercontent.com", "http://127.0.0.1:53124", "CHALLENGE", "st&te");
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("accounts.google.com"));
        assert_eq!(parsed.path(), "/o/oauth2/v2/auth");
        let q: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], "my-id.apps.googleusercontent.com");
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:53124");
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["scope"], "https://www.googleapis.com/auth/drive.file");
        assert_eq!(q["code_challenge"], "CHALLENGE");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["state"], "st&te");
        assert_eq!(q["access_type"], "offline");
        assert!(!url.contains("client_secret"));
    }

    #[test]
    fn callback_requires_matching_state() {
        assert_eq!(parse_callback("GET /?code=abc%2F1&state=S1 HTTP/1.1", "S1").unwrap(), Callback::Code("abc/1".into()));
        assert_eq!(parse_callback("GET /?code=abc&state=OTHER HTTP/1.1", "S1").unwrap(), Callback::Ignore);
        assert_eq!(parse_callback("GET /?code=abc HTTP/1.1", "S1").unwrap(), Callback::Ignore);
        assert_eq!(parse_callback("GET /favicon.ico HTTP/1.1", "S1").unwrap(), Callback::Ignore);
        assert_eq!(parse_callback("POST /?code=abc&state=S1 HTTP/1.1", "S1").unwrap(), Callback::Ignore);
        assert_eq!(parse_callback("", "S1").unwrap(), Callback::Ignore);
        assert!(matches!(parse_callback("GET /?error=access_denied&state=S1 HTTP/1.1", "S1"), Err(Error::Auth(_))));
        // An error with the wrong state is ignored too, so a stray request cannot abort the flow.
        assert_eq!(parse_callback("GET /?error=access_denied&state=X HTTP/1.1", "S1").unwrap(), Callback::Ignore);
    }

    fn browser_get(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(s, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn loopback_server_returns_the_code_and_ignores_strays() {
        let server = LoopbackServer::bind().unwrap();
        assert!(server.redirect_uri().starts_with("http://127.0.0.1:"));
        let port = server.port();
        let browser = std::thread::spawn(move || {
            let stray = browser_get(port, "/favicon.ico");
            let forged = browser_get(port, "/?code=evil&state=wrong");
            let real = browser_get(port, "/?code=4%2Fgood&state=expected");
            (stray, forged, real)
        });
        let code = server.wait_for_code("expected", Duration::from_secs(20), &AtomicBool::new(false)).unwrap();
        assert_eq!(code, "4/good");
        let (stray, forged, real) = browser.join().unwrap();
        assert!(stray.starts_with("HTTP/1.1 404"));
        assert!(forged.starts_with("HTTP/1.1 404"));
        // The page must not claim success: the code has only arrived, nothing is verified yet.
        assert!(real.starts_with("HTTP/1.1 200") && real.contains("Sign-in received") && !real.contains("Google Drive connected"));
    }

    #[test]
    fn loopback_server_times_out_and_cancels() {
        let server = LoopbackServer::bind().unwrap();
        let err = server.wait_for_code("s", Duration::from_millis(250), &AtomicBool::new(false));
        assert!(matches!(err, Err(Error::Auth(m)) if m.contains("Timed out")));
        let err = server.wait_for_code("s", Duration::from_secs(30), &AtomicBool::new(true));
        assert!(matches!(err, Err(Error::Auth(m)) if m.contains("cancelled")));
    }

    #[test]
    fn an_idle_browser_connection_does_not_stall_the_redirect_or_cancel() {
        let server = LoopbackServer::bind().unwrap();
        let port = server.port();
        // Browsers preconnect: sockets that are opened and then say nothing.
        let idle: Vec<TcpStream> = (0..3).map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap()).collect();
        let browser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            browser_get(port, "/?code=real&state=expected")
        });
        let started = Instant::now();
        let code = server.wait_for_code("expected", Duration::from_secs(20), &AtomicBool::new(false)).unwrap();
        assert_eq!(code, "real");
        assert!(started.elapsed() < Duration::from_secs(2), "the idle sockets held things up: {:?}", started.elapsed());
        assert!(browser.join().unwrap().starts_with("HTTP/1.1 200"));

        // Cancel is noticed promptly even with silent sockets still open.
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let more: Vec<TcpStream> = (0..2).map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap()).collect();
        let started = Instant::now();
        let err = server.wait_for_code("expected", Duration::from_secs(20), &cancel);
        assert!(matches!(err, Err(Error::Auth(m)) if m.contains("cancelled")));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        canceller.join().unwrap();
        drop((idle, more));
    }

    const REDIRECT: &str = "http://127.0.0.1:5000";

    fn secrets_with_client_secret() -> Arc<MemorySecretStore> {
        let secrets = Arc::new(MemorySecretStore::default());
        secrets.set(SECRET_CLIENT_SECRET, crate::fake_drive::CLIENT_SECRET).unwrap();
        secrets
    }

    fn auth(fake: &Arc<FakeDrive>, secrets: &Arc<MemorySecretStore>) -> DriveAuth {
        DriveAuth::new(fake.clone(), secrets.clone(), crate::fake_drive::CLIENT_ID)
    }

    /// The browser step: the fake issues a code bound to the redirect URI and challenge.
    fn approve(fake: &FakeDrive, verifier: &str) -> String {
        fake.authorize(REDIRECT, &Pkce::challenge_for(verifier))
    }

    #[test]
    fn code_exchange_sends_pkce_and_stores_only_the_refresh_token() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        let a = auth(&fake, &secrets);
        assert!(!a.is_connected());
        assert!(matches!(a.access_token(false), Err(Error::NotConnected)));

        let code = approve(&fake, "the-verifier");
        a.exchange_code(&code, "the-verifier", REDIRECT).unwrap();
        let sent = fake.last_token_form();
        assert_eq!(sent["grant_type"], "authorization_code");
        assert_eq!(sent["code"], code);
        assert_eq!(sent["code_verifier"], "the-verifier");
        assert_eq!(sent["redirect_uri"], REDIRECT);
        assert_eq!(sent["client_id"], "client-123");
        assert_eq!(sent["client_secret"], "shh");

        assert!(a.is_connected());
        assert_eq!(secrets.get(SECRET_REFRESH_TOKEN).unwrap().as_deref(), Some("refresh-1"));
        // The access token from the exchange is reused without another round trip.
        let calls = fake.token_calls();
        assert_eq!(a.access_token(false).unwrap(), a.access_token(false).unwrap());
        assert_eq!(fake.token_calls(), calls);
    }

    #[test]
    fn the_token_endpoint_checks_verifier_redirect_and_single_use() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        let a = auth(&fake, &secrets);

        let code = approve(&fake, "right-verifier");
        assert!(matches!(a.exchange_code(&code, "wrong-verifier", REDIRECT), Err(Error::Auth(_))));
        let code = approve(&fake, "v");
        let err = a.exchange_code(&code, "v", "http://127.0.0.1:6000");
        assert!(matches!(&err, Err(Error::Auth(m)) if m.contains("redirect_uri_mismatch")), "{err:?}");
        let code = approve(&fake, "v");
        a.exchange_code(&code, "v", REDIRECT).unwrap();
        assert!(matches!(a.exchange_code(&code, "v", REDIRECT), Err(Error::Auth(_))), "a code works once");
        assert!(matches!(a.exchange_code("never-issued", "v", REDIRECT), Err(Error::Auth(_))));

        // A different OAuth client is turned away whatever else it sends.
        let other = DriveAuth::new(fake.clone(), secrets.clone(), "someone-else");
        let code = approve(&fake, "v");
        let err = other.exchange_code(&code, "v", REDIRECT);
        assert!(matches!(&err, Err(Error::Auth(m)) if m.contains("Client ID")), "{err:?}");
    }

    #[test]
    fn sign_in_needs_the_client_secret_and_says_how_to_fix_it() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = Arc::new(MemorySecretStore::default());
        let a = auth(&fake, &secrets);
        // Refused before anything is sent (and so before the browser would be opened).
        let err = a.require_client_secret();
        assert!(matches!(&err, Err(Error::Validation(m)) if m.contains("client secret")), "{err:?}");
        let code = approve(&fake, "v");
        assert!(matches!(a.exchange_code(&code, "v", REDIRECT), Err(Error::Validation(_))));
        assert_eq!(fake.token_calls(), 0);

        // A stored sign-in whose secret went missing: Google's "client_secret is missing" gets the same hint.
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        let err = a.access_token(false);
        assert!(matches!(&err, Err(Error::Auth(m)) if m == CLIENT_SECRET_HINT), "{err:?}");

        // The wrong secret is an OAuth client problem.
        secrets.set(SECRET_CLIENT_SECRET, "not-it").unwrap();
        let err = a.access_token(false);
        assert!(matches!(&err, Err(Error::Auth(m)) if m.contains("client secret")), "{err:?}");
    }

    #[test]
    fn a_grant_is_not_stored_until_it_is_saved_and_can_be_abandoned() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        let a = auth(&fake, &secrets);
        let grant = a.begin_grant(&approve(&fake, "v"), "v", REDIRECT).unwrap();
        assert!(!a.is_connected(), "nothing is stored yet");
        assert!(a.access_token(false).is_ok(), "but the fresh access token can be used to verify the sign-in");
        a.abandon_grant(grant);
        assert!(!a.is_connected());
        assert_eq!(secrets.get(SECRET_REFRESH_TOKEN).unwrap(), None);
        assert!(matches!(a.access_token(false), Err(Error::NotConnected)));
        assert_eq!(fake.revoked_tokens(), vec!["refresh-1".to_string()], "the unused grant is revoked at Google");

        let grant = a.begin_grant(&approve(&fake, "v"), "v", REDIRECT).unwrap();
        a.save_grant(grant).unwrap();
        assert!(a.is_connected());
    }

    #[test]
    fn a_sign_in_without_the_drive_permission_is_refused() {
        let fake = Arc::new(FakeDrive::new());
        // The user unticked the Drive box on Google's consent screen.
        fake.grant_scope("openid");
        let secrets = secrets_with_client_secret();
        let a = auth(&fake, &secrets);
        let err = a.begin_grant(&approve(&fake, "v"), "v", REDIRECT);
        assert!(matches!(&err, Err(Error::Auth(m)) if m.contains("tick the box")), "{err:?}");
        assert!(!a.is_connected());
        assert!(matches!(a.access_token(false), Err(Error::NotConnected)), "no access token is kept either");
        assert_eq!(fake.revoked_tokens().len(), 1);

        // Google also left out the refresh token: the missing permission is still the
        // thing to tell the user, and the access token that was issued is revoked.
        fake.omit_refresh_token(true);
        let err = a.begin_grant(&approve(&fake, "v"), "v", REDIRECT);
        assert!(matches!(&err, Err(Error::Auth(m)) if m == SCOPE_NOT_GRANTED), "{err:?}");
        let revoked = fake.revoked_tokens();
        assert!(revoked.len() == 2 && revoked[1].starts_with("access-"), "{revoked:?}");
    }

    #[test]
    fn refresh_happens_on_demand_and_revocation_is_reported() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        let a = auth(&fake, &secrets);

        let first = a.access_token(false).unwrap();
        assert_eq!(fake.last_token_form()["grant_type"], "refresh_token");
        assert_eq!(fake.last_token_form()["refresh_token"], "refresh-1");
        assert_eq!(a.access_token(false).unwrap(), first, "cached");
        let second = a.access_token(true).unwrap();
        assert_ne!(first, second, "forced refresh mints a new token");

        fake.revoke_grant();
        let err = a.access_token(true);
        assert!(matches!(&err, Err(Error::Auth(m)) if m.contains("Reconnect")), "{err:?}");
        // The refresh token is kept so the UI can still say "reconnect" rather than "set up".
        assert!(a.is_connected());
    }

    #[test]
    fn a_rotated_refresh_token_is_kept() {
        let fake = Arc::new(FakeDrive::new());
        fake.rotate_refresh_tokens(true);
        let secrets = secrets_with_client_secret();
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        let a = auth(&fake, &secrets);
        a.access_token(false).unwrap();
        assert_eq!(secrets.get(SECRET_REFRESH_TOKEN).unwrap().as_deref(), Some("refresh-2"));
        // The fake has retired refresh-1, so this only works if the new one was stored.
        a.access_token(true).unwrap();
        assert_eq!(fake.last_token_form()["refresh_token"], "refresh-2");
        assert_eq!(secrets.get(SECRET_REFRESH_TOKEN).unwrap().as_deref(), Some("refresh-3"));
    }

    #[test]
    fn concurrent_callers_share_one_refresh() {
        let fake = Arc::new(FakeDrive::new());
        // With rotation on, a second racing refresh would present a retired token and fail.
        fake.rotate_refresh_tokens(true);
        let secrets = secrets_with_client_secret();
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        let a = Arc::new(auth(&fake, &secrets));
        let stale = a.access_token(false).unwrap();
        let calls = fake.token_calls();
        fake.expire_access_tokens();

        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (a, stale) = (a.clone(), stale.clone());
                std::thread::spawn(move || a.access_token_after_rejection(&stale).unwrap())
            })
            .collect();
        let tokens: Vec<String> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(fake.token_calls(), calls + 1, "eight rejected callers, one refresh");
        assert!(tokens.iter().all(|t| t == &tokens[0] && t != &stale));
    }

    #[test]
    fn offline_refresh_is_a_network_error_not_an_auth_error() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        fake.set_offline(true);
        assert!(matches!(auth(&fake, &secrets).access_token(false), Err(Error::Network(_))));
    }

    #[test]
    fn a_busy_token_endpoint_is_temporary_not_a_reason_to_reconnect() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        let a = auth(&fake, &secrets);
        for (status, body) in [
            (429, serde_json::json!({ "error": "rate_limit_exceeded" })),
            (503, serde_json::json!({ "error": "backend_error" })),
            (400, serde_json::json!({ "error": "temporarily_unavailable" })),
            (502, serde_json::Value::Null),
        ] {
            fake.fail_with("POST", "oauth2.googleapis.com/token", status, 1, body);
            let err = a.access_token(true);
            assert!(matches!(&err, Err(Error::Remote { .. })), "HTTP {status}: {err:?}");
        }
        assert!(a.access_token(true).is_ok(), "and the sign-in still works afterwards");
    }

    #[test]
    fn disconnect_revokes_and_forgets() {
        let fake = Arc::new(FakeDrive::new());
        let secrets = secrets_with_client_secret();
        let a = auth(&fake, &secrets);
        a.exchange_code(&approve(&fake, "v"), "v", REDIRECT).unwrap();
        a.disconnect().unwrap();
        assert_eq!(fake.revoked_tokens(), vec!["refresh-1".to_string()]);
        assert!(!a.is_connected());
        assert!(matches!(a.access_token(false), Err(Error::NotConnected)));
    }

    #[test]
    fn missing_refresh_token_in_exchange_is_explained() {
        let fake = Arc::new(FakeDrive::new());
        fake.omit_refresh_token(true);
        let secrets = secrets_with_client_secret();
        let err = auth(&fake, &secrets).exchange_code(&approve(&fake, "v"), "v", REDIRECT);
        assert!(matches!(err, Err(Error::Auth(m)) if m.contains("refresh token")));
    }
}
