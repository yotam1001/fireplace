//! Bytes moved for images and state, before and after Batch B (R3 image protocol, R4
//! smaller artwork, R8 state deltas), over the plan's reference session:
//! 10 Steam-matched games (cover, hero, logo, icon), 40 achievements each; start, view
//! the grid, open 3 game pages, open one Achievements tab, change one save, back up,
//! restore the previous backup.
//!
//! "Before" is what v0.1 sent for the same pictures: base64 data URLs in IPC answers
//! (600x900 cover in the grid, PNG logo) and the whole `AppState` on every change.
//! "After" is the protocol's binary bodies (with their headers) and the delta events.
//! Results are printed (`cargo test media_bytes -- --nocapture`) and recorded in
//! `docs/bytes-media.md`.
//!
//! The images are synthetic unless `FIREPLACE_MEDIA_SAMPLES` names a folder of real
//! Steam downloads (`<app id>\library_600x900_2x.jpg`, `library_hero.jpg`, `logo.png`),
//! which then go through the app's real download pipeline.

use super::*;
use fireplace_core::achievements::SteamAchievement;
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::oauth::MemorySecretStore;
use std::io::Cursor;

const GAMES: usize = 10;
const ACHIEVEMENTS: usize = 40;
const PAGES_OPENED: usize = 3;

/// Base64 data URL as it crossed IPC: a JSON string.
fn data_url_bytes(mime: &str, bytes: &[u8]) -> u64 {
    (art::data_url(mime, bytes).len() + 2) as u64
}

fn encode(img: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// Something like a picture: soft gradients, shapes and a little grain, so the encoders
/// see neither flat colour nor pure noise.
fn picture(w: u32, h: u32, seed: u32) -> image::RgbImage {
    let mut state = seed.wrapping_mul(2654435761).max(1);
    image::RgbImage::from_fn(w, h, |x, y| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let grain = (state % 13) as i32 - 6;
        let fx = x as f32 / w as f32;
        let fy = y as f32 / h as f32;
        let ring = (((fx - 0.5).powi(2) + (fy - 0.4).powi(2)).sqrt() * 18.0 + seed as f32).sin();
        let c = |base: f32, k: f32| ((base + k * ring * 60.0 + grain as f32).clamp(0.0, 255.0)) as u8;
        image::Rgb([c(40.0 + 150.0 * fx, 1.0), c(30.0 + 90.0 * fy, -0.6), c(70.0 + 60.0 * (1.0 - fx), 0.4)])
    })
}

/// A wordmark-like logo: solid shapes with soft edges on transparency.
fn logo(w: u32, h: u32, seed: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(w, h, |x, y| {
        let col = !(x / 23 + seed).is_multiple_of(5);
        let row = y > h / 4 && y < h * 3 / 4;
        let edge = ((x % 23) as i32 - 11).unsigned_abs().min(11) * 23;
        let a = if col && row { 255u8.saturating_sub(edge.saturating_sub(200) as u8) } else { 0 };
        image::Rgba([240, (180 + seed * 7 % 60) as u8, (60 + y % 40) as u8, a])
    })
}

/// What Steam would have sent for one game.
struct Downloaded {
    cover: Vec<u8>,
    hero: Vec<u8>,
    logo: Vec<u8>,
}

fn downloads() -> (Vec<Downloaded>, &'static str) {
    if let Some(dir) = std::env::var("FIREPLACE_MEDIA_SAMPLES").ok().filter(|d| !d.is_empty()) {
        let mut found: Vec<Downloaded> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter_map(|e| {
                let d = e.path();
                Some(Downloaded { cover: fs::read(d.join("library_600x900_2x.jpg")).ok()?, hero: fs::read(d.join("library_hero.jpg")).ok()?, logo: fs::read(d.join("logo.png")).ok()? })
            })
            .collect();
        found.truncate(GAMES);
        assert_eq!(found.len(), GAMES, "{dir} should hold {GAMES} games");
        return (found, "real Steam artwork");
    }
    let synthetic = (0..GAMES as u32)
        .map(|i| Downloaded {
            cover: encode(image::DynamicImage::ImageRgb8(picture(1200, 1800, i + 1)), image::ImageFormat::Jpeg),
            hero: encode(image::DynamicImage::ImageRgb8(picture(3840, 1240, i + 50)), image::ImageFormat::Jpeg),
            logo: encode(image::DynamicImage::ImageRgba8(logo(1280, 720, i)), image::ImageFormat::Png),
        })
        .collect();
    (synthetic, "synthetic artwork")
}

#[derive(Default, Debug, Clone, Copy)]
struct Bytes {
    ipc: u64,
    disk_read: u64,
}

impl std::ops::AddAssign for Bytes {
    fn add_assign(&mut self, o: Bytes) {
        self.ipc += o.ipc;
        self.disk_read += o.disk_read;
    }
}

fn pct(before: u64, after: u64) -> f64 {
    100.0 * (1.0 - after as f64 / before.max(1) as f64)
}

#[test]
fn reference_session_media_and_state_bytes() {
    let (downloaded, kind) = downloads();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let known = KnownDirs { user_profile: Some(text(&home)), app_data: Some(text(&home.join("AppData").join("Roaming"))), ..Default::default() };
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known, Arc::new(MockSteam::new()), Arc::new(MemorySecretStore::default())));
    let dest = tmp.path().join("dest");
    fs::create_dir_all(&dest).unwrap();
    ctx.update_settings(&SettingsPatch {
        auto_artwork: Some(false),
        destination: Some(Destination::Local),
        local_folder: Some(text(&dest)),
        ..Default::default()
    })
    .unwrap();

    // ---- the library, as v0.1 stored it --------------------------------------------
    let mut games = Vec::new();
    for (i, d) in downloaded.iter().enumerate() {
        let saves = home.join("AppData").join("Roaming").join(format!("Studio {i}"));
        fs::create_dir_all(&saves).unwrap();
        // 10 MB of saves in 25 files.
        for f in 0..25 {
            let body: Vec<u8> = (0..400_000u32).map(|b| (b.wrapping_mul(31).wrapping_add(f * 7 + i as u32) % 251) as u8).collect();
            fs::write(saves.join(format!("slot{f}.sav")), body).unwrap();
        }
        let exe = tmp.path().join("games").join(format!("Game {i}")).join("game.exe");
        let game = ctx
            .add_game(&GameInput { name: format!("Reference Game {i}"), exe_path: text(&exe), save_folders: Some(vec![text(&saves)]), ..Default::default() })
            .unwrap();
        let dir = ctx.art_dir(&game.id);
        fs::create_dir_all(&dir).unwrap();
        let cover = art::reencode(&d.cover, art::ArtKind::Cover).expect("cover");
        let hero = art::reencode(&d.hero, art::ArtKind::Hero).expect("hero");
        // v0.1 kept the same logo pixels as PNG.
        let logo_pixels = image::load_from_memory(&art::reencode(&d.logo, art::ArtKind::Logo).expect("logo")).unwrap();
        let logo_png = encode(image::DynamicImage::ImageRgba8(logo_pixels.to_rgba8()), image::ImageFormat::Png);
        let icon = encode(image::DynamicImage::ImageRgb8(picture(32, 32, i as u32 + 90)), image::ImageFormat::Jpeg);
        fs::write(dir.join("cover.jpg"), &cover).unwrap();
        fs::write(dir.join("hero.jpg"), &hero).unwrap();
        fs::write(dir.join(art::LEGACY_LOGO_FILE), &logo_png).unwrap();
        fs::write(dir.join("icon.jpg"), &icon).unwrap();
        let app_id = 1000 + i as u32;
        let art = Artwork { source: "steam".into(), app_id, name: format!("Reference Game {i}"), cover: true, hero: true, logo: true, icon: true, icon_checked: true, rev: "a1b2c3d4".into(), tint: None };
        let mut library = ctx.library.lock().unwrap();
        library.set_artwork(&game.id, Some(art)).unwrap();
        library.set_achievements(&game.id, Some(fireplace_core::model::AchievementSummary { total: ACHIEVEMENTS as u32, unlocked: 12, updated_at: iso(Utc::now()), completed_at: None })).unwrap();
        library.record_session(&game.id, Utc::now() - chrono::Duration::days(i as i64), 3600 * (i as u64 + 1)).unwrap();
        drop(library);
        // Steam's achievement list and its icons, as fetched earlier.
        let ach_dir = ctx.data_dir.join("achievements").join(app_id.to_string());
        fs::create_dir_all(ach_dir.join("icons")).unwrap();
        let items: Vec<SteamAchievement> = (0..ACHIEVEMENTS)
            .map(|a| SteamAchievement {
                id: format!("ACH_{a}"),
                name: format!("Achievement {a}"),
                description: "Do the thing".into(),
                hidden: false,
                percent: Some(12.5),
                icon: Some(format!("c{i}x{a:02}aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg")),
                icon_gray: Some(format!("g{i}x{a:02}aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg")),
            })
            .collect();
        for a in &items {
            // Steam's achievement icons are 64x64 JPEGs, kept as this app re-encoded them.
            let jpeg = art::reencode(&encode(image::DynamicImage::ImageRgb8(picture(64, 64, a.id.len() as u32 + i as u32)), image::ImageFormat::Jpeg), art::ArtKind::AchievementIcon).unwrap();
            fs::write(ach_dir.join("icons").join(format!("{}.jpg", a.icon.as_ref().unwrap())), &jpeg).unwrap();
        }
        let list = serde_json::json!({ "fetchedAt": iso(Utc::now()), "items": items });
        fs::write(ach_dir.join("list.json"), list.to_string()).unwrap();
        games.push(ctx.game(&game.id).unwrap());
    }
    let art_file = |g: &Game, file: &str| fs::read(ctx.art_dir(&g.id).join(file)).unwrap();

    // ---- before: the same views through v0.1's data URLs ----------------------------
    let ach_icon = |g: &Game, a: usize| ctx.achievement_icon_bytes(&g.id, &format!("ACH_{a}"), true).unwrap().expect("icon");
    let old = |mime: &str, b: &[u8]| Bytes { ipc: data_url_bytes(mime, b), disk_read: b.len() as u64 };
    let mut before_grid = Bytes::default();
    for g in &games {
        before_grid += old("image/jpeg", &art_file(g, "cover.jpg"));
        before_grid += old("image/jpeg", &art_file(g, "icon.jpg"));
    }
    let mut before_pages = Bytes::default();
    for g in &games[..PAGES_OPENED] {
        // The cover was already in the interface's cache from the grid.
        before_pages += old("image/jpeg", &art_file(g, "hero.jpg"));
        before_pages += old("image/png", &art_file(g, art::LEGACY_LOGO_FILE));
    }
    let mut before_ach = Bytes::default();
    for a in 0..ACHIEVEMENTS {
        before_ach += old("image/jpeg", &ach_icon(&games[0], a));
    }

    // ---- the one-time upgrade --------------------------------------------------------
    let stored_before: u64 = games.iter().map(|g| dir_size(&ctx.art_dir(&g.id))).sum();
    let upgrade_read: u64 = games.iter().map(|g| (art_file(g, art::LEGACY_LOGO_FILE).len() + art_file(g, "cover.jpg").len() + art_file(g, "hero.jpg").len()) as u64).sum();
    assert_eq!(ctx.upgrade_media(), GAMES);
    let stored_after: u64 = games.iter().map(|g| dir_size(&ctx.art_dir(&g.id))).sum();
    let logo_now = |g: &Game| art::LOGO_FILES.iter().find_map(|(f, _)| fs::read(ctx.art_dir(&g.id).join(f)).ok()).unwrap();
    let upgrade_written: u64 = games.iter().map(|g| (logo_now(g).len() + art_file(g, art::GRID_COVER_FILE).len() + art_file(g, art::SMALL_HERO_FILE).len()) as u64).sum();
    let games: Vec<Game> = games.iter().map(|g| ctx.game(&g.id).unwrap()).collect();

    // ---- after: the same views through the protocol --------------------------------
    let fetch = |path: String| {
        let response = ctx.media_response("GET", &path, Some("r=a1b2c3d4"));
        assert_eq!(response.status, 200, "{path}");
        let headers: usize = response.headers.iter().map(|(k, v)| k.len() + v.len() + 4).sum();
        Bytes { ipc: (response.body.len() + headers) as u64, disk_read: response.body.len() as u64 }
    };
    let mut after_grid = Bytes::default();
    for g in &games {
        // A ~190 px card at up to 2x picks the 400 px copy.
        after_grid += fetch(format!("/art/{}/cover-small", g.id));
        after_grid += fetch(format!("/art/{}/icon", g.id));
    }
    // The reference display: the default 1240 px window at 1x or 1.25x, so the page's
    // banner is drawn under 1280 device pixels wide and its cover under 400.
    let mut after_pages = Bytes::default();
    // A dense display (1.5x and up, or a maximised window): the full-size banner and cover.
    let mut after_pages_dense = Bytes::default();
    for g in &games[..PAGES_OPENED] {
        after_pages += fetch(format!("/art/{}/hero-small", g.id));
        after_pages += fetch(format!("/art/{}/logo", g.id));
        after_pages_dense += fetch(format!("/art/{}/hero", g.id));
        after_pages_dense += fetch(format!("/art/{}/logo", g.id));
        after_pages_dense += fetch(format!("/art/{}/cover", g.id));
    }
    let mut after_ach = Bytes::default();
    for a in 0..ACHIEVEMENTS {
        after_ach += fetch(format!("/ach/{}/1/ACH_{a}", games[0].id));
    }

    // ---- state: start, then a backup and a restore ----------------------------------
    let start = serde_json::to_vec(&ctx.state_for_ui()).unwrap().len() as u64;
    // The library is already backed up.
    let id = games[0].id.clone();
    let first = ctx.backup(&id, BackupKind::Manual).unwrap().backup.expect("a backup");
    flush(&ctx);
    ctx.emitted.lock().unwrap().clear();
    let saves = PathBuf::from(&games[0].save_folders[0]);
    fs::write(saves.join("slot3.sav"), vec![7u8; 500_000]).unwrap();
    ctx.backup(&id, BackupKind::Manual).unwrap();
    flush(&ctx);
    ctx.restore_backup(&id, &first.id, true).unwrap();
    let emitted = ctx.emitted.lock().unwrap().clone();
    let state_before: u64 = start + emitted.iter().map(|e| e.whole_bytes as u64).sum::<u64>();
    let state_after: u64 = start + emitted.iter().map(|e| e.delta_bytes as u64).sum::<u64>();

    // ---- report -----------------------------------------------------------------------
    let images_before = before_grid.ipc + before_pages.ipc + before_ach.ipc;
    let images_after = after_grid.ipc + after_pages.ipc + after_ach.ipc;
    let ipc_before = images_before + state_before;
    let ipc_after = images_after + state_after;
    let disk_before = before_grid.disk_read + before_pages.disk_read + before_ach.disk_read;
    let disk_after = after_grid.disk_read + after_pages.disk_read + after_ach.disk_read;
    println!("\n== Batch B reference session ({kind}) ==");
    let row = |what: &str, b: u64, a: u64| println!("{what:<34} {b:>11} -> {a:>11}  ({:.1}% less)", pct(b, a));
    row("IPC  grid (10 covers + 10 icons)", before_grid.ipc, after_grid.ipc);
    row("IPC  3 game pages (hero + logo)", before_pages.ipc, after_pages.ipc);
    row("IPC  achievements tab (40 icons)", before_ach.ipc, after_ach.ipc);
    row("IPC  state (start + emits)", state_before, state_after);
    println!("     {} emits during backup + restore, {} delta events", emitted.len(), emitted.iter().map(|e| e.events).sum::<usize>());
    row("IPC  total", ipc_before, ipc_after);
    row("Disk image reads", disk_before, disk_after);
    let dense_images = images_after - after_pages.ipc + after_pages_dense.ipc;
    row("IPC  3 pages on a dense display", before_pages.ipc, after_pages_dense.ipc);
    row("IPC  total on a dense display", ipc_before, dense_images + state_after);
    println!("One-time upgrade: read {upgrade_read}, wrote {upgrade_written}; artwork on disk {stored_before} -> {stored_after}");

    // What this batch can promise for its own channels, whatever the pictures are.
    assert!(pct(images_before, images_after) >= 40.0, "images");
    assert!(dense_images < images_before, "never more than before, even on a dense display");
    assert!(pct(state_before, state_after) >= 75.0, "state");
    assert!(disk_after < disk_before, "disk");
}

fn flush(ctx: &Arc<AppCtx>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while ctx.queue.count() > 0 || !ctx.snapshot().uploading.is_empty() {
        let _ = ctx.flush_uploads();
        assert!(Instant::now() < deadline, "uploads never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir).map(|r| r.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0)
}
