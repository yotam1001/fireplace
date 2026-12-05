//! "Bytes moved": the reference session of `docs/v0.2-plan.md` (section 1), measured on
//! three channels. Results are recorded in `docs/bytes.md`.
//!
//! - Network: every request and response through [`CountingHttp`] (Google is the
//!   in-memory `FakeDrive`, Steam is `MockSteam`), with fixed header estimates added.
//! - Disk: the bytes this process read and wrote, from Windows' own per-process I/O
//!   counters (`GetProcessIoCounters`). Counting at the operating system needs no
//!   adapter at each file access, so new code is measured as well.
//! - IPC: the JSON size of each command result (what Tauri sends back for a command,
//!   see [`Ipc::call`]), of every event (see [`AppCtx::record_event`]: the state deltas
//!   and every other emit), and of every image the web view loads over the
//!   `fireplace-art` protocol (status line, headers and body, counted in
//!   `AppCtx::media_response`, which the real protocol handler calls).
//!
//! The process counters cover the whole process, and the test runner runs tests side by
//! side, so each session runs alone in a child process: [`reference_session_bytes`]
//! starts this test binary again with only [`session_child`] selected, and reads the
//! numbers it prints. Run with `cargo test bytes_tests -- --nocapture` to see them.

use super::*;
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::fake_drive::{FakeDrive, CLIENT_ID, CLIENT_SECRET};
use fireplace_core::metered::{CountingHttp, Router};
use fireplace_core::oauth::MemorySecretStore;
use serde_json::{json, Value};
use std::io::Cursor;

const GAMES: usize = 10;
const FILES_PER_GAME: usize = 25;
const GAME_BYTES: usize = 10 * 1024 * 1024;
/// The save that changes during the session.
const CHANGED_FILE: &str = "slot00.sav";
const CHANGED_BYTES: usize = 500 * 1024;
const ACHIEVEMENTS: usize = 40;
const GAME_PAGES: usize = 3;
const FIRST_APP_ID: u32 = 2_000_000;

/// Set in the child process to the session it is to run.
const CHILD_ENV: &str = "FIREPLACE_BYTES_SESSION";
const RESULT_PREFIX: &str = "BYTES-RESULT ";

/// Save data that compresses roughly as real saves do (about half): each 64-byte block
/// is 32 pseudo-random bytes and 32 bytes of structure.
fn save_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len);
    let mut block = 0u64;
    while out.len() < len {
        for _ in 0..4 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            out.extend_from_slice(&x.to_le_bytes());
        }
        let structure = format!("{:08}:entity:{:016x}", block % 1000, block / 7);
        out.extend_from_slice(&structure.as_bytes()[..32]);
        block += 1;
    }
    out.truncate(len);
    out
}

/// A picture with detail in it, so it encodes to a size like Steam's real artwork does
/// once this app has re-encoded it (smooth test gradients encode to almost nothing).
/// Logos are flat colour on transparency, as real ones are.
fn picture(width: u32, height: u32, alpha: bool) -> Vec<u8> {
    // Texture in 3x3 cells: detail a photo-like image has, without pure pixel noise.
    let texture = |x: u32, y: u32| {
        let mut h = (x / 3).wrapping_mul(0x9E37_79B1) ^ (y / 3).wrapping_mul(0x85EB_CA77);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        (h % 28) as u8
    };
    let mut out = Cursor::new(Vec::new());
    if alpha {
        let img = image::RgbaImage::from_fn(width, height, |x, y| {
            let inside = x > width / 6 && x < width * 5 / 6 && y > height / 4 && y < height * 3 / 4 && (x / 40 + y / 60) % 3 != 0;
            image::Rgba([230, 200, 120, if inside { 255 } else { 0 }])
        });
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
    } else {
        let img = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([((x / 4 + y / 9) % 200) as u8 + texture(x, y), ((y / 5) % 180) as u8 + texture(y, x), ((x / 7) % 160) as u8 + texture(x + 1, y)])
        });
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    }
    out.into_inner()
}

fn achievement_list(app_id: u32) -> String {
    let items: Vec<Value> = (0..ACHIEVEMENTS)
        .map(|i| {
            json!({
                "internal_name": format!("ACH_{app_id}_{i:02}"),
                "localized_name": format!("Achievement number {i} of this game"),
                "localized_desc": "Do something memorable in the game to earn this achievement, then do it again.",
                "icon": format!("c{app_id}x{i:02}.jpg"),
                "icon_gray": format!("g{app_id}x{i:02}.jpg"),
                "hidden": i % 10 == 9,
                "player_percent_unlocked": format!("{}.{}", 90 - i * 2, i % 10),
            })
        })
        .collect();
    json!({ "response": { "achievements": items } }).to_string()
}

/// Bytes read and written by this process so far, as Windows counts them.
fn disk_counters() -> (u64, u64) {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters};
    use windows::Win32::System::Threading::IO_COUNTERS;
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the pseudo-handle of the current process is always valid; the out
    // pointer is to a live, writable struct.
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) }.expect("process I/O counters");
    (counters.ReadTransferCount, counters.WriteTransferCount)
}

/// What the interface asked for and was sent back.
#[derive(Default)]
struct Ipc {
    commands: Mutex<BTreeMap<String, (u64, u64)>>,
}

impl Ipc {
    /// One command, measured as Tauri sends its answer: the JSON of the value, or the
    /// error text.
    fn call<T: Serialize>(&self, name: &str, result: Result<T>) -> Result<T> {
        let bytes = match &result {
            Ok(v) => serde_json::to_vec(v).map(|b| b.len()).unwrap_or(0),
            Err(e) => serde_json::to_vec(&e.to_string()).map(|b| b.len()).unwrap_or(0),
        } as u64;
        let mut commands = self.commands.lock().unwrap();
        let entry = commands.entry(name.to_string()).or_default();
        entry.0 += 1;
        entry.1 += bytes;
        result
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Counters {
    net_sent: u64,
    net_received: u64,
    net_requests: u64,
    disk_read: u64,
    disk_written: u64,
    ipc_commands: u64,
    ipc_events: u64,
}

impl Counters {
    fn minus(self, earlier: Counters) -> Counters {
        Counters {
            net_sent: self.net_sent - earlier.net_sent,
            net_received: self.net_received - earlier.net_received,
            net_requests: self.net_requests - earlier.net_requests,
            disk_read: self.disk_read - earlier.disk_read,
            disk_written: self.disk_written - earlier.disk_written,
            ipc_commands: self.ipc_commands - earlier.ipc_commands,
            ipc_events: self.ipc_events - earlier.ipc_events,
        }
    }

    fn json(&self) -> Value {
        json!({
            "network": self.net_sent + self.net_received, "netSent": self.net_sent, "netReceived": self.net_received, "netRequests": self.net_requests,
            "disk": self.disk_read + self.disk_written, "diskRead": self.disk_read, "diskWritten": self.disk_written,
            "ipc": self.ipc_commands + self.ipc_events, "ipcCommands": self.ipc_commands, "ipcEvents": self.ipc_events,
        })
    }
}

struct Session {
    tmp: tempfile::TempDir,
    known: KnownDirs,
    steam: Arc<MockSteam>,
    net: Arc<CountingHttp>,
    secrets: Arc<MemorySecretStore>,
    ipc: Ipc,
    /// Which game is which, in the order they were added.
    ids: Vec<String>,
    saves: Vec<PathBuf>,
    steps: Vec<(String, Counters)>,
    mark: Counters,
}

impl Session {
    fn new() -> Session {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let known = KnownDirs {
            user_profile: Some(text(&home)),
            app_data: Some(text(&home.join("AppData").join("Roaming"))),
            local_app_data: Some(text(&home.join("AppData").join("Local"))),
            documents: Some(text(&home.join("Documents"))),
            public: Some(text(&tmp.path().join("Public"))),
            system_root: std::env::var("SystemRoot").ok(),
            ..Default::default()
        };
        let fake = Arc::new(FakeDrive::new());
        let steam = Arc::new(MockSteam::new());
        let net = Arc::new(CountingHttp::new(Arc::new(Router { google: fake, other: steam.clone() })));
        Session {
            tmp,
            known,
            steam,
            net,
            secrets: Arc::new(MemorySecretStore::default()),
            ipc: Ipc::default(),
            ids: Vec::new(),
            saves: Vec::new(),
            steps: Vec::new(),
            mark: Counters::default(),
        }
    }

    fn open(&self) -> Arc<AppCtx> {
        Arc::new(AppCtx::new(self.tmp.path().join("data"), self.known.clone(), self.net.clone(), self.secrets.clone()))
    }

    fn counters(&self, ctx: &AppCtx) -> Counters {
        let net = self.net.counts().total();
        let (disk_read, disk_written) = disk_counters();
        let commands: u64 = self.ipc.commands.lock().unwrap().values().map(|(_, b)| b).sum();
        let events: u64 = ctx.ipc_events.lock().unwrap().values().map(|(_, b)| b).sum();
        Counters { net_sent: net.sent, net_received: net.received, net_requests: net.requests, disk_read, disk_written, ipc_commands: commands, ipc_events: events }
    }

    /// Everything from here on is measured.
    fn begin(&mut self, ctx: &AppCtx) {
        self.net.reset();
        self.ipc.commands.lock().unwrap().clear();
        ctx.ipc_events.lock().unwrap().clear();
        self.mark = self.counters(ctx);
    }

    fn step(&mut self, ctx: &AppCtx, name: &str) {
        let now = self.counters(ctx);
        self.steps.push((name.to_string(), now.minus(self.mark)));
        self.mark = now;
    }

    /// Serve every Steam answer the library needs: artwork, the game icon, and each
    /// game's achievement list and icons.
    fn serve_steam(&self) {
        let cover = picture(1200, 1800, false);
        let hero = picture(3840, 1240, false);
        let logo = picture(1280, 720, true);
        let icon = picture(32, 32, false);
        let achievement_icon = picture(64, 64, false);
        for i in 0..GAMES {
            let app_id = FIRST_APP_ID + i as u32;
            let item = json!({ "response": { "store_items": [{ "success": 1, "appid": app_id, "name": format!("Reference Game {i}"),
                "assets": { "asset_url_format": format!("steam/apps/{app_id}/${{FILENAME}}?t=1777000000"), "community_icon": format!("{:040x}", app_id) } }] } });
            self.steam.on(&format!("%22appid%22%3A{app_id}"), 200, item.to_string());
            self.steam.on(&format!("steam/apps/{app_id}/library_600x900_2x.jpg"), 200, cover.clone());
            self.steam.on(&format!("steam/apps/{app_id}/library_hero.jpg"), 200, hero.clone());
            self.steam.on(&format!("steam/apps/{app_id}/logo.png"), 200, logo.clone());
            self.steam.on(&format!("apps/{app_id}/{:040x}.jpg", app_id), 200, icon.clone());
            self.steam.on(&format!("GetGameAchievements/v1/?appid={app_id}&"), 200, achievement_list(app_id));
            self.steam.on(&format!("apps/{app_id}/c{app_id}x"), 200, achievement_icon.clone());
            self.steam.on(&format!("apps/{app_id}/g{app_id}x"), 200, achievement_icon.clone());
        }
    }

    /// The library as the session finds it: 10 games, all matched to Steam with their
    /// achievements fetched, each with 10 MB of saves in 25 files, already backed up to
    /// Drive (twice, with one save changed in between), and the first game's
    /// achievement icons already seen once.
    fn set_up(&mut self) {
        self.serve_steam();
        let ctx = self.open();
        let settings = SettingsPatch {
            destination: Some(Destination::Gdrive),
            retention: Some(10),
            gdrive_client_id: Some(CLIENT_ID.into()),
            auto_artwork: Some(false),
            achievements: Some(true),
            ..Default::default()
        };
        ctx.update_settings(&settings).unwrap();
        self.secrets.set(SECRET_CLIENT_SECRET, CLIENT_SECRET).unwrap();
        self.secrets.set(SECRET_REFRESH_TOKEN, "refresh-1").unwrap();
        ctx.secrets_changed();
        ctx.start_achievement_worker();

        let roaming = PathBuf::from(self.known.app_data.clone().unwrap());
        let others = (GAME_BYTES - CHANGED_BYTES) / (FILES_PER_GAME - 1);
        for i in 0..GAMES {
            let saves = roaming.join("Reference Studio").join(format!("Reference Game {i}"));
            fs::create_dir_all(saves.join("profiles")).unwrap();
            for f in 0..FILES_PER_GAME {
                let (name, len) = if f == 0 { (CHANGED_FILE.to_string(), CHANGED_BYTES) } else { (format!("profiles/data{f:02}.bin"), others) };
                fs::write(saves.join(name), save_bytes((i * 100 + f) as u64, len)).unwrap();
            }
            self.saves.push(saves);
        }
        // Saves are written by a game well before they are backed up; Fireplace does not
        // remember the hash of a file touched in the last few seconds.
        std::thread::sleep(Duration::from_secs(4));
        for i in 0..GAMES {
            let saves = self.saves[i].clone();
            let exe = self.tmp.path().join("games").join(format!("Reference Game {i}")).join("game.exe");
            let game = ctx
                .add_game(&GameInput {
                    name: format!("Reference Game {i}"),
                    exe_path: exe.to_string_lossy().into_owned(),
                    save_folders: Some(vec![saves.to_string_lossy().into_owned()]),
                    ..Default::default()
                })
                .unwrap();
            ctx.apply_artwork(&game.id, FIRST_APP_ID + i as u32).unwrap();
            ctx.get_achievements(&game.id).unwrap();
            ctx.backup(&game.id, BackupKind::Manual).unwrap();
            // A second backup with one save changed, as a library in use would have.
            fs::write(saves.join("profiles").join("data01.bin"), save_bytes((i * 100 + 99) as u64, others)).unwrap();
            assert_eq!(ctx.backup(&game.id, BackupKind::Manual).unwrap().state, BackupState::Ok);
            self.ids.push(game.id);
        }
        let first = self.ids[0].clone();
        for item in ctx.get_achievements(&first).unwrap().items {
            assert!(ctx.get_achievement_icon(&first, &item.id, item.unlocked).unwrap().is_some());
        }
        settle(&ctx);
        assert_eq!(ctx.queued_count(), 0);
    }

    fn report(&self, ctx: &AppCtx, session: &str) -> Value {
        let total = self.steps.iter().fold(Counters::default(), |a, (_, c)| Counters {
            net_sent: a.net_sent + c.net_sent,
            net_received: a.net_received + c.net_received,
            net_requests: a.net_requests + c.net_requests,
            disk_read: a.disk_read + c.disk_read,
            disk_written: a.disk_written + c.disk_written,
            ipc_commands: a.ipc_commands + c.ipc_commands,
            ipc_events: a.ipc_events + c.ipc_events,
        });
        let hosts: serde_json::Map<String, Value> = self
            .net
            .counts()
            .hosts
            .iter()
            .map(|(h, c)| (h.clone(), json!({ "requests": c.requests, "sent": c.sent, "received": c.received })))
            .collect();
        let commands: serde_json::Map<String, Value> =
            self.ipc.commands.lock().unwrap().iter().map(|(n, (count, bytes))| (n.clone(), json!({ "count": count, "bytes": bytes }))).collect();
        json!({
            "session": session,
            "total": total.json(),
            "steps": self.steps.iter().map(|(n, c)| json!({ "step": n, "counters": c.json() })).collect::<Vec<_>>(),
            "hosts": hosts,
            "commands": commands,
            "events": ctx.ipc_events.lock().unwrap().iter().map(|(n, (count, bytes))| (n.clone(), json!({ "count": count, "bytes": bytes }))).collect::<serde_json::Map<String, Value>>(),
            "artFilesOfOneGame": art_sizes(&self.tmp.path().join("data").join("artwork").join(&self.ids[0])),
        })
    }
}

/// The web view loading one image over the `fireplace-art` protocol (with its version,
/// as the interface's URLs always carry one). Counted by `AppCtx::media_response`.
fn image(ctx: &AppCtx, path: &str) {
    let response = ctx.media_response("GET", path, Some("r=1"));
    assert_eq!(response.status, 200, "{path}");
}

fn art_sizes(dir: &Path) -> Value {
    let mut out = serde_json::Map::new();
    for entry in fs::read_dir(dir).map(|r| r.flatten().collect::<Vec<_>>()).unwrap_or_default() {
        out.insert(entry.file_name().to_string_lossy().into_owned(), json!(entry.metadata().map(|m| m.len()).unwrap_or(0)));
    }
    Value::Object(out)
}

/// Wait until nothing is left running in the background: achievement refreshes,
/// uploads, a flush.
fn settle(ctx: &AppCtx) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let idle = ctx.achievement_pending.load(Ordering::SeqCst) == 0 && ctx.pending_work().is_none();
        if idle {
            // The achievement worker counts a job done only after finishing it, but give
            // a just-dequeued job a moment to land.
            std::thread::sleep(Duration::from_millis(50));
            if ctx.achievement_pending.load(Ordering::SeqCst) == 0 && ctx.pending_work().is_none() {
                return;
            }
        }
        assert!(Instant::now() < deadline, "background work never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Start the app on the library: what a launch does before the window has anything.
fn start(s: &mut Session) -> Arc<AppCtx> {
    let ctx = s.open();
    s.begin(&ctx);
    ctx.startup();
    // The real start also runs the artwork upgrade in the background (not spawned in
    // tests); on a library that is already up to date it should find nothing to do.
    assert_eq!(ctx.upgrade_media(), 0);
    s.ipc.call("get_state", Ok(ctx.state_for_ui())).unwrap();
    // The sidebar shows every game's small icon.
    for id in s.ids.clone() {
        image(&ctx, &format!("/art/{id}/icon"));
    }
    settle(&ctx);
    s.step(&ctx, "start");
    ctx
}

/// Change the one save, then press "Back up now" and let the game page reload its list.
fn change_and_back_up(s: &mut Session, ctx: &Arc<AppCtx>) {
    let changed = s.saves[0].join(CHANGED_FILE);
    fs::write(&changed, save_bytes(777, CHANGED_BYTES)).unwrap();
    // That write is the game's, not Fireplace's: it is not counted.
    s.mark = s.counters(ctx);
    let outcome = s.ipc.call("backup_now", ctx.backup(&s.ids[0], BackupKind::Manual)).unwrap();
    assert_eq!(outcome.state, BackupState::Ok, "{}", outcome.message);
    settle(ctx);
    s.step(ctx, "back up");
}

fn reference_session() -> Value {
    let mut s = Session::new();
    s.set_up();
    let ctx = start(&mut s);

    // A grid card is drawn under 400 device px wide on the reference display, so the
    // web view picks the 400x600 copy from the `srcset`.
    for id in s.ids.clone() {
        image(&ctx, &format!("/art/{id}/cover-small"));
    }
    s.step(&ctx, "view grid");

    for id in s.ids.clone().iter().take(GAME_PAGES) {
        // The banner is drawn under 1280 device px wide in the default 1240 px window.
        image(&ctx, &format!("/art/{id}/hero-small"));
        image(&ctx, &format!("/art/{id}/logo"));
        s.ipc.call("list_backups", ctx.list_backups(id)).unwrap();
        s.ipc.call("list_sessions", ctx.list_sessions(id)).unwrap();
        s.ipc.call("suggest_save_folders", ctx.suggest_save_folders(id)).unwrap();
        // The Overview tab's "Save protection" card (Batch E).
        s.ipc.call("save_folder_stats", ctx.save_folder_stats(id)).unwrap();
    }
    s.step(&ctx, "open 3 game pages");

    let first = s.ids[0].clone();
    let list = s.ipc.call("get_achievements", ctx.get_achievements(&first)).unwrap();
    assert_eq!(list.items.len(), ACHIEVEMENTS);
    for item in &list.items {
        let id: String = item.id.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        image(&ctx, &format!("/ach/{first}/{}/{id}", u8::from(item.unlocked)));
    }
    s.step(&ctx, "open the Achievements tab");

    // The Saves tab's timeline says what changed in each backup (Batch E).
    s.ipc.call("backup_changes", ctx.backup_changes(&first)).unwrap();
    s.step(&ctx, "open the Saves tab");

    change_and_back_up(&mut s, &ctx);
    reload_saves_tab(&mut s, &ctx, &first);

    let listed = ctx.list_backups(&first).unwrap();
    let previous = listed.backups.get(1).expect("an earlier backup").clone();
    assert!(!previous.pending);
    let restored = s.ipc.call("restore_backup", ctx.restore_backup(&first, &previous.id, true)).unwrap();
    assert_eq!(restored.files_written, FILES_PER_GAME as u64);
    settle(&ctx);
    // The restored folder holds exactly the earlier save again.
    assert_eq!(fs::read(s.saves[0].join(CHANGED_FILE)).unwrap(), save_bytes(0, CHANGED_BYTES));
    s.step(&ctx, "restore the previous backup");
    reload_saves_tab(&mut s, &ctx, &first);

    s.report(&ctx, "reference")
}

/// What the game page asks for when the game's backup status changes while its Saves
/// tab is open: the list, the save folders' sizes, and what changed per backup.
fn reload_saves_tab(s: &mut Session, ctx: &Arc<AppCtx>, id: &str) {
    s.ipc.call("list_backups", ctx.list_backups(id)).unwrap();
    s.ipc.call("save_folder_stats", ctx.save_folder_stats(id)).unwrap();
    s.ipc.call("backup_changes", ctx.backup_changes(id)).unwrap();
    s.step(ctx, "reload the backup list");
}

fn backup_only_session() -> Value {
    let mut s = Session::new();
    s.set_up();
    let ctx = start(&mut s);
    change_and_back_up(&mut s, &ctx);
    s.report(&ctx, "backup-only")
}

/// Runs one session; only ever started by [`reference_session_bytes`] in a process of its own.
#[test]
#[ignore = "started by reference_session_bytes in a child process"]
fn session_child() {
    let Ok(which) = std::env::var(CHILD_ENV) else { return };
    let report = match which.as_str() {
        "reference" => reference_session(),
        "backup-only" => backup_only_session(),
        other => panic!("unknown session {other}"),
    };
    println!("{RESULT_PREFIX}{report}");
}

fn run_child(session: &str) -> Value {
    let exe = std::env::current_exe().unwrap();
    let output = std::process::Command::new(exe)
        .args(["app::bytes_tests::session_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, session)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The runner prints the test's name on the same line, just before the result.
    let line = stdout.split(RESULT_PREFIX).nth(1).and_then(|rest| rest.lines().next()).unwrap_or_else(|| {
        panic!("the {session} session printed no result.\nstdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&output.stderr))
    });
    serde_json::from_str(line).unwrap()
}

fn mb(bytes: &Value) -> String {
    format!("{:.2} MB", bytes.as_u64().unwrap_or(0) as f64 / 1_000_000.0)
}

fn print_report(report: &Value) {
    println!("\n== {} session ==", report["session"].as_str().unwrap_or(""));
    println!("{:<30} {:>12} {:>9} {:>12} {:>12}", "step", "network", "requests", "disk", "ipc");
    for step in report["steps"].as_array().unwrap() {
        let c = &step["counters"];
        println!("{:<30} {:>12} {:>9} {:>12} {:>12}", step["step"].as_str().unwrap(), mb(&c["network"]), c["netRequests"], mb(&c["disk"]), mb(&c["ipc"]));
    }
    let t = &report["total"];
    println!("{:<30} {:>12} {:>9} {:>12} {:>12}", "TOTAL", mb(&t["network"]), t["netRequests"], mb(&t["disk"]), mb(&t["ipc"]));
    println!("{}", serde_json::to_string_pretty(report).unwrap());
}

#[test]
fn reference_session_bytes() {
    for session in ["reference", "backup-only"] {
        let report = run_child(session);
        print_report(&report);
        let total = &report["total"];
        // Sanity: the session really did move bytes on every channel it should.
        assert!(total["network"].as_u64().unwrap() > 0);
        assert!(total["disk"].as_u64().unwrap() > 0);
        assert!(total["ipc"].as_u64().unwrap() > 0);
    }
}
