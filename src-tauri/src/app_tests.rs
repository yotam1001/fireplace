//! Tests of the app's own state handling: who may do what while a game is running or
//! busy, what happens with no destination, and how the Google sign-in state is kept.
//! No window is involved; Google is the in-memory `FakeDrive`.

use super::*;
use fireplace_core::fake_drive::{FakeDrive, CLIENT_ID, CLIENT_SECRET};
use fireplace_core::oauth::MemorySecretStore;

const REDIRECT: &str = "http://127.0.0.1:5000";

struct Rig {
    tmp: tempfile::TempDir,
    ctx: Arc<AppCtx>,
    fake: Arc<FakeDrive>,
    http: Arc<dyn HttpClient>,
    secrets: Arc<MemorySecretStore>,
    known: KnownDirs,
    saves: PathBuf,
    dest: PathBuf,
    id: String,
}

/// Sits between the app and the fake Google, and notes whether the game was held
/// (busy) at the moment each upload chunk was sent.
struct UploadProbe {
    inner: Arc<FakeDrive>,
    ctx: OnceLock<Weak<AppCtx>>,
    busy_during_upload: Mutex<Vec<bool>>,
    /// Try to start this game from inside the upload, to prove it is possible.
    launch: Mutex<Option<String>>,
    launched: Mutex<Vec<bool>>,
    /// What state reported as uploading, and how often the app had decided to exit,
    /// at the moment each chunk was sent.
    uploading_during_upload: Mutex<Vec<Vec<String>>>,
    exits_during_upload: Mutex<Vec<usize>>,
}

fn upload_probe(fake: &Arc<FakeDrive>) -> Arc<UploadProbe> {
    Arc::new(UploadProbe {
        inner: fake.clone(),
        ctx: OnceLock::new(),
        busy_during_upload: Mutex::new(Vec::new()),
        launch: Mutex::new(None),
        launched: Mutex::new(Vec::new()),
        uploading_during_upload: Mutex::new(Vec::new()),
        exits_during_upload: Mutex::new(Vec::new()),
    })
}

impl HttpClient for UploadProbe {
    fn execute(&self, request: fireplace_core::http::HttpRequest) -> Result<fireplace_core::http::HttpResponse> {
        if request.method == "PUT" && request.url.contains("upload_id=") {
            if let Some(ctx) = self.ctx.get().and_then(Weak::upgrade) {
                let state = ctx.snapshot();
                self.busy_during_upload.lock().unwrap().push(!state.busy.is_empty());
                self.uploading_during_upload.lock().unwrap().push(state.uploading);
                self.exits_during_upload.lock().unwrap().push(ctx.would_exit.load(Ordering::SeqCst));
                if let Some(id) = self.launch.lock().unwrap().take() {
                    self.launched.lock().unwrap().push(ctx.launch_game(&id).is_ok());
                }
            }
        }
        self.inner.execute(request)
    }
}

/// An app with one game whose "executable" is a copy of cmd.exe, so it can really be
/// started. `args` decides how long it runs.
fn rig(args: &str) -> Rig {
    let fake = Arc::new(FakeDrive::new());
    rig_with(args, fake.clone(), fake)
}

fn rig_with(args: &str, fake: Arc<FakeDrive>, http: Arc<dyn HttpClient>) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let saves = home.join("AppData").join("Roaming").join("Studio").join("Test Game");
    fs::create_dir_all(&saves).unwrap();
    fs::write(saves.join("slot1.sav"), b"level 1").unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let game_dir = tmp.path().join("games").join("Test Game");
    fs::create_dir_all(&game_dir).unwrap();
    let exe = game_dir.join("game.exe");
    fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();

    let text = |p: &Path| p.to_string_lossy().into_owned();
    let known = KnownDirs {
        user_profile: Some(text(&home)),
        app_data: Some(text(&home.join("AppData").join("Roaming"))),
        local_app_data: Some(text(&home.join("AppData").join("Local"))),
        documents: Some(text(&home.join("Documents"))),
        system_root: std::env::var("SystemRoot").ok(),
        ..Default::default()
    };
    let secrets = Arc::new(MemorySecretStore::default());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known.clone(), http.clone(), secrets.clone()));
    // These tests are about backups; no artwork lookups should reach the fake Google.
    ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
    let game = ctx
        .add_game(&GameInput {
            name: "Test Game".into(),
            exe_path: text(&exe),
            args: Some(args.into()),
            cwd: None,
            save_folders: Some(vec![text(&saves)]),
        })
        .unwrap();
    Rig { tmp, ctx, fake, http, secrets, known, saves, dest, id: game.id }
}

impl Rig {
    fn use_local_folder(&self) {
        let patch = SettingsPatch {
            destination: Some(Destination::Local),
            local_folder: Some(self.dest.to_string_lossy().into_owned()),
            ..Default::default()
        };
        self.ctx.update_settings(&patch).unwrap();
    }

    /// Drive with a working stored sign-in.
    fn connect_drive(&self) {
        self.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
        self.secrets.set(SECRET_CLIENT_SECRET, CLIENT_SECRET).unwrap();
        self.secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        // The secrets were put in the store behind the app's back.
        self.ctx.secrets_changed();
    }

    /// A second start of the app on the same data folder (as after a crash or restart).
    fn reopen(&self) -> Arc<AppCtx> {
        Arc::new(AppCtx::new(self.tmp.path().join("data"), self.known.clone(), self.http.clone(), self.secrets.clone()))
    }

    fn data(&self, file: &str) -> PathBuf {
        self.tmp.path().join("data").join(file)
    }

    fn progress(&self) -> Vec<ProgressEvent> {
        std::mem::take(&mut *self.ctx.progress_seen.lock().unwrap())
    }

    fn game(&self) -> Game {
        self.ctx.game(&self.id).unwrap()
    }

    fn status(&self) -> Option<BackupStatus> {
        self.game().last_backup
    }

    fn save(&self, text: &str) {
        fs::write(self.saves.join("slot1.sav"), text).unwrap();
    }

    fn saved(&self) -> String {
        fs::read_to_string(self.saves.join("slot1.sav")).unwrap()
    }

    /// Flush until the queue is empty. A manual backup also starts a flush of its own
    /// in the background; whichever of the two runs, the queue ends up empty.
    fn upload_everything(&self) {
        wait_until("the queue to empty", || {
            let _ = self.ctx.flush_uploads();
            self.ctx.queue.count() == 0
        });
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn message<T: std::fmt::Debug>(result: Result<T>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn with_nothing_set_up_a_backup_is_kept_locally_and_goes_up_after_connecting() {
    let r = rig("/c exit");
    // First run: Google Drive is the destination, and nothing is connected.
    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::NotSetUp)));
    let status = r.status().unwrap();
    assert_eq!(status.state, BackupState::Queued, "waiting, not a red error: {}", status.message);
    assert!(status.message.starts_with("Waiting for Google Drive"), "{}", status.message);
    let state = r.ctx.snapshot();
    assert_eq!((state.pending_uploads, state.destination_ready), (1, false));
    assert!(!state.drive.needs_reconnect, "never having connected is not a sign-in problem");
    assert!(r.fake.log().is_empty());

    // Retrying while still not set up changes nothing and reports why.
    // (The manual backup starts a flush of its own in the background; a call that
    // overlaps it returns at once with nothing to report, so ask until one has run.)
    let mut report = r.ctx.flush_uploads().unwrap();
    wait_until("a flush to run", || {
        report = r.ctx.flush_uploads().unwrap();
        report.error.is_some()
    });
    assert_eq!((report.uploaded, report.remaining), (0, 1));
    assert!(report.error.unwrap().contains("not connected"));
    assert_eq!(r.status().unwrap().message, status.message);

    r.connect_drive();
    r.upload_everything();
    let status = r.status().unwrap();
    assert_eq!(status.state, BackupState::Ok, "no stale status once it has gone up: {}", status.message);
    assert_eq!(r.ctx.list_backups(&r.id).unwrap().backups.len(), 1);
    assert!(r.ctx.list_backups(&r.id).unwrap().backups.iter().all(|b| !b.pending));
}

#[test]
fn queued_backups_can_be_listed_restored_and_deleted_with_no_destination() {
    let r = rig("/c exit");
    r.ctx.update_settings(&SettingsPatch { destination: Some(Destination::Local), ..Default::default() }).unwrap();
    let first = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(first.queue_reason, Some(QueueReason::NotSetUp));
    assert!(first.message.starts_with("Waiting for the backup folder"), "{}", first.message);
    let first = first.backup.unwrap();
    assert!(first.pending && first.id.starts_with("pending:"));

    let list = r.ctx.list_backups(&r.id).unwrap();
    assert_eq!(list.backups, vec![first.clone()]);
    assert_eq!(list.error, None, "having no destination yet is not a failure to list");

    r.save("level 2");
    fs::write(r.saves.join("extra.sav"), b"x").unwrap();
    let restored = r.ctx.restore_backup(&r.id, &first.id, true).unwrap();
    assert_eq!(r.saved(), "level 1");
    assert!(!r.saves.join("extra.sav").exists(), "rolled back to exactly the backup");
    let safety = restored.safety_backup.unwrap();
    assert!(safety.pending, "the safety copy is queued locally too");
    assert_eq!(r.ctx.snapshot().pending_uploads, 2);

    r.ctx.delete_backup(&r.id, &safety.id).unwrap();
    r.ctx.delete_backup(&r.id, &first.id).unwrap();
    assert_eq!(r.ctx.snapshot().pending_uploads, 0);
    assert!(r.ctx.list_backups(&r.id).unwrap().backups.is_empty());
}

#[test]
fn the_automatic_backup_waits_for_a_busy_game_instead_of_being_dropped() {
    let r = rig("/c exit");
    r.use_local_folder();
    // Something else holds the game: a manual backup, a restore, a delete.
    let busy = r.ctx.begin(&r.id).unwrap();
    assert_eq!(message(r.ctx.backup(&r.id, BackupKind::Manual)), AppCtx::BUSY_MESSAGE);
    assert!(r.status().is_none(), "a refused manual backup records nothing");

    let (ctx, id) = (r.ctx.clone(), r.id.clone());
    let auto = std::thread::spawn(move || ctx.backup(&id, BackupKind::Auto));
    std::thread::sleep(Duration::from_millis(400));
    assert!(!auto.is_finished(), "the automatic backup must wait, not fail");
    assert!(r.status().is_none());

    drop(busy);
    let out = auto.join().unwrap().unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert_eq!(r.status().unwrap().state, BackupState::Ok);
    assert!(r.ctx.snapshot().busy.is_empty());
}

#[test]
fn running_and_busy_exclude_each_other() {
    // Runs for about two seconds.
    let r = rig("/c ping -n 3 127.0.0.1 >nul");
    r.use_local_folder();
    let backup = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();

    // Busy: no launch, no removal.
    let busy = r.ctx.begin(&r.id).unwrap();
    assert!(message(r.ctx.launch_game(&r.id)).contains("backup or restore is running"));
    assert!(message(r.ctx.remove_game(&r.id)).contains("backup or restore is running"));
    assert!(r.ctx.snapshot().running.is_empty(), "a refused launch leaves no trace");
    drop(busy);

    // Eight clicks at once start the game once.
    let attempts: Vec<_> = (0..8)
        .map(|_| {
            let (ctx, id) = (r.ctx.clone(), r.id.clone());
            std::thread::spawn(move || ctx.launch_game(&id).is_ok())
        })
        .collect();
    let started = attempts.into_iter().map(|t| t.join().unwrap()).filter(|ok| *ok).count();
    assert_eq!(started, 1);
    assert_eq!(r.ctx.snapshot().running, vec![r.id.clone()]);

    // Running: no restore, no manual backup, no removal, no second launch.
    r.save("progress made while playing");
    let before = r.status();
    assert!(message(r.ctx.backup(&r.id, BackupKind::Manual)).contains("Close the game before backing up"));
    assert_eq!(r.status(), before, "a refused backup leaves the status alone");
    let since = r.ctx.snapshot().running_since;
    assert!(DateTime::parse_from_rfc3339(&since[&r.id]).is_ok() && since.len() == 1, "{since:?}");
    assert!(r.data("sessions.json").is_file(), "the session is on disk while the game runs");
    assert!(message(r.ctx.restore_backup(&r.id, &backup.id, true)).contains("Close the game"));
    assert!(r.ctx.snapshot().busy.is_empty(), "the refused restore did not mark the game busy");
    assert!(message(r.ctx.remove_game(&r.id)).contains("Close the game"));
    assert!(message(r.ctx.launch_game(&r.id)).contains("already running"));
    assert_eq!(r.saved(), "progress made while playing");

    // When the game exits, the session is recorded and the saves are backed up by themselves.
    wait_until("the game to exit", || r.ctx.snapshot().running.is_empty());
    wait_until("the automatic backup", || r.ctx.list_backups(&r.id).unwrap().backups.len() == 2);
    wait_until("the game to be free again", || r.ctx.snapshot().busy.is_empty());
    assert_eq!(r.status().unwrap().state, BackupState::Ok);
    assert!(r.game().last_played_at.is_some());
    assert!(r.ctx.snapshot().running_since.is_empty());
    assert!(!r.data("sessions.json").exists(), "a session that ended normally leaves nothing behind");

    // Closed and idle: restore works, and so does removal.
    r.ctx.restore_backup(&r.id, &backup.id, true).unwrap();
    assert_eq!(r.saved(), "level 1");
    r.ctx.remove_game(&r.id).unwrap();
}

#[test]
fn a_failed_launch_does_not_leave_the_game_marked_running() {
    let r = rig("/c exit");
    fs::remove_file(&r.game().exe_path).unwrap();
    assert!(message(r.ctx.launch_game(&r.id)).contains("not found"));
    assert!(r.ctx.snapshot().running.is_empty());
}

#[test]
fn an_upload_that_keeps_failing_shows_on_the_game_without_turning_into_an_error() {
    let r = rig("/c exit");
    r.connect_drive();
    r.fake.set_offline(true);
    let out = r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::Unreachable)));

    let report = r.ctx.flush_uploads().unwrap();
    assert_eq!((report.uploaded, report.remaining, report.failures.len()), (0, 1, 1));
    assert_eq!(report.failures[0].game_id.as_deref(), Some(r.id.as_str()));
    assert_eq!(r.status().unwrap().queue_reason, Some(QueueReason::Unreachable));
    let status = r.status().unwrap();
    assert_eq!(status.state, BackupState::Queued);
    assert!(status.message.contains("last attempt to send it failed"), "{}", status.message);
    // The same failure again does not churn the status.
    r.ctx.flush_uploads().unwrap();
    assert_eq!(r.status().unwrap().at, status.at);

    r.fake.set_offline(false);
    let report = r.ctx.flush_uploads().unwrap();
    assert_eq!((report.uploaded, report.remaining), (1, 0));
    assert_eq!(r.status().unwrap().state, BackupState::Ok);
}

#[test]
fn the_flush_worker_leaves_a_busy_game_alone() {
    let r = rig("/c exit");
    r.connect_drive();
    r.fake.set_offline(true);
    r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    r.fake.set_offline(false);

    let busy = r.ctx.begin(&r.id).unwrap();
    let report = r.ctx.flush_uploads().unwrap();
    assert_eq!((report.uploaded, report.skipped_busy, report.remaining), (0, 1, 1));
    assert!(r.fake.files().is_empty(), "nothing was created on Drive behind the busy game's back");
    drop(busy);
    let report = r.ctx.flush_uploads().unwrap();
    assert_eq!((report.uploaded, report.skipped_busy, report.remaining), (1, 0, 0));
    assert!(r.ctx.snapshot().busy.is_empty());
}

#[test]
fn reconnect_needed_is_set_by_a_rejected_sign_in_and_cleared_only_by_a_working_call() {
    let r = rig("/c exit");
    r.connect_drive();
    assert_eq!(r.ctx.backup(&r.id, BackupKind::Auto).unwrap().state, BackupState::Ok);
    assert!(!r.ctx.drive_status().needs_reconnect);
    let sessions = r.fake.count("POST", "uploadType=resumable");

    r.fake.revoke_grant();
    r.save("level 2");
    let out = r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    assert_eq!((out.state, out.queue_reason), (BackupState::Queued, Some(QueueReason::SignInExpired)));
    let status = r.ctx.drive_status();
    assert!(status.needs_reconnect && status.connected, "queued locally, and the user is told to reconnect");
    assert!(status.problem.unwrap().contains("Reconnect"));
    // A sign-in Google has rejected is not a usable destination.
    assert!(!r.ctx.snapshot().destination_ready);
    assert_eq!(r.status().unwrap().queue_reason, Some(QueueReason::SignInExpired));
    let report = r.ctx.flush_uploads().unwrap();
    assert!(report.needs_reconnect && report.uploaded == 0 && report.error.unwrap().contains("Reconnect"));
    assert_eq!(r.fake.count("POST", "uploadType=resumable"), sessions, "nothing is attempted against a rejected sign-in");

    // Operations that end fine without Drive having accepted anything prove nothing.
    assert_eq!(r.ctx.backup(&r.id, BackupKind::Auto).unwrap().state, BackupState::Skipped);
    assert!(r.ctx.drive_status().needs_reconnect);
    let pending = r.ctx.list_backups(&r.id).unwrap().backups.into_iter().find(|b| b.pending).unwrap();
    assert!(r.ctx.drive_status().needs_reconnect);
    r.ctx.delete_backup(&r.id, &pending.id).unwrap();
    assert!(r.ctx.drive_status().needs_reconnect, "deleting a local file says nothing about Google");

    r.fake.restore_grant();
    assert!(r.ctx.list_backups(&r.id).unwrap().error.is_none());
    assert!(!r.ctx.drive_status().needs_reconnect, "a call Drive accepted clears it");
    assert!(r.ctx.snapshot().destination_ready);
}

fn sign_in(r: &Rig) -> Result<()> {
    let verifier = "a-verifier-for-this-test";
    let code = r.fake.authorize(REDIRECT, &Pkce::challenge_for(verifier));
    r.ctx.finish_connect(&code, verifier, REDIRECT)
}

fn fresh_drive_setup(r: &Rig) {
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    r.ctx.set_drive_secret(CLIENT_SECRET).unwrap();
}

#[test]
fn a_sign_in_is_kept_only_after_drive_has_answered() {
    let r = rig("/c exit");
    fresh_drive_setup(&r);
    sign_in(&r).unwrap();
    let status = r.ctx.drive_status();
    assert!(status.connected && !status.needs_reconnect);
    assert_eq!(status.account_email, "ann@example.com");
    assert_eq!(r.secrets.get(SECRET_REFRESH_TOKEN).unwrap().as_deref(), Some("refresh-1"));
    assert_eq!(r.ctx.backup(&r.id, BackupKind::Manual).unwrap().state, BackupState::Ok);
}

#[test]
fn a_sign_in_that_cannot_use_drive_is_rolled_back_with_the_reason() {
    let r = rig("/c exit");
    fresh_drive_setup(&r);
    sign_in(&r).unwrap();

    // Reconnecting, but the Drive API has been switched off in the Cloud project.
    let disabled = serde_json::json!({ "error": { "code": 403, "message": "Google Drive API has not been used in project 1 before or it is disabled.",
        "errors": [{ "reason": "accessNotConfigured" }] } });
    r.fake.fail_with("GET", "/drive/v3/about", 403, 1, disabled);
    let error = message(sign_in(&r));
    assert!(error.contains("not enabled") && error.contains("nothing was connected"), "{error}");
    let status = r.ctx.drive_status();
    assert!(!status.connected && !status.needs_reconnect, "not connected, rather than connected-but-broken");
    assert_eq!(status.account_email, "");
    assert_eq!(r.secrets.get(SECRET_REFRESH_TOKEN).unwrap(), None, "no token is left stored");
    assert!(!r.fake.revoked_tokens().is_empty(), "and the unused grant was revoked at Google");
    assert!(r.ctx.drive.lock().unwrap().is_none());

    // The Drive permission was not ticked on the consent screen.
    r.fake.grant_scope("openid");
    let error = message(sign_in(&r));
    assert!(error.contains("tick the box"), "{error}");
    assert!(!r.ctx.drive_status().connected);

    // The network drops right after the code exchange.
    r.fake.grant_scope(fireplace_core::oauth::DRIVE_FILE_SCOPE);
    r.fake.drop_connection("GET", "/drive/v3/about", 1);
    assert!(message(sign_in(&r)).contains("nothing was connected"));
    assert!(!r.ctx.drive_status().connected);

    // With the problem fixed, connecting works.
    sign_in(&r).unwrap();
    assert!(r.ctx.drive_status().connected);

    // A failed code exchange issued nothing, so it does not disturb the working sign-in.
    assert!(r.ctx.finish_connect("not-a-code", "v", REDIRECT).is_err());
    r.fake.set_offline(true);
    assert!(sign_in(&r).is_err());
    r.fake.set_offline(false);
    assert!(r.ctx.drive_status().connected);
    assert_eq!(r.ctx.backup(&r.id, BackupKind::Manual).unwrap().state, BackupState::Ok);
}

#[test]
fn connecting_needs_a_client_secret_and_a_new_client_id_drops_the_old_one() {
    let r = rig("/c exit");
    assert!(message(r.ctx.check_ready_to_connect()).contains("Client ID"));
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    let refused = message(r.ctx.check_ready_to_connect());
    assert!(refused.contains("client secret") && refused.contains("Desktop app"), "{refused}");
    // The public entry point refuses the same way, before any browser is opened.
    assert_eq!(message(r.ctx.connect_drive()), refused);
    assert!(!r.ctx.drive_status().connecting);

    r.ctx.set_drive_secret(CLIENT_SECRET).unwrap();
    r.ctx.check_ready_to_connect().unwrap();
    sign_in(&r).unwrap();

    // The same id again changes nothing; a different one invalidates secret and sign-in.
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    assert!(r.ctx.drive_status().connected && r.ctx.drive_status().has_client_secret);
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some("another-client".into()), ..Default::default() }).unwrap();
    let status = r.ctx.drive_status();
    assert!(!status.has_client_secret, "the old client's secret must not be sent for the new client");
    assert!(!status.connected);
    assert_eq!(r.secrets.get(SECRET_CLIENT_SECRET).unwrap(), None);
    assert!(message(r.ctx.check_ready_to_connect()).contains("client secret"));
}

#[test]
fn disconnecting_forgets_the_drive_handle_and_its_folder_ids() {
    let r = rig("/c exit");
    r.connect_drive();
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert!(r.ctx.drive.lock().unwrap().is_some());
    r.ctx.disconnect_drive().unwrap();
    assert!(r.ctx.drive.lock().unwrap().is_none(), "folder ids of the old account are gone with it");
    assert!(!r.ctx.drive_status().connected);

    // Signed in again (possibly as someone else): folders are looked up afresh, not reused.
    r.secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
    r.fake.restore_grant();
    for folder in r.fake.files().iter().filter(|f| f.mime.ends_with("folder")) {
        r.fake.trash(&folder.id);
    }
    r.save("level 2");
    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    assert!(!r.fake.is_in_trash(&out.backup.unwrap().id));
}

#[test]
fn backup_folder_and_save_folders_must_stay_apart() {
    let r = rig("/c exit");
    let inside = r.saves.join("backups");
    fs::create_dir_all(&inside).unwrap();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let error = message(r.ctx.update_settings(&SettingsPatch { local_folder: Some(text(&inside)), ..Default::default() }));
    assert!(error.contains("inside the save folder") && error.contains("Test Game"), "{error}");
    assert!(r.ctx.update_settings(&SettingsPatch { local_folder: Some(text(&r.saves)), ..Default::default() }).is_err());
    assert_eq!(r.ctx.settings().local_folder, "");

    // The other way round: with a backup folder set, a save folder may not swallow it.
    r.use_local_folder();
    let around = GamePatch { save_folders: Some(vec![text(r.dest.parent().unwrap())]), ..Default::default() };
    assert!(message(r.ctx.update_game(&r.id, &around)).contains("inside the save folder"));
    let exact = GamePatch { save_folders: Some(vec![text(&r.dest)]), ..Default::default() };
    assert!(r.ctx.update_game(&r.id, &exact).is_err());
    assert_eq!(r.game().save_folders, vec![text(&r.saves)]);
}

#[test]
fn odd_path_forms_are_refused_at_the_command_boundary() {
    let r = rig("/c exit");
    let games = r.game().exe_path.rsplit_once('\\').unwrap().0.to_string();
    assert!(r.ctx.scan_folder(&games).is_ok());
    for bad in [format!(r"\\?\{games}"), format!(r"\\.\{games}"), r"\\nas\games".to_string(), "//nas/games".to_string(), "games".to_string()] {
        assert!(r.ctx.scan_folder(&bad).is_err(), "{bad}");
        assert!(r.ctx.update_settings(&SettingsPatch { local_folder: Some(bad.clone()), ..Default::default() }).is_err(), "{bad}");
        assert!(r.ctx.update_game(&r.id, &GamePatch { save_folders: Some(vec![bad.clone()]), ..Default::default() }).is_err(), "{bad}");
        assert!(r.ctx.update_game(&r.id, &GamePatch { exe_path: Some(format!(r"{bad}\x.exe")), ..Default::default() }).is_err(), "{bad}");
    }
}

fn local_time(minutes_ago: i64) -> String {
    iso(Utc::now() - chrono::Duration::minutes(minutes_ago))
}

#[test]
fn favorites_show_up_in_state() {
    let r = rig("/c exit");
    assert!(!r.ctx.snapshot().games[0].favorite);
    assert!(r.ctx.set_favorite(&r.id, true).unwrap().favorite);
    assert!(r.ctx.snapshot().games[0].favorite);
    assert!(r.ctx.set_favorite("no-such-game", true).is_err());
}

#[test]
fn a_running_game_can_be_stopped_and_its_session_still_ends_properly() {
    // Would run for about a minute, starting a child of its own as launchers do.
    let r = rig("/c start \"\" /b cmd /c \"ping -n 60 127.0.0.1 >nul\" & ping -n 60 127.0.0.1 >nul");
    r.use_local_folder();
    assert!(message(r.ctx.stop_game(&r.id)).contains("not running"));
    r.ctx.launch_game(&r.id).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    r.save("played a little");
    let started = Instant::now();
    r.ctx.stop_game(&r.id).unwrap();
    wait_until("the stopped game to be gone", || r.ctx.snapshot().running.is_empty());
    assert!(started.elapsed() < Duration::from_secs(15), "the whole process tree was ended, not waited out");
    // The normal end of a session: playtime recorded, saves backed up.
    wait_until("the exit backup", || r.status().is_some_and(|s| s.state == BackupState::Ok));
    assert!(r.game().playtime_seconds >= 1);
    assert_eq!(r.ctx.list_backups(&r.id).unwrap().backups.len(), 1);
    wait_until("everything to settle", || r.ctx.pending_work().is_none());
}

#[test]
fn progress_is_reported_for_backup_restore_and_upload() {
    let r = rig("/c exit");
    r.connect_drive();
    let first = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    let seen = r.progress();
    assert!(seen.iter().all(|p| p.game_id == r.id && p.op == "backup"), "{seen:?}");
    let stages: Vec<Stage> = seen.iter().map(|p| p.stage).collect();
    assert_eq!(stages.first(), Some(&Stage::Zipping));
    assert!(stages.contains(&Stage::Uploading));
    let last = seen.last().unwrap();
    assert!(last.stage == Stage::Uploading && last.done == last.total && last.total > 0, "{last:?}");
    assert!(seen.len() <= 12, "throttled: {} events for a tiny backup", seen.len());
    assert_eq!(serde_json::to_value(last).unwrap()["stage"], "uploading");
    assert_eq!(serde_json::to_value(&seen[0]).unwrap(), serde_json::json!({ "gameId": r.id, "op": "backup", "stage": "zipping", "done": seen[0].done, "total": seen[0].total }));

    r.save("level 2");
    r.ctx.restore_backup(&r.id, &first.id, true).unwrap();
    let seen = r.progress();
    assert!(seen.iter().all(|p| p.op == "restore"));
    let stages: Vec<Stage> = seen.iter().map(|p| p.stage).collect();
    assert!(stages.contains(&Stage::Downloading) && stages.contains(&Stage::Verifying), "{stages:?}");

    // A queued backup going up later is an "upload".
    r.fake.set_offline(true);
    r.save("level 3");
    r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    r.fake.set_offline(false);
    r.progress();
    r.ctx.flush_uploads().unwrap();
    let seen = r.progress();
    assert!(!seen.is_empty() && seen.iter().all(|p| p.op == "upload" && p.stage == Stage::Uploading && p.game_id == r.id), "{seen:?}");
}

#[test]
fn state_reports_what_is_waiting_per_game_and_warns_when_it_piles_up() {
    let r = rig("/c exit");
    let empty = r.ctx.snapshot();
    assert_eq!((empty.games[0].pending_uploads, empty.queue_bytes, empty.queue_warning.clone()), (0, 0, None));
    r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    r.save("level 2");
    r.ctx.backup(&r.id, BackupKind::Auto).unwrap();
    let state = r.ctx.snapshot();
    assert_eq!((state.pending_uploads, state.games[0].pending_uploads), (2, 2));
    assert!(state.queue_bytes > 100 && state.queue_warning.is_none());
    assert_eq!(state.games[0].last_backup.as_ref().unwrap().queue_reason, Some(QueueReason::NotSetUp));
    assert_eq!(serde_json::to_value(&state).unwrap()["games"][0]["lastBackup"]["queueReason"], "notSetUp");

    // Past the threshold with nowhere to send it: a visible warning, not silence.
    r.ctx.queue_warning_bytes.store(100, Ordering::SeqCst);
    let warning = r.ctx.snapshot().queue_warning.expect("a warning");
    assert!(warning.contains("Google Drive is not connected") && warning.contains("waiting on this PC"), "{warning}");

    // Once there is somewhere to send it, the warning goes, and so does the queue.
    r.connect_drive();
    assert_eq!(r.ctx.snapshot().queue_warning, None);
    r.upload_everything();
    let state = r.ctx.snapshot();
    assert_eq!((state.pending_uploads, state.games[0].pending_uploads, state.queue_bytes), (0, 0, 0));
}

#[test]
fn reporting_state_does_no_disk_or_credential_work() {
    struct Counting {
        inner: MemorySecretStore,
        reads: AtomicUsize,
    }
    impl SecretStore for Counting {
        fn get(&self, name: &str) -> Result<Option<String>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<()> {
            self.inner.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<()> {
            self.inner.delete(name)
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(Counting { inner: MemorySecretStore::default(), reads: AtomicUsize::new(0) });
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), Arc::new(FakeDrive::new()), secrets.clone()));
    ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    ctx.snapshot();
    let after_first = secrets.reads.load(Ordering::SeqCst);
    for _ in 0..50 {
        ctx.snapshot();
    }
    assert_eq!(secrets.reads.load(Ordering::SeqCst), after_first, "no credential lookups per state report");
    // The remembered answer is refreshed when the app itself changes a secret.
    assert!(!ctx.snapshot().drive.has_client_secret);
    ctx.set_drive_secret(CLIENT_SECRET).unwrap();
    assert!(ctx.snapshot().drive.has_client_secret);

    // The queue figures are remembered too: a zip dropped into the queue folder behind
    // the app's back is not noticed until an operation changes the queue.
    let stray = tmp.path().join("data").join("pending-uploads").join("Some Game");
    fs::create_dir_all(&stray).unwrap();
    assert_eq!(ctx.snapshot().pending_uploads, 0);
    fs::write(stray.join("20260301T120000Z_auto_aaaaaaaa.zip"), b"x").unwrap();
    assert_eq!(ctx.snapshot().pending_uploads, 0, "state is served from memory");
    ctx.queue_changed();
    assert_eq!(ctx.snapshot().pending_uploads, 1);
}

#[test]
fn the_game_is_free_to_play_while_its_backup_uploads() {
    let fake = Arc::new(FakeDrive::new());
    let probe = upload_probe(&fake);
    let r = rig_with("/c ping -n 2 127.0.0.1 >nul", fake, probe.clone());
    let _ = probe.ctx.set(Arc::downgrade(&r.ctx));
    r.connect_drive();
    // Make sure the exit backup of the game started below has nothing new to upload.
    r.ctx.update_settings(&SettingsPatch { auto_backup_on_exit: Some(false), ..Default::default() }).unwrap();
    *probe.launch.lock().unwrap() = Some(r.id.clone());

    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let busy = probe.busy_during_upload.lock().unwrap().clone();
    assert!(!busy.is_empty() && busy.iter().all(|held| !held), "the game was held during the upload: {busy:?}");
    assert_eq!(*probe.launched.lock().unwrap(), vec![true], "Play worked in the middle of the upload");
    // State says so while it lasts, and stops saying so afterwards.
    let reported = probe.uploading_during_upload.lock().unwrap().clone();
    assert!(reported.iter().all(|ids| ids == &vec![r.id.clone()]), "{reported:?}");
    assert!(r.ctx.snapshot().uploading.is_empty());
    assert_eq!(serde_json::to_value(r.ctx.snapshot()).unwrap()["uploading"], serde_json::json!([]));
    wait_until("the game to exit", || r.ctx.pending_work().is_none());

    // The same from the other side: with an upload in flight, launching is allowed,
    // the flush leaves the game alone, and a second upload waits its turn.
    let uploading = r.ctx.begin_upload(&r.id);
    assert_eq!(r.ctx.pending_work().as_deref(), Some("A backup is still being made or uploaded."));
    assert_eq!(r.ctx.snapshot().uploading, vec![r.id.clone()]);
    assert!(r.ctx.snapshot().busy.is_empty(), "uploading is not busy");
    r.save("level 2");
    let (ctx, id) = (r.ctx.clone(), r.id.clone());
    let second = std::thread::spawn(move || ctx.backup(&id, BackupKind::Auto));
    wait_until("the second backup to be zipped", || r.ctx.snapshot().pending_uploads == 1 && r.ctx.snapshot().busy.is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert!(!second.is_finished(), "its upload waits for the one in flight");
    assert_eq!(r.ctx.flush_uploads().unwrap().skipped_busy, 1);
    r.ctx.launch_game(&r.id).unwrap();
    drop(uploading);
    assert_eq!(second.join().unwrap().unwrap().state, BackupState::Ok);
    wait_until("the game to exit", || r.ctx.pending_work().is_none());
}

#[test]
fn deleting_and_restoring_keep_the_games_status_true() {
    let r = rig("/c exit");
    r.use_local_folder();
    let a = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    r.save("level 2");
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    assert!(r.status().unwrap().message.starts_with("Backed up"));

    r.ctx.delete_backup(&r.id, &b.id).unwrap();
    let status = r.status().unwrap();
    assert_eq!((status.state, status.at.as_str()), (BackupState::Ok, a.created_at.as_str()), "now describes the newest backup that is left");

    // Restoring: the status says so, and reflects the safety copy.
    r.save("level 3");
    r.ctx.restore_backup(&r.id, &a.id, true).unwrap();
    let status = r.status().unwrap();
    assert!(status.state == BackupState::Ok && status.message.starts_with("Restored a backup."), "{status:?}");

    for backup in r.ctx.list_backups(&r.id).unwrap().backups {
        r.ctx.delete_backup(&r.id, &backup.id).unwrap();
    }
    assert_eq!(r.status(), None, "no backups left, no status left over");

    // The same for backups that only exist on this PC.
    let r = rig("/c exit");
    let queued = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.save("level 2");
    let newer = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.ctx.delete_backup(&r.id, &newer.id).unwrap();
    let status = r.status().unwrap();
    assert_eq!((status.state, status.queue_reason), (BackupState::Queued, Some(QueueReason::NotSetUp)));
    r.ctx.delete_backup(&r.id, &queued.id).unwrap();
    assert_eq!(r.status(), None, "not a stale 'waiting to upload'");
    assert_eq!(r.ctx.snapshot().games[0].pending_uploads, 0);

    // A restore whose safety copy had to be queued says so and is not an error.
    let r = rig("/c exit");
    let first = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.save("level 2");
    r.ctx.restore_backup(&r.id, &first.id, true).unwrap();
    let status = r.status().unwrap();
    assert_eq!((status.state, status.queue_reason), (BackupState::Queued, Some(QueueReason::NotSetUp)));
    assert!(status.message.contains("will upload later"), "{}", status.message);
}

#[test]
fn games_cannot_share_save_folders_and_an_old_overlap_blocks_restore() {
    let r = rig("/c exit");
    r.use_local_folder();
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let other_exe = r.tmp.path().join("games").join("Other").join("other.exe");
    let overlapping = |folder: &Path| GameInput { name: "Other".into(), exe_path: text(&other_exe), save_folders: Some(vec![text(folder)]), ..Default::default() };
    for folder in [r.saves.clone(), r.saves.join("profiles"), r.saves.parent().unwrap().to_path_buf()] {
        assert!(message(r.ctx.add_game(&overlapping(&folder))).contains("overlaps the save folder"), "{}", folder.display());
    }
    let other = r.ctx.add_game(&overlapping(&r.tmp.path().join("home").join("AppData").join("Roaming").join("Elsewhere"))).unwrap();
    let onto = GamePatch { save_folders: Some(vec![text(&r.saves)]), ..Default::default() };
    assert!(message(r.ctx.update_game(&other.id, &onto)).contains("overlaps the save folder"));

    // A library from before this rule: the second game's saves sit around the first's.
    let backup = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    let file = r.data("library.json");
    let mut library: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let entry = library["games"].as_array_mut().unwrap().iter_mut().find(|g| g["id"] == other.id.as_str()).unwrap();
    entry["saveFolders"] = serde_json::json!([text(r.saves.parent().unwrap())]);
    fs::write(&file, serde_json::to_vec(&library).unwrap()).unwrap();
    let reopened = r.reopen();
    r.save("level 2");
    let refused = message(reopened.restore_backup(&r.id, &backup.id, true));
    assert!(refused.starts_with("Restore refused") && refused.contains("Other"), "{refused}");
    assert!(message(reopened.restore_backup(&other.id, "anything.zip", true)).starts_with("Restore refused"));
    assert_eq!(r.saved(), "level 2", "nothing was touched");
    assert!(reopened.snapshot().busy.is_empty());
}

#[test]
fn an_update_is_installed_only_while_nothing_would_be_cut_short() {
    let r = rig("/c ping -n 3 127.0.0.1 >nul");
    r.use_local_folder();
    assert_eq!(r.ctx.update_blocker(), None);
    assert_eq!(r.ctx.while_idle(|| 7), Ok(7), "idle: the install runs");

    // A backup or restore holding a game.
    let busy = r.ctx.begin(&r.id).unwrap();
    assert!(r.ctx.update_blocker().is_some());
    let mut ran = false;
    assert!(r.ctx.while_idle(|| ran = true).is_err());
    assert!(!ran, "refused without running the install");
    drop(busy);

    // An upload in flight.
    let uploading = r.ctx.begin_upload(&r.id);
    assert!(r.ctx.while_idle(|| ()).is_err());
    drop(uploading);

    // A restore that could not be settled holds the game, and the update with it.
    r.ctx.notify("restoreRecoveryFailed", Some(&r.id), "stuck".into());
    let why = r.ctx.while_idle(|| ()).unwrap_err();
    assert!(why.contains("restore") && why.contains("Test Game"), "{why}");
    r.ctx.notices.lock().unwrap().clear();

    // A running game, and its exit backup afterwards.
    r.ctx.launch_game(&r.id).unwrap();
    assert_eq!(r.ctx.while_idle(|| ()), Err("Test Game is still running.".to_string()));
    wait_until("the session and its backup to finish", || r.ctx.update_blocker().is_none());
    assert_eq!(r.ctx.while_idle(|| "installed"), Ok("installed"));
}

#[test]
fn closing_waits_for_running_games_and_backups() {
    let r = rig("/c ping -n 3 127.0.0.1 >nul");
    r.use_local_folder();
    assert_eq!(r.ctx.pending_work(), None);
    assert!(r.ctx.request_close(), "nothing pending: closing just exits");
    assert!(!r.ctx.close_requested.load(Ordering::SeqCst));

    // A backup under way.
    let busy = r.ctx.begin(&r.id).unwrap();
    assert!(!r.ctx.request_close(), "hide instead of exiting");
    assert!(!r.ctx.ready_to_exit());
    drop(busy);
    assert!(r.ctx.ready_to_exit(), "and exit once it is done");
    r.ctx.cancel_close();
    assert!(!r.ctx.ready_to_exit(), "unless the window was opened again");

    // A game running: stay alive until it has exited AND its exit backup is done.
    r.ctx.launch_game(&r.id).unwrap();
    assert_eq!(r.ctx.pending_work().as_deref(), Some("Test Game is still running."));
    assert!(!r.ctx.request_close());
    let mut saw_backup_while_not_ready = false;
    wait_until("the session to finish", || {
        let ready = r.ctx.ready_to_exit();
        let backed_up = r.status().is_some();
        if !ready && r.ctx.snapshot().running.is_empty() {
            saw_backup_while_not_ready = true; // exited, but the backup is still pending
        }
        ready && backed_up
    });
    assert_eq!(r.status().unwrap().state, BackupState::Ok, "the exit backup ran before the app would exit");
    assert!(r.game().playtime_seconds >= 1);
    let _ = saw_backup_while_not_ready;
}

#[test]
fn a_session_left_open_by_a_crash_is_settled_at_the_next_start() {
    let r = rig("/c exit");
    r.use_local_folder();
    r.save("progress from the lost session");
    // Fireplace died 10 minutes into a session; its last heartbeat was 4 minutes later.
    let sessions = serde_json::json!([
        { "gameId": r.id, "processes": [{ "pid": 4_000_000_000u32, "created": 1 }], "startedAt": local_time(10), "lastSeen": local_time(4) },
        { "gameId": "a-game-that-was-removed", "processes": [{ "pid": 1, "created": 1 }], "startedAt": local_time(10), "lastSeen": local_time(9) },
    ]);
    fs::write(r.data("sessions.json"), sessions.to_string()).unwrap();

    let next = r.reopen();
    next.startup();
    wait_until("the lost session to be settled", || next.game(&r.id).unwrap().last_backup.is_some() && next.pending_work().is_none());
    let game = next.game(&r.id).unwrap();
    assert!((355..=365).contains(&game.playtime_seconds), "six known minutes were recorded: {}", game.playtime_seconds);
    assert!(game.last_played_at.is_some());
    assert_eq!(game.last_backup.unwrap().state, BackupState::Ok, "and the exit backup was made");
    assert_eq!(next.list_backups(&r.id).unwrap().backups.len(), 1);
    assert!(!r.data("sessions.json").exists());
    let notices = next.snapshot().notices;
    assert_eq!(notices.len(), 1);
    assert_eq!((notices[0].kind, notices[0].game_id.as_deref()), ("sessionRecovered", Some(r.id.as_str())));
    assert!(notices[0].message.contains("6 minutes"), "{}", notices[0].message);
    next.dismiss_notice(&notices[0].id);
    assert!(next.snapshot().notices.is_empty());

    // Starting again finds nothing left to settle.
    let again = r.reopen();
    again.startup();
    assert!(again.snapshot().notices.is_empty() && again.pending_work().is_none());
    assert!((355..=365).contains(&again.game(&r.id).unwrap().playtime_seconds));
}

#[test]
fn a_game_still_running_after_a_restart_is_picked_up_again() {
    let r = rig("/c exit");
    r.use_local_folder();
    // The game was started through a launcher stub, which exited at once; the real
    // game outlived both the stub and the Fireplace that started it.
    let game_dir = r.tmp.path().join("games").join("Test Game");
    let exe = r.game().exe_path;
    let args = format!("/c start \"\" /b \"{exe}\" /c \"ping -n 5 127.0.0.1 >nul\"");
    let process = launch::launch(&exe, &args, &game_dir.to_string_lossy()).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    let alive = process.processes();
    assert!(!alive.is_empty());
    // What the session file holds: the stub's entry (now dead) and what a heartbeat recorded.
    let mut recorded = vec![serde_json::json!({ "pid": 4_000_000_000u32, "created": 1 })];
    recorded.extend(alive.iter().map(|p| serde_json::json!({ "pid": p.pid, "created": p.created })));
    let started = local_time(30);
    let sessions = serde_json::json!([{ "gameId": r.id, "processes": recorded, "startedAt": started, "lastSeen": local_time(29) }]);
    fs::write(r.data("sessions.json"), sessions.to_string()).unwrap();
    drop(process);

    let next = r.reopen();
    next.startup();
    let state = next.snapshot();
    assert_eq!(state.running, vec![r.id.clone()], "shown as running again, although the first process is gone");
    assert_eq!(state.running_since[&r.id], started, "with its original start time");
    assert!(state.notices.is_empty());
    assert!(message(next.launch_game(&r.id)).contains("already running"));
    let backup_id = "20260301T120000Z_manual_00000000.zip";
    assert!(message(next.restore_backup(&r.id, backup_id, true)).contains("Close the game"), "no restore on a live game");
    assert!(next.game(&r.id).unwrap().last_backup.is_none(), "and no exit backup while it is still writing");
    r.save("saved after the restart");
    wait_until("the game to exit and be backed up", || next.pending_work().is_none() && next.game(&r.id).unwrap().last_backup.is_some());
    let game = next.game(&r.id).unwrap();
    assert!(game.playtime_seconds >= 30 * 60, "the whole session counts: {}", game.playtime_seconds);
    assert_eq!(game.last_backup.unwrap().state, BackupState::Ok);
    assert!(!r.data("sessions.json").exists());
}

#[test]
fn a_running_games_processes_are_written_down_as_they_change() {
    // A stub that hands over at once; the real game runs for a few seconds.
    let r = rig("/c start \"\" /b cmd /c \"ping -n 6 127.0.0.1 >nul\"");
    r.ctx.launch_game(&r.id).unwrap();
    let read = || -> Vec<serde_json::Value> {
        fs::read(r.data("sessions.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v[0]["processes"].as_array().cloned()).unwrap_or_default()
    };
    let at_start = read();
    assert!(!at_start.is_empty(), "on disk as soon as the game starts");
    // Within a few seconds the first heartbeat replaces the stub with what is really running.
    wait_until("the heartbeat to record the real game", || {
        let now = read();
        !now.is_empty() && now.iter().all(|p| launch::process_created(p["pid"].as_u64().unwrap() as u32) == p["created"].as_u64()) && now != at_start
    });
    r.ctx.stop_game(&r.id).unwrap();
    wait_until("the game to end", || r.ctx.pending_work().is_none());
}

/// A backup of the rig's game, and an interrupted restore of it left on disk after
/// `moves` moves of the swap.
fn interrupted_restore(r: &Rig, moves: usize) -> BackupSummary {
    fs::write(r.saves.join("second.sav"), b"second").unwrap();
    let backup = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    r.save("progress made after the backup");
    fs::write(r.saves.join("other.sav"), b"another file").unwrap();
    let stored = r.dest.join("Test Game");
    let manifest = fireplace_core::snapshot::read_snapshot(&stored.join(&backup.file_name)).unwrap();
    let targets = [(0u32, r.saves.clone())].into_iter().collect();
    archive::testing::leave_interrupted_blobs(&manifest.blob_files(&stored.join("blobs")), &targets, moves).unwrap();
    backup
}

/// Names and contents of the files directly in the save folder.
fn save_state(r: &Rig) -> Vec<(String, Vec<u8>)> {
    save_names(r).into_iter().filter(|n| r.saves.join(n).is_file()).map(|n| (n.clone(), fs::read(r.saves.join(n)).unwrap())).collect()
}

/// What the save folder holds before the interrupted restore of these tests begins.
const BEFORE_RESTORE: [&str; 3] = ["other.sav", "second.sav", "slot1.sav"];

fn save_names(r: &Rig) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(&r.saves).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn stagings(r: &Rig) -> Vec<PathBuf> {
    fs::read_dir(r.saves.parent().unwrap()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(archive::STAGING_PREFIX)).collect()
}

#[test]
fn a_restore_cut_short_by_a_crash_is_undone_at_start_and_reported() {
    let r = rig("/c exit");
    r.use_local_folder();
    interrupted_restore(&r, 4);
    assert_ne!(save_names(&r), BEFORE_RESTORE, "the save folder really is half-swapped");

    let next = r.reopen();
    next.startup();
    assert_eq!(r.saved(), "progress made after the backup");
    assert_eq!(save_names(&r), BEFORE_RESTORE, "exactly what was there before the restore");
    assert!(stagings(&r).is_empty());
    let notices = next.snapshot().notices;
    assert_eq!(notices.len(), 1);
    assert_eq!((notices[0].kind, notices[0].game_id.as_deref()), ("restoreRecovered", Some(r.id.as_str())));
    assert!(notices[0].message.contains("put back exactly as they were"), "{}", notices[0].message);

    // Exactly once: the next start has nothing to do and nothing to say.
    let again = r.reopen();
    again.startup();
    assert!(again.snapshot().notices.is_empty());
    assert_eq!(r.saved(), "progress made after the backup");

    // Leftovers that cannot be accounted for are never deleted, and never backed up.
    let stuck = r.saves.join("sub").join(".fireplace-restore-ffffffffffff");
    fs::create_dir_all(stuck.join("old")).unwrap();
    fs::write(stuck.join("old").join("precious.sav"), b"p").unwrap();
    let out = again.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.backup.unwrap().file_count, 3, "the leftover folder is not part of the backup");
    assert!(stuck.join("old").join("precious.sav").is_file());
}

#[test]
fn a_game_is_held_until_an_interrupted_restore_has_been_settled() {
    use std::os::windows::fs::OpenOptionsExt;
    let r = rig("/c ping -n 2 127.0.0.1 >nul");
    r.use_local_folder();
    r.ctx.update_settings(&SettingsPatch { auto_backup_on_exit: Some(false), ..Default::default() }).unwrap();
    let backup = interrupted_restore(&r, 4);
    // The undo cannot complete: one of the original files that were moved aside is in use.
    let stage = stagings(&r).pop().unwrap();
    let displaced = fs::read_dir(stage.join("old")).unwrap().next().unwrap().unwrap().path();
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&displaced).unwrap();

    // Nothing may run on a half-swapped save folder: not the game, not a backup, not another restore.
    for refused in [
        message(r.ctx.launch_game(&r.id)),
        message(r.ctx.backup(&r.id, BackupKind::Manual)),
        message(r.ctx.backup(&r.id, BackupKind::Auto)),
        message(r.ctx.restore_backup(&r.id, &backup.id, true)),
    ] {
        assert_eq!(refused, backup::UNFINISHED_RESTORE);
    }
    // Trying may have moved things part of the way back, but every original file is
    // still there, in the save folder or beside it, with its contents intact.
    let find = |name: &str| fs::read(r.saves.join(name)).or_else(|_| fs::read(stage.join("old").join(name))).unwrap();
    assert_eq!(find("slot1.sav"), b"progress made after the backup");
    assert_eq!(find("other.sav"), b"another file");
    assert_eq!(find("second.sav"), b"second");
    assert!(r.ctx.snapshot().running.is_empty() && r.ctx.snapshot().busy.is_empty());
    assert_eq!(r.ctx.list_backups(&r.id).unwrap().backups.len(), 1, "no backup of the half-swapped folder was taken");
    let notices = r.ctx.snapshot().notices;
    assert_eq!(notices.len(), 1, "one notice, however often it was tried: {notices:?}");
    assert_eq!(notices[0].kind, "restoreRecoveryFailed");
    assert!(notices[0].message.contains("Nothing has been deleted") && notices[0].message.contains("old"), "{}", notices[0].message);
    assert_eq!(stagings(&r).len(), 1, "nothing was deleted");

    // The file is released. The very next thing the user does settles it first:
    // here a restore, which is checked every time and not only at startup.
    drop(lock);
    r.ctx.restore_backup(&r.id, &backup.id, true).unwrap();
    assert_eq!(r.saved(), "level 1", "undone first, then restored cleanly");
    assert!(stagings(&r).is_empty());
    let kinds: Vec<&str> = r.ctx.snapshot().notices.iter().map(|n| n.kind).collect();
    assert!(kinds.contains(&"restoreRecovered"), "{kinds:?}");
    // Nothing stale is left to fire later: a new start changes nothing.
    let next = r.reopen();
    next.startup();
    assert!(next.snapshot().notices.is_empty());
    assert_eq!(r.saved(), "level 1");
    // And the game can be played again.
    r.ctx.launch_game(&r.id).unwrap();
    wait_until("the game to exit", || r.ctx.pending_work().is_none());
}

#[test]
fn a_stale_restore_journal_never_undoes_newer_saves() {
    let r = rig("/c exit");
    r.use_local_folder();
    interrupted_restore(&r, 4);
    // The save folder moves on regardless (files copied in by hand, say).
    std::thread::sleep(Duration::from_millis(30));
    r.save("NEWER progress");
    fs::write(r.saves.join("brand-new.sav"), b"made since").unwrap();
    let now = save_names(&r);

    let next = r.reopen();
    next.startup();
    assert_eq!(r.saved(), "NEWER progress", "current saves are not rolled back");
    assert_eq!(save_names(&r), now, "nothing moved aside, nothing deleted");
    let notices = next.snapshot().notices;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, "restoreLeftovers");
    assert!(notices[0].message.contains("undid nothing") && !notices[0].message.contains("put back"), "{}", notices[0].message);
    // The older files are kept where the notice says, under a name recovery ignores.
    let kept: Vec<PathBuf> = fs::read_dir(r.saves.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(archive::LEFTOVERS_PREFIX))
        .collect();
    assert_eq!(kept.len(), 1);
    assert!(notices[0].message.contains(&*kept[0].to_string_lossy()), "{}", notices[0].message);
    assert!(kept[0].join("old").is_dir());
    assert!(stagings(&r).is_empty());

    // Exactly once, and the game is free: backup, restore and later starts all work normally.
    let out = next.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    let again = r.reopen();
    again.startup();
    assert!(again.snapshot().notices.is_empty());
    assert_eq!(r.saved(), "NEWER progress");
}

#[test]
fn an_interrupted_restore_can_be_given_up_on_without_losing_anything() {
    use std::os::windows::fs::OpenOptionsExt;
    let r = rig("/c exit");
    r.use_local_folder();
    interrupted_restore(&r, 4);
    let stage = stagings(&r).pop().unwrap();
    let displaced = fs::read_dir(stage.join("old")).unwrap().next().unwrap().unwrap().path();
    let original = fs::read(&displaced).unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&displaced).unwrap();
    assert_eq!(message(r.ctx.backup(&r.id, BackupKind::Manual)), backup::UNFINISHED_RESTORE);
    drop(lock);
    let half = save_state(&r);

    let aside = r.ctx.abandon_interrupted_restore(&r.id).unwrap();
    assert_eq!(aside.len(), 1);
    assert_eq!(save_state(&r), half, "the saves stay as they are now");
    let kept = PathBuf::from(&aside[0]).join("old").join(displaced.file_name().unwrap());
    assert_eq!(fs::read(kept).unwrap(), original, "the older files are kept, not deleted");
    let kinds: Vec<&str> = r.ctx.snapshot().notices.iter().map(|n| n.kind).collect();
    assert_eq!(kinds, vec!["restoreLeftovers"], "the 'could not undo' notice is replaced by what was done");
    assert!(r.ctx.backup(&r.id, BackupKind::Manual).is_ok(), "the game is no longer held");
    assert!(r.ctx.abandon_interrupted_restore(&r.id).unwrap().is_empty(), "nothing left to give up on");
}

/// Sits between the app and the fake Google and can hold every folder listing back.
struct ListingGate {
    inner: Arc<FakeDrive>,
    closed: Mutex<bool>,
    changed: Condvar,
    waiting: AtomicUsize,
}

impl HttpClient for ListingGate {
    fn execute(&self, request: fireplace_core::http::HttpRequest) -> Result<fireplace_core::http::HttpResponse> {
        if request.method == "GET" && request.url.contains("/drive/v3/files?") {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            let mut closed = self.closed.lock().unwrap();
            while *closed {
                closed = self.changed.wait(closed).unwrap();
            }
            drop(closed);
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        self.inner.execute(request)
    }
}

#[test]
fn the_game_cannot_be_started_between_exiting_and_its_exit_backup() {
    let fake = Arc::new(FakeDrive::new());
    let gate = Arc::new(ListingGate { inner: fake.clone(), closed: Mutex::new(false), changed: Condvar::new(), waiting: AtomicUsize::new(0) });
    let r = rig_with("/c ping -n 2 127.0.0.1 >nul", fake, gate.clone());
    r.connect_drive();
    // Google is slow to answer: the destination listing of the exit backup hangs.
    *gate.closed.lock().unwrap() = true;
    r.ctx.launch_game(&r.id).unwrap();
    r.save("progress from this session");

    // From the moment the game stops being "running" it is "busy": watch for any
    // instant at which it is neither while its exit backup is still to come.
    let mut free_instant = false;
    wait_until("the exit backup to reach the listing", || {
        let state = r.ctx.snapshot();
        if state.running.is_empty() && state.busy.is_empty() && r.status().is_none() {
            free_instant = true;
        }
        gate.waiting.load(Ordering::SeqCst) > 0
    });
    assert!(!free_instant, "the game was neither running nor held before its exit backup");
    let state = r.ctx.snapshot();
    assert!(state.running.is_empty() && state.busy == vec![r.id.clone()], "held while the listing hangs: {:?}", state.busy);
    // Play, pressed in exactly that gap, is refused; the saves are not zipped under a running game.
    for _ in 0..3 {
        assert!(message(r.ctx.launch_game(&r.id)).contains("backup or restore is running"));
    }
    assert!(r.ctx.snapshot().running.is_empty());
    assert_eq!(r.ctx.pending_work().as_deref(), Some("A backup is still being made or uploaded."));

    *gate.closed.lock().unwrap() = false;
    gate.changed.notify_all();
    wait_until("the exit backup", || r.status().is_some() && r.ctx.pending_work().is_none());
    assert_eq!(r.status().unwrap().state, BackupState::Ok);
    // Once the saves are zipped the game is free again.
    r.ctx.launch_game(&r.id).unwrap();
    wait_until("the second session to end", || r.ctx.pending_work().is_none());
}

#[test]
fn an_automatic_backup_whose_turn_comes_while_the_game_runs_is_skipped() {
    let r = rig("/c ping -n 3 127.0.0.1 >nul");
    r.use_local_folder();
    r.ctx.update_settings(&SettingsPatch { auto_backup_on_exit: Some(false), ..Default::default() }).unwrap();
    // Something holds the game; an automatic backup queues up behind it.
    let busy = r.ctx.begin(&r.id).unwrap();
    let (ctx, id) = (r.ctx.clone(), r.id.clone());
    let auto = std::thread::spawn(move || ctx.backup(&id, BackupKind::Auto));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!auto.is_finished());
    // By the time it gets its turn the game is running (however that came about).
    r.ctx.activity.lock().unwrap().running.insert(r.id.clone(), RunningGame { started_at: Utc::now(), stopper: None });
    drop(busy);
    let out = auto.join().unwrap().unwrap();
    assert_eq!(out.state, BackupState::Skipped, "{}", out.message);
    assert!(out.message.contains("running again"), "{}", out.message);
    assert!(r.ctx.list_backups(&r.id).unwrap().backups.is_empty(), "the saves of a running game were not zipped");
    assert_eq!(r.ctx.snapshot().pending_uploads, 0);
    assert!(r.ctx.snapshot().busy.is_empty());
    r.ctx.activity.lock().unwrap().running.remove(&r.id);
}

#[test]
fn a_restore_waits_for_an_upload_of_the_same_game_and_keeps_others_out() {
    let r = rig("/c exit");
    r.connect_drive();
    r.fake.set_offline(true);
    let queued = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.fake.set_offline(false);
    r.save("level 2");

    // An upload of this game is in flight when the restore is asked for.
    let uploading = r.ctx.begin_upload(&r.id);
    let (ctx, id, backup_id) = (r.ctx.clone(), r.id.clone(), queued.id.clone());
    let restore = std::thread::spawn(move || ctx.restore_backup(&id, &backup_id, true));
    wait_until("the restore to claim the game", || r.ctx.snapshot().busy == vec![r.id.clone()]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!restore.is_finished(), "it waits for the upload instead of racing it");
    assert_eq!(r.saved(), "level 2");
    // While the restore holds the game, the flush worker cannot turn the queued backup into a stored one.
    assert_eq!(r.ctx.flush_uploads().unwrap().skipped_busy, 1);
    drop(uploading);
    restore.join().unwrap().unwrap();
    assert_eq!(r.saved(), "level 1");
    // The restored backup is still there afterwards, queued or uploaded, never pruned.
    r.upload_everything();
    let list = r.ctx.list_backups(&r.id).unwrap().backups;
    assert!(list.iter().any(|b| b.file_name == queued.file_name), "{list:?}");
}

#[test]
fn an_executable_that_really_lives_in_windows_is_not_launched() {
    let r = rig("/c exit");
    let system32 = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
    // A junction: the path reads as a games folder, but leads into Windows.
    let link = r.tmp.path().join("games").join("Innocent Looking");
    let made = std::process::Command::new(std::env::var("ComSpec").unwrap())
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(&system32)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(made.success());
    let through_link = link.join("cmd.exe").to_string_lossy().into_owned();
    // The path as text passes the check made when a game is edited...
    r.ctx.update_game(&r.id, &GamePatch { exe_path: Some(through_link), ..Default::default() }).unwrap();
    // ...but not the check of where it really leads, made when it is about to run.
    let refused = message(r.ctx.launch_game(&r.id));
    assert!(refused.contains("leads into the Windows folder"), "{refused}");
    assert!(r.ctx.snapshot().running.is_empty());
    assert!(!r.data("sessions.json").exists());
    fs::remove_dir(&link).unwrap();
    // Named outright it is refused as before.
    let direct = GamePatch { exe_path: Some(system32.join("cmd.exe").to_string_lossy().into_owned()), ..Default::default() };
    assert!(r.ctx.update_game(&r.id, &direct).is_err());
}

#[test]
fn startup_does_not_hang_when_an_interrupted_restore_cannot_be_undone() {
    use std::os::windows::fs::OpenOptionsExt;
    let r = rig("/c exit");
    r.use_local_folder();
    interrupted_restore(&r, 4);
    let stage = stagings(&r).pop().unwrap();
    let displaced = fs::read_dir(stage.join("old")).unwrap().next().unwrap().unwrap().path();
    let _lock = fs::OpenOptions::new().read(true).share_mode(1).open(&displaced).unwrap();

    // The failing recovery reports state. Reporting state reads the library, so it
    // must not happen while the library is locked: in the real app that hung start-up
    // for good. (Every `emit` in these tests really builds the snapshot; a lock held
    // across it stops the test run with a DEADLOCK message.)
    let next = r.reopen();
    let (ctx, done) = (next.clone(), Arc::new(AtomicBool::new(false)));
    let finished = done.clone();
    let starting = std::thread::spawn(move || {
        ctx.startup();
        finished.store(true, Ordering::SeqCst);
    });
    wait_until("start-up to finish", || done.load(Ordering::SeqCst));
    starting.join().unwrap();
    // The app is up, and the way out is on offer.
    let state = next.snapshot();
    assert_eq!(state.games.len(), 1);
    let kinds: Vec<&str> = state.notices.iter().map(|n| n.kind).collect();
    assert_eq!(kinds, vec!["restoreRecoveryFailed"]);
    assert_eq!(state.notices[0].game_id.as_deref(), Some(r.id.as_str()));
    assert_eq!(stagings(&r).len(), 1, "nothing was deleted");
    drop(_lock);
    assert_eq!(next.abandon_interrupted_restore(&r.id).unwrap().len(), 1);
}

#[test]
fn notices_say_only_what_is_true() {
    use std::os::windows::fs::OpenOptionsExt;
    // Giving up on an interrupted restore: the message warns about the state of the
    // folder and names where the older files are.
    let r = rig("/c exit");
    r.use_local_folder();
    interrupted_restore(&r, 4);
    let stage = stagings(&r).pop().unwrap();
    let displaced = fs::read_dir(stage.join("old")).unwrap().next().unwrap().unwrap().path();
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&displaced).unwrap();
    let _ = r.ctx.backup(&r.id, BackupKind::Manual);
    drop(lock);
    let aside = r.ctx.abandon_interrupted_restore(&r.id).unwrap();
    let notice = r.ctx.snapshot().notices.into_iter().find(|n| n.kind == "restoreLeftovers").unwrap();
    assert!(notice.message.contains("mixture of older and newer files") && notice.message.contains("empty"), "{}", notice.message);
    assert!(notice.message.contains(&aside[0]), "{}", notice.message);

    // A session lost to a crash, with backup-on-exit switched off: no claim of a backup.
    let r = rig("/c exit");
    r.use_local_folder();
    r.ctx.update_settings(&SettingsPatch { auto_backup_on_exit: Some(false), ..Default::default() }).unwrap();
    let sessions = serde_json::json!([{ "gameId": r.id, "processes": [{ "pid": 4_000_000_000u32, "created": 1 }], "startedAt": local_time(10), "lastSeen": local_time(4) }]);
    fs::write(r.data("sessions.json"), sessions.to_string()).unwrap();
    let next = r.reopen();
    next.startup();
    wait_until("the session to be settled", || next.pending_work().is_none() && next.game(&r.id).unwrap().playtime_seconds > 0);
    let notice = next.snapshot().notices.into_iter().find(|n| n.kind == "sessionRecovered").unwrap();
    assert!(notice.message.contains("were not backed up") && !notice.message.contains("being backed up now"), "{}", notice.message);
    assert!(next.list_backups(&r.id).unwrap().backups.is_empty());
    assert_eq!(next.game(&r.id).unwrap().last_backup, None);
}

#[test]
fn closing_right_after_back_up_now_still_uploads_and_records_it() {
    let fake = Arc::new(FakeDrive::new());
    let probe = upload_probe(&fake);
    let r = rig_with("/c exit", fake, probe.clone());
    let _ = probe.ctx.set(Arc::downgrade(&r.ctx));
    r.connect_drive();
    // The user clicks "Back up now" and closes the window straight away.
    r.ctx.close_requested.store(true, Ordering::SeqCst);
    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Ok, "{}", out.message);
    // At no point before the upload had the app decided it was done and could exit:
    // not when zipping finished, and not while the chunks were going up.
    let exits = probe.exits_during_upload.lock().unwrap().clone();
    assert!(!exits.is_empty() && exits.iter().all(|n| *n == 0), "decided to exit before the upload: {exits:?}");
    // It decides so once everything is done, with the result recorded.
    assert!(r.ctx.would_exit.load(Ordering::SeqCst) >= 1);
    assert_eq!(r.status().unwrap().state, BackupState::Ok);
    assert_eq!(r.ctx.list_backups(&r.id).unwrap().backups.len(), 1);
}

#[test]
fn a_close_request_is_never_stranded_by_work_finishing_at_the_same_moment() {
    let r = rig("/c exit");
    // Nothing pending: closing just closes, and leaves no flag behind.
    assert!(r.ctx.request_close());
    assert!(!r.ctx.close_requested.load(Ordering::SeqCst));

    // The last piece of work ends at about the instant the window is closed, over and
    // over. Either the close goes through at once, or the app was told to wait and
    // then really does decide to exit. It may never be left waiting for nothing.
    for round in 0..300u32 {
        r.ctx.cancel_close();
        let before = r.ctx.would_exit.load(Ordering::SeqCst);
        let busy = r.ctx.begin(&r.id).unwrap();
        let closed_now = std::thread::scope(|scope| {
            let finishing = scope.spawn(move || {
                for _ in 0..(round % 7) {
                    std::thread::yield_now();
                }
                drop(busy);
            });
            let closed_now = r.ctx.request_close();
            finishing.join().unwrap();
            closed_now
        });
        if !closed_now {
            assert!(r.ctx.would_exit.load(Ordering::SeqCst) > before, "round {round}: hidden, idle, and nothing left to make it exit");
        }
        assert!(r.ctx.pending_work().is_none());
    }
}

#[test]
fn the_client_secret_survives_being_entered_before_the_client_id() {
    let r = rig("/c exit");
    // Secret first, Client ID second: a natural order on the Settings page.
    r.ctx.set_drive_secret(CLIENT_SECRET).unwrap();
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    assert!(r.ctx.drive_status().has_client_secret, "the secret just entered was wiped");
    r.ctx.check_ready_to_connect().unwrap();
    sign_in(&r).unwrap();
    assert!(r.ctx.drive_status().connected);

    // Changing an existing Client ID still drops both the secret and the sign-in...
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some("another-client".into()), ..Default::default() }).unwrap();
    let status = r.ctx.drive_status();
    assert!(!status.has_client_secret && !status.connected);
    // ...and a sign-in never survives any change of Client ID, including from empty.
    let r = rig("/c exit");
    r.secrets.set(SECRET_REFRESH_TOKEN, "left-over").unwrap();
    r.secrets.set(SECRET_CLIENT_SECRET, CLIENT_SECRET).unwrap();
    r.ctx.secrets_changed();
    r.ctx.update_settings(&SettingsPatch { gdrive_client_id: Some(CLIENT_ID.into()), ..Default::default() }).unwrap();
    assert_eq!(r.secrets.get(SECRET_REFRESH_TOKEN).unwrap(), None);
    assert_eq!(r.secrets.get(SECRET_CLIENT_SECRET).unwrap().as_deref(), Some(CLIENT_SECRET));
}

#[test]
fn deleting_a_queued_backup_waits_for_an_upload_of_it_to_finish() {
    let r = rig("/c exit");
    let queued = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    assert!(queued.pending);
    // The flush worker has this game's queue in hand.
    let uploading = r.ctx.begin_upload(&r.id);
    let (ctx, id, backup_id) = (r.ctx.clone(), r.id.clone(), queued.id.clone());
    let deleting = std::thread::spawn(move || ctx.delete_backup(&id, &backup_id));
    wait_until("the delete to claim the game", || r.ctx.snapshot().busy == vec![r.id.clone()]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!deleting.is_finished(), "it must not pull the zip out from under the upload");
    assert_eq!(r.ctx.snapshot().pending_uploads, 1);
    drop(uploading);
    deleting.join().unwrap().unwrap();
    assert_eq!(r.ctx.snapshot().pending_uploads, 0);
    // A stored backup waits too: see `deleting_a_stored_backup_waits_for_an_upload_of_the_same_game`.
}

#[test]
fn a_tampered_session_file_cannot_point_fireplace_at_other_programs() {
    let r = rig("/c exit");
    r.use_local_folder();
    r.ctx.update_settings(&SettingsPatch { auto_backup_on_exit: Some(false), ..Default::default() }).unwrap();
    // The session file names Fireplace itself and a Windows program as "the game".
    let system = launch::launch(&std::env::var("ComSpec").unwrap(), "/c ping -n 5 127.0.0.1 >nul", &r.tmp.path().to_string_lossy()).unwrap();
    let mut named: Vec<serde_json::Value> = system.processes().iter().map(|p| serde_json::json!({ "pid": p.pid, "created": p.created })).collect();
    assert!(!named.is_empty());
    let me = std::process::id();
    named.push(serde_json::json!({ "pid": me, "created": launch::process_created(me).unwrap() }));
    let sessions = serde_json::json!([{ "gameId": r.id, "processes": named, "startedAt": local_time(10), "lastSeen": local_time(9) }]);
    fs::write(r.data("sessions.json"), sessions.to_string()).unwrap();

    let next = r.reopen();
    next.startup();
    wait_until("the bogus session to be settled", || next.pending_work().is_none());
    assert!(next.snapshot().running.is_empty(), "neither was adopted as the running game");
    assert!(message(next.stop_game(&r.id)).contains("not running"), "so there is nothing for Stop to end");
    assert!(!r.data("sessions.json").exists());
    // The Windows program is still alive and well.
    assert!(!system.processes().is_empty());
    system.wait();
}

/// Not a test of anything by itself: lays out, in the folder named by
/// `FIREPLACE_SEED_DIR`, a data folder whose one game has an interrupted restore, for
/// trying the real app against. Writes the path of a file to hold open (to make the
/// recovery fail) into `lock-this.txt`.
#[test]
#[ignore = "manual seeding helper"]
fn seed_an_interrupted_restore_for_a_manual_check() {
    let Ok(seed) = std::env::var("FIREPLACE_SEED_DIR") else { return };
    let seed = PathBuf::from(seed);
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let (saves, dest, game_dir) = (seed.join("saves").join("Seed Game"), seed.join("dest"), seed.join("games").join("Seed Game"));
    for dir in [&saves, &dest, &game_dir] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(saves.join("slot1.sav"), b"level 1").unwrap();
    fs::write(saves.join("second.sav"), b"second").unwrap();
    fs::copy(std::env::var("ComSpec").unwrap(), game_dir.join("game.exe")).unwrap();
    let ctx = Arc::new(AppCtx::new(seed.join("data"), KnownDirs::from_env(), Arc::new(FakeDrive::new()), Arc::new(MemorySecretStore::default())));
    ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), destination: Some(Destination::Local), local_folder: Some(text(&dest)), ..Default::default() }).unwrap();
    let game = ctx
        .add_game(&GameInput { name: "Seed Game".into(), exe_path: text(&game_dir.join("game.exe")), save_folders: Some(vec![text(&saves)]), ..Default::default() })
        .unwrap();
    let backup = ctx.backup(&game.id, BackupKind::Manual).unwrap().backup.unwrap();
    fs::write(saves.join("slot1.sav"), b"progress made after the backup").unwrap();
    fs::write(saves.join("other.sav"), b"another file").unwrap();
    let targets = [(0u32, saves.clone())].into_iter().collect();
    archive::testing::leave_interrupted(&dest.join("Seed Game").join(&backup.file_name), &targets, 4).unwrap();
    let stage = fs::read_dir(seed.join("saves")).unwrap().map(|e| e.unwrap().path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with(archive::STAGING_PREFIX)).unwrap();
    let displaced = fs::read_dir(stage.join("old")).unwrap().next().unwrap().unwrap().path();
    fs::write(seed.join("lock-this.txt"), text(&displaced)).unwrap();
}

#[test]
fn save_folders_cannot_change_under_a_backup_an_upload_or_a_running_game() {
    let r = rig("/c exit");
    r.use_local_folder();
    let moved = r.tmp.path().join("home").join("Saved Games").join("Test Game");
    fs::create_dir_all(&moved).unwrap();
    let patch = GamePatch { save_folders: Some(vec![moved.to_string_lossy().into_owned()]), ..Default::default() };
    let renamed = GamePatch { name: Some("Renamed".into()), ..Default::default() };
    {
        let _busy = r.ctx.begin(&r.id).unwrap();
        assert!(message(r.ctx.update_game(&r.id, &patch)).contains("Wait for it to finish"));
        r.ctx.update_game(&r.id, &renamed).unwrap();
    }
    {
        let _uploading = r.ctx.begin_upload(&r.id);
        assert!(r.ctx.update_game(&r.id, &patch).is_err());
    }
    r.ctx.activity.lock().unwrap().running.insert(r.id.clone(), RunningGame { started_at: Utc::now(), stopper: None });
    assert!(message(r.ctx.update_game(&r.id, &patch)).contains("Close the game"));
    r.ctx.activity.lock().unwrap().running.remove(&r.id);
    assert_eq!(r.ctx.update_game(&r.id, &patch).unwrap().save_folders, patch.save_folders.unwrap());
}

#[test]
fn deleting_a_stored_backup_waits_for_an_upload_of_the_same_game() {
    let r = rig("/c exit");
    r.use_local_folder();
    let b = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    assert!(!b.pending);
    let uploading = r.ctx.begin_upload(&r.id);
    let (ctx, id, backup_id) = (r.ctx.clone(), r.id.clone(), b.id.clone());
    let delete = std::thread::spawn(move || ctx.delete_backup(&id, &backup_id));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!delete.is_finished(), "it waits for the upload (and its clean-up) instead of racing it");
    drop(uploading);
    delete.join().unwrap().unwrap();
    assert!(r.ctx.list_backups(&r.id).unwrap().backups.is_empty());
}

/// Notes what the game's status said at each moment the app decided it could exit.
struct ExitProbe {
    ctx: OnceLock<Weak<AppCtx>>,
    id: String,
    seen: Mutex<Vec<Option<String>>>,
}

impl AppHooks for ExitProbe {
    fn state_changed(&self) {}
    fn exiting_when_idle(&self) -> bool {
        if let Some(ctx) = self.ctx.get().and_then(Weak::upgrade) {
            let status = ctx.game(&self.id).ok().and_then(|g| g.last_backup).map(|s| s.message);
            self.seen.lock().unwrap().push(status);
        }
        true
    }
}

#[test]
fn a_window_closed_during_a_restore_or_delete_waits_for_the_status_to_be_written() {
    let r = rig("/c exit");
    r.use_local_folder();
    let first = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    r.save("level 2");
    let second = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    let probe = Arc::new(ExitProbe { ctx: OnceLock::new(), id: r.id.clone(), seen: Mutex::new(Vec::new()) });
    let _ = probe.ctx.set(Arc::downgrade(&r.ctx));
    r.ctx.set_hooks(probe.clone());

    // The window is closed while the restore runs.
    r.ctx.close_requested.store(true, Ordering::SeqCst);
    r.ctx.restore_backup(&r.id, &first.id, true).unwrap();
    let seen = std::mem::take(&mut *probe.seen.lock().unwrap());
    assert!(!seen.is_empty() && seen.iter().all(|s| s.as_deref().is_some_and(|m| m.starts_with("Restored a backup."))), "{seen:?}");

    r.ctx.delete_backup(&r.id, &second.id).unwrap();
    let seen = std::mem::take(&mut *probe.seen.lock().unwrap());
    let now = r.status().map(|s| s.message);
    assert!(!seen.is_empty() && seen.iter().all(|s| *s == now), "{seen:?} vs {now:?}");
    r.ctx.close_requested.store(false, Ordering::SeqCst);
}

#[test]
fn a_saves_only_game_says_its_executable_is_not_set_even_with_an_empty_profile() {
    let r = rig("/c exit");
    let input = saves::AdoptInput { backup_key: "Saves Only".into(), name: "Saves Only".into(), exe_path: String::new(), folders: Vec::new() };
    let game = r.ctx.adopt_game(&input).unwrap();
    assert_eq!(message(r.ctx.launch_game_with(&game.id, Some(""))), EXE_NOT_SET);
    assert_eq!(message(r.ctx.launch_game_with(&game.id, None)), EXE_NOT_SET);
}

fn notices_of(r: &Rig, kind: &str) -> Vec<(String, String)> {
    r.ctx.notices.lock().unwrap().iter().filter(|n| n.kind == kind).map(|n| (n.id.clone(), format!("{} {}", n.message, n.detail.as_deref().unwrap_or("")))).collect()
}

#[test]
fn putting_right_a_waiting_backup_waits_for_the_games_upload_slot() {
    let r = rig("/c exit");
    r.use_local_folder();
    let key = r.game().backup_key;
    // An upload (or export, or a note being written) of this game is in flight.
    let uploading = r.ctx.begin_upload(&r.id);
    let (ctx, k) = (r.ctx.clone(), key.clone());
    let repair = std::thread::spawn(move || ctx.repair_stale(&[k]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!repair.is_finished(), "it waits for the upload to finish");
    assert_eq!(r.ctx.snapshot().busy, vec![r.id.clone()], "and holds the game meanwhile");
    drop(uploading);
    assert_eq!(repair.join().unwrap(), vec![key]);
    assert!(r.ctx.snapshot().busy.is_empty() && r.ctx.snapshot().uploading.is_empty());
}

#[test]
fn a_waiting_backup_made_for_another_destination_is_left_alone_and_said_once() {
    let r = rig("/c exit");
    r.use_local_folder();
    let key = r.game().backup_key;
    // The backup folder's drive is unplugged: the backup waits on this PC.
    let away = r.tmp.path().join("dest-unplugged");
    fs::rename(&r.dest, &away).unwrap();
    // (An automatic one: a manual one would also start a round of uploads.)
    let queued = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    assert!(queued.pending);
    let name = queued.file_name.clone();
    let here = format!("folder:{}", r.dest.to_string_lossy().to_lowercase());
    assert_eq!(r.ctx.queue.destination(&key, &name), Some(here), "it records the destination it counts on");
    fs::rename(&away, &r.dest).unwrap();

    // Another backup folder is chosen meanwhile.
    let other = r.tmp.path().join("other-dest");
    fs::create_dir_all(&other).unwrap();
    r.ctx.update_settings(&SettingsPatch { local_folder: Some(other.to_string_lossy().into_owned()), ..Default::default() }).unwrap();
    for _ in 0..3 {
        assert!(r.ctx.repair_stale(std::slice::from_ref(&key)).is_empty(), "nothing is put right against another destination");
    }
    let said = notices_of(&r, "queuedBackupHeld");
    assert_eq!(said.len(), 1, "{said:?}");
    r.ctx.dismiss_notice(&said[0].0);
    r.ctx.repair_stale(std::slice::from_ref(&key));
    assert!(notices_of(&r, "queuedBackupHeld").is_empty(), "said once");
    let list = r.ctx.queue.list(&key).unwrap();
    assert!(list.len() == 1 && list[0].file_name == name && !list[0].meta.incomplete, "the backup is exactly as it was");
}

#[test]
fn restore_and_delete_use_the_game_as_it_is_once_held() {
    let r = rig("/c exit");
    r.use_local_folder();
    let first = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    r.save("level 2");
    // Right before the restore claims the game, its save folder is moved elsewhere.
    let moved = r.tmp.path().join("moved saves");
    fs::create_dir_all(&moved).unwrap();
    let (ctx, id, to) = (Arc::downgrade(&r.ctx), r.id.clone(), moved.to_string_lossy().into_owned());
    *r.ctx.before_claim.lock().unwrap() = Some(Box::new(move || {
        let patch = GamePatch { save_folders: Some(vec![to]), ..Default::default() };
        ctx.upgrade().unwrap().update_game(&id, &patch).unwrap();
    }));
    let err = r.ctx.restore_backup(&r.id, &first.id, true);
    assert!(err.is_err(), "the backup's folder is not this game's save folder any more");
    assert_eq!(r.saved(), "level 2", "the folder the game no longer uses was not restored into");

    // Right before a delete claims the game, its backups move to another folder name.
    let key = r.game().backup_key;
    let (ctx, id) = (Arc::downgrade(&r.ctx), r.id.clone());
    *r.ctx.before_claim.lock().unwrap() = Some(Box::new(move || {
        let patch = GamePatch { backup_key: Some("Moved Key".into()), ..Default::default() };
        ctx.upgrade().unwrap().update_game(&id, &patch).unwrap();
    }));
    assert!(r.ctx.delete_backup(&r.id, &first.id).is_err(), "not one of this game's backups any more");
    assert!(r.dest.join(&key).join(&first.file_name).is_file(), "nothing was deleted on the strength of an old look");
}

#[test]
fn a_cleanup_left_for_later_runs_at_the_next_start() {
    let r = rig("/c exit");
    r.use_local_folder();
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    let key = r.game().backup_key;
    let orphan = r.dest.join(&key).join(fireplace_core::snapshot::BLOBS_DIR).join("a".repeat(64));
    fs::write(&orphan, b"needed by nothing").unwrap();
    // An earlier clean-up had to leave it (too new then); by now it is due.
    r.ctx.caches.cleanup.done(&key, Some(SystemTime::now() - Duration::from_secs(1)));
    let again = r.reopen();
    again.startup();
    wait_until("the clean-up left for later", || !orphan.exists());
    let far = SystemTime::now() + Duration::from_secs(10_000_000);
    wait_until("its mark to go", || !again.caches.cleanup.due(&key, far));
    assert_eq!(again.list_backups(&r.id).unwrap().backups.len(), 1, "the backup itself is whole");
}

#[test]
fn a_backup_file_that_stops_the_cleanup_is_named_once() {
    let r = rig("/c exit");
    r.use_local_folder();
    let key = r.game().backup_key;
    let first = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    r.save("level 2");
    let second = r.ctx.backup(&r.id, BackupKind::Manual).unwrap().backup.unwrap();
    let damaged = "20260301T130000Z_manual_deadbeef.snapshot.json";
    fs::write(r.dest.join(&key).join(damaged), b"{ not json").unwrap();
    r.ctx.delete_backup(&r.id, &first.id).unwrap();
    let said = notices_of(&r, "cleanupBlocked");
    assert_eq!(said.len(), 1);
    assert!(said[0].1.contains(&format!("{key}/{damaged}")), "{}", said[0].1);
    let notice = r.ctx.notices.lock().unwrap().iter().find(|n| n.kind == "cleanupBlocked").cloned().unwrap();
    assert!(notice.message.contains("Test Game") && !notice.message.contains(damaged), "the game in the message, the path as detail: {}", notice.message);
    r.ctx.dismiss_notice(&said[0].0);
    // Stopped again by the same file: not said again.
    r.ctx.delete_backup(&r.id, &second.id).unwrap();
    assert!(notices_of(&r, "cleanupBlocked").is_empty());
}

#[test]
fn an_incomplete_waiting_backup_is_never_reported_as_waiting_or_uploaded() {
    // Deleting the healthy one leaves only an incomplete one: nothing is "waiting".
    let r = rig("/c exit");
    let healthy = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.save("level 2");
    let broken = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    let key = r.game().backup_key;
    r.ctx.queue.mark_incomplete(&key, &broken.file_name).unwrap();
    r.ctx.delete_backup(&r.id, &healthy.id).unwrap();
    assert_eq!(r.status(), None, "not 'waiting to upload': {:?}", r.status());

    // A round of uploads that sends nothing (the only waiting backup turned out
    // incomplete) does not say it was uploaded.
    let r = rig("/c exit");
    let queued = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    assert_eq!(r.status().unwrap().state, BackupState::Queued);
    r.ctx.queue.mark_incomplete(&r.game().backup_key, &queued.file_name).unwrap();
    r.use_local_folder();
    wait_until("a round of uploads", || r.ctx.flush_uploads().unwrap().error.is_none());
    let status = r.status();
    assert!(status.as_ref().is_none_or(|s| !s.message.starts_with("The queued backup has been sent")), "{status:?}");
    assert_eq!(status, None, "no healthy backup anywhere");
}

#[test]
fn a_drive_destination_is_told_apart_by_folder_case_and_oauth_client() {
    let drive = |client: &str, email: &str, folder: &str| Settings {
        destination: Destination::Gdrive,
        gdrive_client_id: client.into(),
        gdrive_account_email: email.into(),
        gdrive_root_folder: folder.into(),
        ..Default::default()
    };
    let id = |s: &Settings| AppCtx::destination_identity(s).unwrap();
    let base = id(&drive("client-a", "Me@Example.com", "Fireplace Backups"));
    assert_eq!(base, id(&drive("client-a", "me@example.com", "Fireplace Backups")), "an email address is not told apart by case");
    assert_ne!(base, id(&drive("client-a", "me@example.com", "fireplace backups")), "Drive folder names are case-sensitive");
    assert_ne!(base, id(&drive("client-b", "me@example.com", "Fireplace Backups")), "another OAuth client sees other files");
    // What an earlier build recorded never matches: such a backup is held, not judged lost.
    assert_ne!(base, "drive:me@example.com:fireplace backups");
}

#[test]
fn a_backup_lists_the_backup_folder_again_when_it_is_renamed_before_the_claim() {
    let r = rig("/c exit");
    r.use_local_folder();
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    // Right before the backup claims the game, its backups move to another folder name.
    let (ctx, id) = (Arc::downgrade(&r.ctx), r.id.clone());
    *r.ctx.before_claim.lock().unwrap() = Some(Box::new(move || {
        let patch = GamePatch { backup_key: Some("Moved Key".into()), ..Default::default() };
        ctx.upgrade().unwrap().update_game(&id, &patch).unwrap();
    }));
    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Ok, "the new folder holds nothing yet, so this is no 'nothing changed': {}", out.message);
    let stored = fs::read_dir(r.dest.join("Moved Key")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".snapshot.json")).count();
    assert_eq!(stored, 1);
}

#[test]
fn a_failed_backup_put_right_without_an_upload_does_not_stay_failed() {
    let r = rig("/c exit");
    r.use_local_folder();
    // Its own backup folder: the clean-up generation is per folder name and process-wide, so
    // parallel tests cleaning up "Test Game" would otherwise make this backup distrust the listing.
    let own = GamePatch { backup_key: Some("Put Right Test".into()), ..Default::default() };
    r.ctx.update_game(&r.id, &own).unwrap();
    fs::write(r.saves.join("other.sav"), b"keep").unwrap();
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    let key = r.game().backup_key;
    // No round of uploads runs by itself meanwhile.
    r.ctx.flushing.store(true, Ordering::SeqCst);
    // After the next backup has listed the destination, another PC's clean-up removes
    // the stored files it counts on.
    let blobs = r.dest.join(&key).join("blobs");
    *r.ctx.before_claim.lock().unwrap() = Some(Box::new(move || {
        for e in fs::read_dir(&blobs).unwrap().flatten() {
            fs::remove_file(e.path()).unwrap();
        }
    }));
    r.save("level 2");
    let failed = r.ctx.backup(&r.id, BackupKind::Manual);
    assert!(matches!(failed, Err(Error::MissingBlobs(_))), "{failed:?}");
    assert_eq!(r.status().unwrap().state, BackupState::Error);
    // The saves are gone too: what it lacks is nowhere, and nothing is backed up instead.
    fs::remove_file(r.saves.join("slot1.sav")).unwrap();
    fs::remove_file(r.saves.join("other.sav")).unwrap();
    r.ctx.flushing.store(false, Ordering::SeqCst);
    let report = r.ctx.flush_uploads().unwrap();
    assert_eq!(report.uploaded, 0);
    assert!(r.ctx.queue.list(&key).unwrap().iter().all(|b| b.meta.incomplete), "kept as incomplete");
    let status = r.status().unwrap();
    assert_eq!(status.state, BackupState::Ok, "worked out from what is stored, not left failed: {status:?}");
}

#[test]
fn a_backup_lists_the_destination_when_save_folders_are_set_just_before_the_claim() {
    let r = rig("/c exit");
    r.use_local_folder();
    r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    let folders = r.game().save_folders;
    r.ctx.update_game(&r.id, &GamePatch { save_folders: Some(Vec::new()), ..Default::default() }).unwrap();
    // Listed with no save folders (nothing asked); they are set again before the claim.
    let (ctx, id) = (Arc::downgrade(&r.ctx), r.id.clone());
    *r.ctx.before_claim.lock().unwrap() = Some(Box::new(move || {
        let patch = GamePatch { save_folders: Some(folders), ..Default::default() };
        ctx.upgrade().unwrap().update_game(&id, &patch).unwrap();
    }));
    let out = r.ctx.backup(&r.id, BackupKind::Manual).unwrap();
    assert_eq!(out.state, BackupState::Skipped, "these saves are already stored: {}", out.message);
    let key = r.game().backup_key;
    let stored = fs::read_dir(r.dest.join(&key)).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".snapshot.json")).count();
    assert_eq!(stored, 1);
}

#[test]
fn deleting_the_last_healthy_waiting_backup_while_the_destination_is_away_drops_the_waiting_status() {
    let r = rig("/c exit");
    r.use_local_folder();
    let key = r.game().backup_key;
    let away = r.tmp.path().join("dest-unplugged");
    fs::rename(&r.dest, &away).unwrap();
    let healthy = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.save("level 2");
    let broken = r.ctx.backup(&r.id, BackupKind::Auto).unwrap().backup.unwrap();
    r.ctx.queue.mark_incomplete(&key, &broken.file_name).unwrap();
    assert_eq!(r.status().unwrap().state, BackupState::Queued);
    r.ctx.delete_backup(&r.id, &healthy.id).unwrap();
    let status = r.status().unwrap();
    assert_ne!(status.state, BackupState::Queued, "nothing healthy waits any more: {status:?}");
    assert!(status.message.contains("incomplete") && status.message.contains("could not be reached"), "{}", status.message);
}
