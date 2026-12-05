//! The image protocol: what a URL may name, what comes back, and the upgrade of
//! artwork stored by earlier versions. Nothing here touches the network.

use super::media::{parse_media_path, MediaRoute};
use super::*;
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::oauth::MemorySecretStore;
use std::io::Cursor;

struct Rig {
    tmp: tempfile::TempDir,
    ctx: Arc<AppCtx>,
}

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), Arc::new(MockSteam::new()), Arc::new(MemorySecretStore::default())));
    ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
    Rig { tmp, ctx }
}

fn encode(img: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn cover_jpeg(w: u32, h: u32) -> Vec<u8> {
    encode(image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, 30, (y % 200) as u8]))), image::ImageFormat::Jpeg)
}

fn logo_rgba() -> image::RgbaImage {
    image::RgbaImage::from_fn(320, 120, |x, y| image::Rgba([250, (x % 256) as u8, 40, if (x / 16 + y / 16) % 2 == 0 { 0 } else { 255 }]))
}

impl Rig {
    fn add(&self, name: &str) -> Game {
        let exe = self.tmp.path().join("games").join(name).join("game.exe");
        self.ctx.add_game(&GameInput { name: name.into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() }).unwrap()
    }

    /// Artwork as version 0.1 stored it: PNG logo, no grid copy, no tint.
    fn legacy_art(&self, game: &Game) -> Artwork {
        let dir = self.ctx.art_dir(&game.id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("cover.jpg"), cover_jpeg(600, 900)).unwrap();
        fs::write(dir.join("hero.jpg"), cover_jpeg(1920, 620)).unwrap();
        fs::write(dir.join("logo.png"), encode(image::DynamicImage::ImageRgba8(logo_rgba()), image::ImageFormat::Png)).unwrap();
        let art = Artwork { source: "steam".into(), app_id: 70, name: game.name.clone(), cover: true, hero: true, logo: true, icon: false, icon_checked: true, rev: "v1".into(), tint: None };
        self.ctx.library.lock().unwrap().set_artwork(&game.id, Some(art)).unwrap().artwork.unwrap()
    }
}

#[test]
fn urls_name_exactly_one_stored_image_and_nothing_else() {
    let id = "0b9c2f7e-1d2a-4c55-9a51-2f8a4e0c1b3d";
    let art = |kind, small| Some(MediaRoute::Art { game: id.into(), kind, small });
    assert_eq!(parse_media_path(&format!("/art/{id}/cover")), art(art::ArtKind::Cover, false));
    assert_eq!(parse_media_path(&format!("/art/{id}/cover-small")), art(art::ArtKind::Cover, true));
    assert_eq!(parse_media_path(&format!("/art/{id}/hero-small")), art(art::ArtKind::Hero, true));
    assert_eq!(parse_media_path(&format!("/art/{id}/hero")), art(art::ArtKind::Hero, false));
    assert_eq!(parse_media_path(&format!("/art/{id}/logo")), art(art::ArtKind::Logo, false));
    assert_eq!(parse_media_path(&format!("/art/{id}/icon")), art(art::ArtKind::Icon, false));
    assert_eq!(parse_media_path(&format!("/own/{id}/cover")), Some(MediaRoute::OwnCover { game: id.into() }));
    assert_eq!(parse_media_path(&format!("/own/{id}/icon")), Some(MediaRoute::ExeIcon { game: id.into() }));
    assert_eq!(
        parse_media_path(&format!("/ach/{id}/1/NEW%20ACH%C3%A9")),
        Some(MediaRoute::Achievement { game: id.into(), unlocked: true, id: "NEW ACHé".into() })
    );
    assert_eq!(parse_media_path(&format!("/ach/{id}/0/CH1")), Some(MediaRoute::Achievement { game: id.into(), unlocked: false, id: "CH1".into() }));
    let long = "A".repeat(129);
    for bad in [
        "".to_string(),
        "/".to_string(),
        "art/x/cover".to_string(),
        format!("/art/{id}/thumbnail"),
        format!("/art/{id}/achievement"),
        format!("/art/{id}/banner"),
        format!("/art/{id}/logo-small"),
        format!("/art/{id}/icon-small"),
        format!("/art/{id}/cover-grid"),
        format!("/art/{id}/cover/extra"),
        format!("/art/{id}"),
        "/art/../cover".to_string(),
        "/art/..%2F..%2Fsecrets/cover".to_string(),
        "/art/a.b/cover".to_string(),
        format!("/art/{}/cover", "a".repeat(65)),
        format!("/own/{id}/cover.jpg"),
        format!("/ach/{id}/2/CH1"),
        format!("/ach/{id}/1/"),
        format!("/ach/{id}/1/{long}"),
        format!("/ach/{id}/1/a%0Ab"),
        format!("/ach/{id}/1/%ZZ"),
        format!("/ach/{id}/1/%FF"),
        format!("/ach/{id}/1/CH1/x"),
        format!("/files/{id}/cover"),
    ] {
        assert_eq!(parse_media_path(&bad), None, "{bad}");
    }
}

#[test]
fn the_protocol_serves_stored_bytes_with_long_lived_caching() {
    let r = rig();
    let game = r.add("Old Game");
    r.legacy_art(&game);
    let path = |kind: &str| format!("/art/{}/{kind}", game.id);

    let cover = r.ctx.media_response("GET", &path("cover"), Some("r=v1"));
    assert_eq!(cover.status, 200);
    assert_eq!(cover.body, fs::read(r.ctx.art_dir(&game.id).join("cover.jpg")).unwrap(), "the stored bytes, as they are");
    assert!(cover.headers.contains(&("Content-Type", "image/jpeg")));
    assert!(cover.headers.contains(&("Cache-Control", "public, max-age=31536000, immutable")));
    assert!(cover.headers.contains(&("X-Content-Type-Options", "nosniff")));
    // Without a version the web view must ask again each time.
    assert!(r.ctx.media_response("GET", &path("cover"), None).headers.contains(&("Cache-Control", "no-cache")));
    // Not converted yet: the old PNG logo is served; the grid falls back to the cover.
    let logo = r.ctx.media_response("GET", &path("logo"), Some("r=v1"));
    assert!(logo.status == 200 && logo.headers.contains(&("Content-Type", "image/png")));
    assert_eq!(r.ctx.media_response("GET", &path("cover-small"), Some("r=v1")).body, cover.body);
    assert_eq!(r.ctx.media_response("GET", &path("logo-small"), Some("r=v1")).status, 404);

    // Kinds the game does not have, games that do not exist, other methods.
    assert_eq!(r.ctx.media_response("GET", &path("icon"), Some("r=v1")).status, 404);
    assert_eq!(r.ctx.media_response("GET", "/art/00000000-0000-0000-0000-000000000000/cover", Some("r=v1")).status, 404);
    assert_eq!(r.ctx.media_response("GET", "/art/../../library.json", None).status, 404);
    assert_eq!(r.ctx.media_response("POST", &path("cover"), Some("r=v1")).status, 405);
    let missing = r.ctx.media_response("GET", &path("icon"), Some("r=v1"));
    assert!(missing.body.is_empty() && missing.headers.contains(&("Cache-Control", "no-store")), "a miss is never cached");

    // The flag decides, not the file: a cleared match serves nothing even if a file lingered.
    r.ctx.library.lock().unwrap().set_artwork(&game.id, None).unwrap();
    assert_eq!(r.ctx.media_response("GET", &path("cover"), Some("r=v1")).status, 404);
}

#[test]
fn artwork_from_earlier_versions_is_upgraded_once_and_looks_the_same() {
    let r = rig();
    let game = r.add("Old Game");
    let before = r.legacy_art(&game);
    let dir = r.ctx.art_dir(&game.id);

    assert_eq!(r.ctx.upgrade_media(), 1);
    let after = r.ctx.game(&game.id).unwrap().artwork.unwrap();
    assert_eq!(after.rev, before.rev, "same pictures, same URLs");
    assert!(after.tint.as_deref().is_some_and(|t| t.starts_with('#') && t.len() == 7));
    assert_eq!(Artwork { tint: None, ..after.clone() }, before, "only the tint was added");
    assert!(!dir.join("logo.png").exists(), "the old PNG goes once the new file is written");
    let logo = r.ctx.media_response("GET", &format!("/art/{}/logo", game.id), Some("r=v1"));
    let old_png = encode(image::DynamicImage::ImageRgba8(logo_rgba()), image::ImageFormat::Png);
    assert!(logo.body.len() <= old_png.len(), "never larger than before");
    let mime = if image::guess_format(&logo.body).unwrap() == image::ImageFormat::WebP { "image/webp" } else { "image/png" };
    assert!(logo.headers.contains(&("Content-Type", mime)));
    assert_eq!(image::load_from_memory(&logo.body).unwrap().to_rgba8(), logo_rgba(), "lossless: the same pixels");
    let grid = image::load_from_memory(&fs::read(dir.join("cover-400.jpg")).unwrap()).unwrap();
    assert_eq!((grid.width(), grid.height()), (400, 600));
    let hero = image::load_from_memory(&r.ctx.media_response("GET", &format!("/art/{}/hero-small", game.id), Some("r=v1")).body).unwrap();
    assert_eq!((hero.width(), hero.height()), (1280, 413));

    // Nothing left to do the second time.
    assert_eq!(r.ctx.upgrade_media(), 0);

    // A logo that is already as small as it gets, or will not decode, keeps its bytes.
    let other = r.add("Small Logo");
    r.legacy_art(&other);
    let tiny = encode(image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(64, 32, image::Rgba([9, 9, 9, 0]))), image::ImageFormat::Png);
    fs::write(r.ctx.art_dir(&other.id).join("logo.png"), &tiny).unwrap();
    r.ctx.upgrade_media();
    let served = r.ctx.media_response("GET", &format!("/art/{}/logo", other.id), Some("r=v1")).body;
    assert!(served.len() <= tiny.len());
    let broken = r.add("Broken Logo");
    r.legacy_art(&broken);
    fs::write(r.ctx.art_dir(&broken.id).join("logo.png"), b"not a png").unwrap();
    r.ctx.upgrade_media();
    assert_eq!(r.ctx.media_response("GET", &format!("/art/{}/logo", broken.id), Some("r=v1")).body, b"not a png");
}

#[test]
fn a_users_own_cover_is_served_and_tints_the_page() {
    let r = rig();
    let game = r.add("Own Cover");
    let picked = r.tmp.path().join("picked.png");
    let red = image::RgbImage::from_fn(300, 450, |x, _| if x < 100 { image::Rgb([160, 20, 30]) } else { image::Rgb([8, 8, 8]) });
    image::DynamicImage::ImageRgb8(red).save(&picked).unwrap();
    let game = r.ctx.set_cover_from(&game.id, &picked).unwrap();
    let tint = game.cover_tint.clone().expect("worked out when the cover was picked");
    assert!(u8::from_str_radix(&tint[1..3], 16).unwrap() > 200, "{tint}");
    let own = r.ctx.media_response("GET", &format!("/own/{}/cover", game.id), Some(&format!("f={}", game.cover_file)));
    assert_eq!((own.status, own.body.len() as u64), (200, fs::metadata(r.ctx.data_dir.join("covers").join(&game.cover_file)).unwrap().len()));

    // A cover set by an earlier version gets its tint in the upgrade.
    r.ctx.library.lock().unwrap().set_cover_tint(&game.id, &game.cover_file, None).unwrap();
    assert_eq!(r.ctx.upgrade_media(), 1);
    assert_eq!(r.ctx.game(&game.id).unwrap().cover_tint, Some(tint));

    // Clearing the cover clears its tint; and a library file pointing the cover at
    // another file is not followed.
    assert_eq!(r.ctx.clear_cover(&game.id).unwrap().cover_tint, None);
    assert_eq!(r.ctx.media_response("GET", &format!("/own/{}/cover", game.id), None).status, 404);
    r.ctx.library.lock().unwrap().set_cover(&game.id, "..\\library.json").unwrap();
    assert_eq!(r.ctx.media_response("GET", &format!("/own/{}/cover", game.id), None).status, 404);
}

#[test]
fn the_executable_icon_is_served_from_where_it_was_extracted_to() {
    let r = rig();
    let game = r.add("Icon Game");
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let png = art::extract_exe_icon_png(&Path::new(&system_root).join("notepad.exe")).expect("notepad has an icon");
    let cached = r.ctx.icon_path(&game.id);
    fs::create_dir_all(cached.parent().unwrap()).unwrap();
    fs::write(&cached, &png).unwrap();
    let icon = r.ctx.media_response("GET", &format!("/own/{}/icon", game.id), Some("v=1"));
    assert_eq!(icon.status, 200);
    assert!(icon.headers.contains(&("Content-Type", "image/png")));
    assert_eq!(icon.body, png);
    // A game whose executable is not there (and so has no icon): nothing.
    let other = r.add("No Exe");
    assert_eq!(r.ctx.media_response("GET", &format!("/own/{}/icon", other.id), Some("v=1")).status, 404);
}
