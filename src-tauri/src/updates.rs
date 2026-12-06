//! Updates: look for a newer Fireplace on GitHub, download it in the background, and
//! install it only when the user says so and nothing would be cut short.
//!
//! Everything runs here, in Rust. The web view gets no updater permission: it calls the
//! app's own commands (`get_update_status`, `check_for_updates`, `install_update`, ...),
//! like everything else it does.
//!
//! Releases are published to the public `yotam1001/fireplace-releases` repository. The
//! endpoint is its `latest.json`; every installer is signed, and the updater checks the
//! signature against the public key built into the app (`plugins.updater.pubkey`) before
//! anything is installed. `requireSignedVersion` also binds that signature to the version
//! the manifest announces, so a doctored manifest cannot pass an older release off as new.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};
use url::Url;

use crate::app::{AppCtx, AppHooks};

pub const UPDATE_EVENT: &str = "update-changed";

/// The first check waits until start-up has settled.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(8);
/// Then one every six hours while the app runs.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// How often the scheduler looks at the clock and at "update when I'm done".
const TICK: Duration = Duration::from_secs(3);
/// For the manifest and the installer download together.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Progress is sent to the interface at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

/// Points a copy of the app at a local test manifest. Honoured only together with
/// `FIREPLACE_DATA_DIR` (a trial copy with its own data), and only for
/// `http://127.0.0.1:<port>/...`. The signature is still checked against the real public key.
pub const ENDPOINT_OVERRIDE_VAR: &str = "FIREPLACE_UPDATE_ENDPOINT";

/// The test endpoint, if one was asked for and it is acceptable.
pub fn endpoint_override(data_dir_overridden: bool, value: Option<&str>) -> Option<Url> {
    if !data_dir_overridden {
        return None;
    }
    let url = Url::parse(value?.trim()).ok()?;
    let loopback = url.scheme() == "http" && url.host_str() == Some("127.0.0.1") && url.port().is_some();
    (loopback && url.username().is_empty() && url.password().is_none()).then_some(url)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    /// Nothing downloaded (no update, or the download failed).
    #[default]
    None,
    Downloading,
    /// Downloaded and its signature verified: ready to install.
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    pub version: String,
    /// The release notes, as written in the release.
    pub notes: String,
    /// ISO time the release was published, if the manifest says.
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current_version: String,
    pub checking: bool,
    /// ISO time of the last check that reached the end (successfully or not).
    pub last_checked: Option<String>,
    /// Why the last check or download failed, in a few words. Shown only in Settings.
    pub error: Option<String>,
    pub available: Option<AvailableUpdate>,
    pub download: DownloadState,
    pub downloaded: u64,
    /// 0 when the size is not known.
    pub total: u64,
    /// The user chose "Update when I'm done": install as soon as nothing is in the way.
    pub install_when_idle: bool,
    /// What installing right now would cut short (a running game, a backup...).
    pub blocked_by: Option<String>,
    /// A local test endpoint is in use instead of GitHub.
    pub test_endpoint: bool,
}

#[derive(Default)]
struct Inner {
    checking: bool,
    last_checked: Option<String>,
    error: Option<String>,
    available: Option<AvailableUpdate>,
    download: DownloadState,
    downloaded: u64,
    total: u64,
    install_when_idle: bool,
    /// When a scheduled check last started.
    last_attempt: Option<Instant>,
}

pub struct Updates {
    app: AppHandle,
    ctx: Arc<AppCtx>,
    endpoint: Option<Url>,
    inner: Mutex<Inner>,
    /// A newer version that was found but not downloaded yet: it is downloaded only when the
    /// user asks (`download`).
    found: Mutex<Option<Update>>,
    /// The verified installer, kept in memory until it is installed.
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    /// A check (and the download that may follow) is under way.
    working: AtomicBool,
    log_file: PathBuf,
}

impl Updates {
    pub fn new(app: AppHandle, ctx: Arc<AppCtx>, endpoint: Option<Url>) -> Arc<Self> {
        let log_file = ctx.data_dir().join("updates.log");
        let updates = Arc::new(Updates { app, ctx, endpoint, inner: Mutex::default(), found: Mutex::new(None), ready: Mutex::new(None), working: AtomicBool::new(false), log_file });
        if let Some(url) = &updates.endpoint {
            updates.log(&format!("using the test update endpoint {url}"));
        }
        updates
    }

    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    pub fn status(&self) -> UpdateStatus {
        let blocked_by = self.ctx.update_blocker();
        let inner = self.inner.lock().unwrap();
        UpdateStatus {
            current_version: self.current_version(),
            checking: inner.checking,
            last_checked: inner.last_checked.clone(),
            error: inner.error.clone(),
            available: inner.available.clone(),
            download: inner.download,
            downloaded: inner.downloaded,
            total: inner.total,
            install_when_idle: inner.install_when_idle,
            blocked_by,
            test_endpoint: self.endpoint.is_some(),
        }
    }

    fn emit(&self) {
        let _ = self.app.emit(UPDATE_EVENT, self.status());
    }

    /// Failures are quiet: they go to `updates.log` in the data folder (and stderr), and a
    /// short reason is kept for Settings. Nothing is shown anywhere else.
    fn log(&self, line: &str) {
        eprintln!("[updates] {line}");
        // Keep the log small: start afresh past 256 KB.
        if fs::metadata(&self.log_file).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = fs::rename(&self.log_file, self.log_file.with_extension("log.old"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.log_file) {
            let _ = writeln!(file, "{} {line}", Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
    }

    /// Checks at start and every few hours (when the setting is on), and carries out
    /// "update when I'm done" once nothing is in the way.
    pub fn spawn_scheduler(self: &Arc<Self>) {
        let updates = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(FIRST_CHECK_DELAY);
            loop {
                let due = {
                    let inner = updates.inner.lock().unwrap();
                    inner.last_attempt.is_none_or(|at| at.elapsed() >= CHECK_INTERVAL)
                };
                if due && updates.ctx_settings_allow_check() {
                    updates.inner.lock().unwrap().last_attempt = Some(Instant::now());
                    let for_check = Arc::clone(&updates);
                    tauri::async_runtime::block_on(async move { for_check.check().await });
                }
                // With the window open the app comes back by itself after the update;
                // while it waits in the tray (closed), it is left closed.
                updates.install_if_waiting(!updates.ctx.closing());
                std::thread::sleep(TICK);
            }
        });
    }

    fn ctx_settings_allow_check(&self) -> bool {
        self.ctx.snapshot_settings().auto_update_check
    }

    /// Ask the endpoint for a newer version and remember it. Nothing is downloaded: the user
    /// starts that (`download`). Never installs anything.
    pub async fn check(self: Arc<Self>) -> UpdateStatus {
        if self.working.swap(true, Ordering::SeqCst) {
            return self.status();
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.checking = true;
        }
        self.emit();
        let outcome = self.check_only().await;
        {
            let mut inner = self.inner.lock().unwrap();
            inner.checking = false;
            inner.last_checked = Some(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
            inner.error = outcome.err();
        }
        self.working.store(false, Ordering::SeqCst);
        self.emit();
        self.status()
    }

    /// Download and verify the update that was found, when the user asks for it. Returns once
    /// that is done (or failed). Never installs anything.
    pub async fn download(self: Arc<Self>) -> UpdateStatus {
        if self.working.swap(true, Ordering::SeqCst) {
            return self.status();
        }
        let outcome = self.download_found().await;
        if let Err(why) = outcome {
            self.inner.lock().unwrap().error = Some(why);
        }
        self.working.store(false, Ordering::SeqCst);
        self.emit();
        self.status()
    }

    async fn check_only(&self) -> Result<(), String> {
        let mut builder = self.app.updater_builder().timeout(REQUEST_TIMEOUT);
        if let Some(url) = &self.endpoint {
            builder = builder.endpoints(vec![url.clone()]).map_err(|e| self.failed("check", &e))?;
        }
        let updater = builder.build().map_err(|e| self.failed("check", &e))?;
        let update = match updater.check().await {
            Ok(Some(update)) => update,
            Ok(None) => {
                // Up to date. Anything found earlier has been withdrawn, or was installed.
                self.ready.lock().unwrap().take();
                self.found.lock().unwrap().take();
                let mut inner = self.inner.lock().unwrap();
                inner.available = None;
                inner.download = DownloadState::None;
                inner.install_when_idle = false;
                drop(inner);
                self.log(&format!("up to date ({})", self.current_version()));
                return Ok(());
            }
            Err(e) => return Err(self.failed("check", &e)),
        };
        // Already downloaded and verified: nothing more to do.
        if self.ready.lock().unwrap().as_ref().is_some_and(|(ready, _)| ready.version == update.version) {
            return Ok(());
        }
        let available = AvailableUpdate {
            version: update.version.clone(),
            notes: update.body.clone().unwrap_or_default().trim().to_string(),
            date: update.raw_json.get("pub_date").and_then(|d| d.as_str()).map(str::to_string),
        };
        // Already found and waiting for the user: keep it as it is.
        if self.found.lock().unwrap().as_ref().is_some_and(|found| found.version == update.version) {
            return Ok(());
        }
        self.log(&format!("found {} (running {}), waiting for the user to download it", available.version, self.current_version()));
        {
            let mut inner = self.inner.lock().unwrap();
            inner.available = Some(available);
            inner.download = DownloadState::None;
            inner.downloaded = 0;
            inner.total = 0;
            inner.install_when_idle = false;
        }
        self.ready.lock().unwrap().take();
        *self.found.lock().unwrap() = Some(update);
        Ok(())
    }

    async fn download_found(&self) -> Result<(), String> {
        let Some(update) = self.found.lock().unwrap().clone() else {
            return Err("There is no update to download. Check for updates first.".into());
        };
        self.log(&format!("downloading {}", update.version));
        {
            let mut inner = self.inner.lock().unwrap();
            inner.error = None;
            inner.download = DownloadState::Downloading;
            inner.downloaded = 0;
            inner.total = 0;
        }
        self.emit();

        let mut last_emit: Option<Instant> = None;
        let downloaded = update
            .download(
                |chunk, total| {
                    {
                        let mut inner = self.inner.lock().unwrap();
                        inner.downloaded += chunk as u64;
                        inner.total = total.unwrap_or(0);
                    }
                    if last_emit.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
                        last_emit = Some(Instant::now());
                        self.emit();
                    }
                },
                || {},
            )
            .await;
        // `download` checks the signature against the built-in public key before
        // handing the bytes back; anything that does not verify never gets this far.
        match downloaded {
            Ok(bytes) => {
                self.log(&format!("downloaded {} ({} bytes), signature verified", update.version, bytes.len()));
                self.found.lock().unwrap().take();
                *self.ready.lock().unwrap() = Some((update, bytes));
                self.inner.lock().unwrap().download = DownloadState::Ready;
                Ok(())
            }
            Err(e) => {
                // The update stays found, so the user can try the download again.
                let mut inner = self.inner.lock().unwrap();
                inner.download = DownloadState::None;
                inner.downloaded = 0;
                inner.total = 0;
                inner.install_when_idle = false;
                drop(inner);
                Err(self.failed("download", &e))
            }
        }
    }

    /// Log a failure in full and return the few words Settings shows.
    fn failed(&self, what: &str, error: &UpdaterError) -> String {
        self.log(&format!("{what} failed: {error}"));
        short_reason(error).to_string()
    }

    /// Install the downloaded update now, which ends the app; the installer then starts
    /// the new version. If something would be cut short, `when_idle` decides: wait and do
    /// it as soon as nothing is in the way, or refuse with the reason.
    pub fn install(&self, when_idle: bool) -> Result<UpdateStatus, String> {
        if self.ready.lock().unwrap().is_none() {
            return Err("The update has not finished downloading yet.".into());
        }
        match self.install_now(true) {
            Ok(()) => Ok(self.status()),
            Err(Blocked::By(why)) if when_idle => {
                self.inner.lock().unwrap().install_when_idle = true;
                self.log(&format!("will install when idle (now: {why})"));
                self.emit();
                Ok(self.status())
            }
            Err(Blocked::By(why)) => Err(format!("{why} Fireplace can update once it has finished.")),
            Err(Blocked::Failed(why)) => Err(why),
        }
    }

    pub fn cancel_when_idle(&self) -> UpdateStatus {
        self.inner.lock().unwrap().install_when_idle = false;
        self.emit();
        self.status()
    }

    /// Carry out "update when I'm done" if it was asked for and nothing is in the way.
    /// `true` if the installer was started (on Windows the process has then ended).
    fn install_if_waiting(&self, restart: bool) -> bool {
        if !self.inner.lock().unwrap().install_when_idle {
            return false;
        }
        match self.install_now(restart) {
            Ok(()) => true,
            Err(Blocked::By(_)) => false,
            Err(Blocked::Failed(_)) => {
                self.inner.lock().unwrap().install_when_idle = false;
                self.emit();
                false
            }
        }
    }

    /// Hand the verified installer to Windows and exit, provided the app is idle. The app's
    /// activity lock is held from the idle check to the exit, so nothing can start between.
    fn install_now(&self, restart: bool) -> Result<(), Blocked> {
        let Some((update, bytes)) = self.ready.lock().unwrap().clone() else {
            return Err(Blocked::Failed("The update has not finished downloading yet.".into()));
        };
        let version = update.version.clone();
        let installed = self.ctx.while_idle(|| {
            self.log(&format!("installing {version} (restart afterwards: {restart})"));
            // Verifies the signature again, writes the installer to a temp file, starts it
            // in passive mode and ends this process. It only returns if that failed.
            update.restart_after_install(restart).install(&bytes)
        });
        match installed {
            Err(why) => Err(Blocked::By(why)),
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                let why = self.failed("install", &e);
                self.ready.lock().unwrap().take();
                let mut inner = self.inner.lock().unwrap();
                inner.download = DownloadState::None;
                inner.available = None;
                inner.error = Some(why.clone());
                drop(inner);
                self.emit();
                Err(Blocked::Failed(why))
            }
        }
    }
}

enum Blocked {
    /// Something is in the way right now (a running game, a backup...).
    By(String),
    /// Installing failed; the current version stays.
    Failed(String),
}

impl AppHooks for Updates {
    fn state_changed(&self) {
        // The interface shows whether "Restart to update" can go ahead now; that only
        // matters while an update is waiting.
        if self.inner.lock().unwrap().download == DownloadState::Ready {
            self.emit();
        }
    }

    fn exiting_when_idle(&self) -> bool {
        // The window was closed and the work it waited for is done: install without
        // bringing the app back, since the user had closed it.
        self.install_if_waiting(false)
    }
}

/// The few words Settings shows for a failed check, download or install.
pub fn short_reason(error: &UpdaterError) -> &'static str {
    match error {
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) => "Could not reach the update server. Fireplace will try again later.",
        UpdaterError::ReleaseNotFound | UpdaterError::Serialization(_) => {
            "No update information could be read from GitHub (it may be unreachable or limiting requests). Fireplace will try again later."
        }
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => "An update was found, but its signature did not check out, so it was not installed.",
        UpdaterError::TargetNotFound(_) | UpdaterError::TargetsNotFound(_) => "The latest release has no installer for this PC.",
        UpdaterError::Semver(_) => "The latest release has a version number Fireplace does not understand.",
        _ => "The update could not be completed. Details are in updates.log in Fireplace's data folder.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_test_endpoint_is_honoured_and_only_for_a_trial_copy() {
        let ok = "http://127.0.0.1:8123/latest.json";
        assert_eq!(endpoint_override(true, Some(ok)).map(|u| u.to_string()), Some(ok.to_string()));
        // The real app (its own data folder) never takes an override.
        assert!(endpoint_override(false, Some(ok)).is_none());
        assert!(endpoint_override(true, None).is_none());
        for refused in [
            "https://example.com/latest.json",
            "http://example.com:8123/latest.json",
            "http://localhost:8123/latest.json",
            "http://127.0.0.1/latest.json",
            "http://user:pw@127.0.0.1:8123/latest.json",
            "http://127.0.0.2:8123/latest.json",
            "file:///C:/latest.json",
            "not a url",
        ] {
            assert!(endpoint_override(true, Some(refused)).is_none(), "{refused} must be refused");
        }
    }

    #[test]
    fn failures_get_a_short_plain_reason() {
        assert!(short_reason(&UpdaterError::ReleaseNotFound).contains("GitHub"));
        assert!(short_reason(&UpdaterError::Network("offline".into())).contains("Could not reach"));
        assert!(short_reason(&UpdaterError::MissingSignedVersion).contains("signature"));
        let mismatch = UpdaterError::SignedVersionMismatch { signed: "0.1.1".into(), announced: "9.9.9".into() };
        assert!(short_reason(&mismatch).contains("not installed"));
        assert!(short_reason(&UpdaterError::TargetsNotFound(vec!["windows-x86_64".into()])).contains("no installer"));
    }
}
