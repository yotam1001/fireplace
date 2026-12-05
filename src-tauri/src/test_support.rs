//! Helpers shared by the app's tests: waiting, test images, and the usual app set-ups.

use super::*;
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::oauth::MemorySecretStore;
use std::io::Cursor;

pub(crate) fn wait_until(what: &str, done: impl FnMut() -> bool) {
    wait_until_within(Duration::from_secs(30), what, done)
}

pub(crate) fn wait_until_within(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub(crate) fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub(crate) fn encode(img: impl Into<image::DynamicImage>, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    img.into().write_to(&mut out, format).unwrap();
    out.into_inner()
}

pub(crate) fn jpeg(width: u32, height: u32) -> Vec<u8> {
    encode(image::RgbImage::from_fn(width, height, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])), image::ImageFormat::Jpeg)
}

/// The usual folders of a Windows user whose profile is `home`.
pub(crate) fn known_dirs(home: &Path) -> KnownDirs {
    KnownDirs {
        user_profile: Some(text(home)),
        app_data: Some(text(&home.join("AppData").join("Roaming"))),
        local_app_data: Some(text(&home.join("AppData").join("Local"))),
        documents: Some(text(&home.join("Documents"))),
        system_root: std::env::var("SystemRoot").ok(),
        ..Default::default()
    }
}

/// An app on `<tmp>\data` whose only network is `MockSteam`.
pub(crate) fn steam_app(known: impl FnOnce(&Path) -> KnownDirs) -> (tempfile::TempDir, Arc<AppCtx>, Arc<MockSteam>) {
    let tmp = tempfile::tempdir().unwrap();
    let steam = Arc::new(MockSteam::new());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known(tmp.path()), steam.clone(), Arc::new(MemorySecretStore::default())));
    (tmp, ctx, steam)
}

/// An app with one game whose "executable" is a copy of cmd.exe started with `args`,
/// so it can really be run, and one save folder under the user's Roaming folder.
pub(crate) struct GameRig {
    pub tmp: tempfile::TempDir,
    pub ctx: Arc<AppCtx>,
    pub http: Arc<dyn HttpClient>,
    pub secrets: Arc<MemorySecretStore>,
    pub known: KnownDirs,
    pub exe: PathBuf,
    pub saves: PathBuf,
    pub dest: PathBuf,
    pub id: String,
}

/// `local_folder`: back up to `dest` from the start (otherwise the destination is left
/// at its default, Google Drive, with nothing connected). Automatic artwork is off.
pub(crate) fn game_rig(name: &str, args: &str, http: Arc<dyn HttpClient>, local_folder: bool) -> GameRig {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let saves = home.join("AppData").join("Roaming").join("Studio").join(name);
    fs::create_dir_all(&saves).unwrap();
    fs::write(saves.join("slot1.sav"), b"level 1").unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    let game_dir = tmp.path().join("games").join(name);
    fs::create_dir_all(&game_dir).unwrap();
    let exe = game_dir.join("game.exe");
    fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();
    let known = known_dirs(&home);
    let secrets = Arc::new(MemorySecretStore::default());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known.clone(), http.clone(), secrets.clone()));
    let mut patch = SettingsPatch { auto_artwork: Some(false), ..Default::default() };
    if local_folder {
        patch.destination = Some(Destination::Local);
        patch.local_folder = Some(text(&dest));
    }
    ctx.update_settings(&patch).unwrap();
    let game = ctx
        .add_game(&GameInput { name: name.into(), exe_path: text(&exe), args: Some(args.into()), cwd: None, save_folders: Some(vec![text(&saves)]) })
        .unwrap();
    GameRig { tmp, ctx, http, secrets, known, exe, saves, dest, id: game.id }
}

impl GameRig {
    pub fn backups(&self) -> Vec<BackupSummary> {
        self.ctx.refresh_backups(&self.id).unwrap().backups
    }

    pub fn running(&self) -> bool {
        self.ctx.snapshot().running.contains(&self.id)
    }
}
