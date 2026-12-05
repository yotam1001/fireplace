//! Artwork tests. Steam is `MockSteam`; nothing here touches the network.

use super::*;
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::artwork::{is_allowed_url, ASSET_BASE};
use fireplace_core::oauth::MemorySecretStore;
use std::io::Cursor;

const BG3: u32 = 1086940;

struct Rig {
    tmp: tempfile::TempDir,
    ctx: Arc<AppCtx>,
    steam: Arc<MockSteam>,
}

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let steam = Arc::new(MockSteam::new());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), steam.clone(), Arc::new(MemorySecretStore::default())));
    Rig { tmp, ctx, steam }
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(width, height, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// A logo: opaque in the middle, transparent around it.
fn png(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(width, height, |x, _| image::Rgba([255, 255, 255, if x > width / 4 && x < width * 3 / 4 { 255 } else { 0 }]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn decode(data_url: &str) -> image::DynamicImage {
    use base64::Engine;
    let (_, b64) = data_url.split_once("base64,").unwrap();
    image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap()
}

fn fixed(app_id: u32, file: &str) -> String {
    format!("steam/apps/{app_id}/{file}")
}

impl Rig {
    fn add(&self, name: &str) -> Game {
        let exe = self.tmp.path().join("games").join(name.replace(':', "")).join("game.exe");
        self.ctx.add_game(&GameInput { name: name.into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() }).unwrap()
    }

    fn game(&self, id: &str) -> Game {
        self.ctx.game(id).unwrap()
    }

    fn auto(&self, on: bool) {
        self.ctx.update_settings(&SettingsPatch { auto_artwork: Some(on), ..Default::default() }).unwrap();
    }

    /// Wait until the artwork worker has nothing queued and nothing in hand.
    fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.ctx.artwork_pending.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < deadline, "the artwork worker never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(self.ctx.artwork_jobs.lock().unwrap());
    }

    fn wait_for_art(&self, id: &str) -> Artwork {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(art) = self.game(id).artwork {
                return art;
            }
            assert!(Instant::now() < deadline, "artwork never arrived");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Steam as it answers for Baldur's Gate 3: search results, and all three images
    /// under the fixed names.
    fn serve_bg3(&self) {
        self.steam.on_search("Baldur", &[(2378500, "Baldur's Gate 3 - Digital Deluxe Edition DLC"), (BG3, "Baldur's Gate 3"), (2956320, "Baldur's Gate 3 Toolkit Data")]);
        self.steam.on(&fixed(BG3, "library_600x900_2x.jpg"), 200, jpeg(1200, 1800));
        self.steam.on(&fixed(BG3, "library_hero.jpg"), 200, jpeg(3840, 1240));
        self.steam.on(&fixed(BG3, "logo.png"), 200, png(1280, 720));
        self.steam.on(&fixed(BG3, "capsule_231x87.jpg"), 200, jpeg(231, 87));
    }
}

#[test]
fn a_new_game_gets_its_steam_artwork_by_itself() {
    let r = rig();
    r.serve_bg3();
    // The store's item lookup lists the cover under a hashed folder, as newer games have it.
    let listed = serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": BG3, "name": "Baldur's Gate 3",
        "assets": { "asset_url_format": format!("steam/apps/{BG3}/${{FILENAME}}?t=1777363040"), "library_capsule_2x": "3dd8/library_capsule_2x.jpg" } }] } });
    r.steam.on("GetItems", 200, listed.to_string());
    r.steam.on("3dd8/library_capsule_2x.jpg", 200, jpeg(1200, 1800));

    let added = r.add("Baldurs Gate III");
    assert_eq!(added.artwork, None, "adding does not wait for artwork");
    let art = r.wait_for_art(&added.id);
    assert_eq!((art.source.as_str(), art.app_id, art.name.as_str()), ("steam", BG3, "Baldur's Gate 3"));
    assert!(art.cover && art.hero && art.logo && !art.rev.is_empty());

    // Stored images are this app's own re-encodings, at the sizes it uses.
    let cover = decode(&r.ctx.get_art(&added.id, "cover").unwrap().unwrap());
    assert_eq!((cover.width(), cover.height()), (600, 900));
    let hero = r.ctx.get_art(&added.id, "hero").unwrap().unwrap();
    assert!(hero.starts_with("data:image/jpeg;base64,"));
    assert_eq!((decode(&hero).width(), decode(&hero).height()), (1920, 620));
    let logo = r.ctx.get_art(&added.id, "logo").unwrap().unwrap();
    assert!(logo.starts_with("data:image/webp;base64,") || logo.starts_with("data:image/png;base64,"), "logos are stored losslessly");
    assert!(decode(&logo).to_rgba8().pixels().any(|p| p[3] == 0), "the logo keeps its transparency");
    // The library grid gets a smaller copy of the cover; the page is tinted from the hero.
    let grid = decode(&r.ctx.get_art(&added.id, "cover-small").unwrap().unwrap());
    assert_eq!((grid.width(), grid.height()), (400, 600));
    assert!(art.tint.as_deref().is_some_and(|t| t.len() == 7 && t.starts_with('#')), "{:?}", art.tint);
    let dir = r.ctx.data_dir.join("artwork").join(&added.id);
    let mut files: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    let logo_file = files.pop().unwrap();
    assert!(logo_file == "logo.webp" || logo_file == "logo-opt.png", "{logo_file}");
    assert_eq!(files, vec!["cover-400.jpg", "cover.jpg", "hero-1280.jpg", "hero.jpg"]);
    assert_ne!(fs::read(dir.join("cover.jpg")).unwrap(), jpeg(1200, 1800), "not the downloaded bytes");
    assert!(r.ctx.get_art(&added.id, "banner").is_err());

    // What left the machine: a title, an app id, and image requests to Steam. Nothing else.
    r.settle();
    let requests = r.steam.requests();
    assert_eq!(requests[0].url, "https://store.steampowered.com/api/storesearch/?term=Baldurs+Gate+III&l=english&cc=US");
    assert!(requests[1].url.starts_with("https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json="));
    assert!(requests[2].url.ends_with("/3dd8/library_capsule_2x.jpg?t=1777363040"), "the listed cover is tried first: {}", requests[2].url);
    for request in &requests {
        assert!(is_allowed_url(&request.url), "{}", request.url);
        assert_eq!(request.method, "GET");
        assert!(request.body.is_none());
        assert_eq!(request.headers.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["Accept"]);
        assert!(request.max_body.is_some(), "every response is size-capped");
        let tmp = r.tmp.path().to_string_lossy().to_lowercase();
        assert!(!request.url.to_lowercase().contains(&tmp) && !request.url.contains(&added.id));
    }
    assert_eq!(r.steam.count("capsule_231x87"), 0, "no thumbnails are fetched unless the user is browsing results");
}

#[test]
fn an_uncertain_match_is_left_for_the_user() {
    let r = rig();
    r.serve_bg3();
    // "Baldur's Gate" (the 1998 game) is not "Baldur's Gate 3".
    let added = r.add("Baldur's Gate");
    r.settle();
    assert_eq!(r.steam.count("storesearch"), 1);
    assert_eq!(r.steam.urls().len(), 1, "no artwork was downloaded on a guess");
    assert_eq!(r.game(&added.id).artwork, None);
    assert!(!r.ctx.data_dir.join("artwork").exists());

    // A title Steam has never heard of.
    let nonsense = r.add("Zzqxjv Xyzzy");
    r.settle();
    assert_eq!(r.game(&nonsense.id).artwork, None);
}

#[test]
fn automatic_lookups_fail_silently_and_never_touch_the_game() {
    let r = rig();
    r.serve_bg3();
    r.steam.set_offline(true);
    let offline = r.add("Baldur's Gate 3");
    r.settle();
    assert_eq!(r.game(&offline.id).artwork, None);
    assert_eq!(r.game(&offline.id).last_backup, None, "no error is recorded anywhere");
    r.steam.set_offline(false);

    // Rate limited at the search, then at the images.
    let r = rig();
    r.steam.on("storesearch", 429, "");
    let limited = r.add("Baldur's Gate 3");
    r.settle();
    assert_eq!(r.game(&limited.id).artwork, None);

    let r = rig();
    r.steam.on_search("Baldur", &[(BG3, "Baldur's Gate 3")]);
    r.steam.on("store_item_assets", 429, "");
    let limited = r.add("Baldur's Gate 3");
    r.settle();
    assert_eq!(r.game(&limited.id).artwork, None);
    assert_eq!(r.steam.count("store_item_assets"), 1, "it stops asking once rate limited");
    assert!(!r.ctx.data_dir.join("artwork").join(&limited.id).exists());
}

#[test]
fn with_automatic_artwork_off_nothing_is_requested_until_the_user_asks() {
    let r = rig();
    r.serve_bg3();
    r.auto(false);
    let added = r.add("Baldur's Gate 3");
    r.settle();
    assert_eq!(r.ctx.match_all_artwork(), 0);
    r.settle();
    assert!(r.steam.urls().is_empty(), "no automatic request of any kind: {:?}", r.steam.urls());
    assert_eq!(r.game(&added.id).artwork, None);

    // Searching by hand still works: results with previews as data URLs.
    r.steam.on(&fixed(2956320, "capsule_231x87.jpg"), 200, vec![7u8; 1024 * 1024 + 1]); // over the preview cap
    let found = r.ctx.search_artwork("Baldur's Gate 3").unwrap();
    assert_eq!(found.iter().map(|m| m.app_id).collect::<Vec<_>>(), vec![2378500, BG3, 2956320]);
    assert_eq!(found[1].name, "Baldur's Gate 3");
    let preview = found[1].thumbnail.as_deref().unwrap();
    assert!(preview.starts_with("data:image/jpeg;base64,"));
    assert_eq!(decode(preview).width(), 231);
    assert_eq!(found[2].thumbnail, None, "an oversized or missing preview is simply absent");
    assert!(r.ctx.search_artwork("   ").unwrap().is_empty());

    // Applying by hand.
    let applied = r.ctx.apply_artwork(&added.id, BG3).unwrap();
    let first = applied.artwork.unwrap();
    assert!(first.cover && first.hero && first.logo);
    assert_eq!(first.name, "Baldur's Gate 3", "with no name from Steam, the library's is kept");
    let again = r.ctx.apply_artwork(&added.id, BG3).unwrap().artwork.unwrap();
    assert_ne!(first.rev, again.rev, "rev changes whenever the images are written");
    assert!(r.ctx.apply_artwork(&added.id, 0).is_err());
    assert!(r.ctx.apply_artwork("no-such-game", BG3).is_err());

    // Clearing removes the files and the record.
    let cleared = r.ctx.clear_artwork(&added.id).unwrap();
    assert_eq!(cleared.artwork, None);
    assert_eq!(r.ctx.get_art(&added.id, "cover").unwrap(), None);
    assert!(!r.ctx.data_dir.join("artwork").join(&added.id).exists());
}

#[test]
fn missing_images_fall_back_and_bad_ones_are_never_stored() {
    let r = rig();
    r.auto(false);
    let game = r.add("Older Game");
    // Only the small cover exists; the hero is missing; the "logo" is an error page;
    // the large cover answers with a redirect to somewhere else.
    r.steam.redirect(&fixed(70, "library_600x900_2x.jpg"), "https://evil.example/cover.jpg");
    r.steam.on(&fixed(70, "library_600x900.jpg"), 200, jpeg(600, 900));
    r.steam.on(&fixed(70, "logo.png"), 200, "<html>Not here</html>");
    let art = r.ctx.apply_artwork(&game.id, 70).unwrap().artwork.unwrap();
    assert_eq!((art.cover, art.hero, art.logo), (true, false, false));
    assert_eq!(art.name, "Older Game");
    assert!(r.ctx.get_art(&game.id, "cover").unwrap().is_some());
    assert_eq!(r.ctx.get_art(&game.id, "hero").unwrap(), None);
    assert_eq!(r.ctx.get_art(&game.id, "logo").unwrap(), None);
    for (file, _) in art::LOGO_FILES {
        assert!(!r.ctx.data_dir.join("artwork").join(&game.id).join(file).exists(), "{file}");
    }
    assert!(r.steam.urls().iter().all(|u| is_allowed_url(u)), "the redirect was not followed");

    // Last resort: only the wide store header exists.
    r.steam.on(&fixed(71, "header.jpg"), 200, jpeg(460, 215));
    let art = r.ctx.apply_artwork(&game.id, 71).unwrap().artwork.unwrap();
    assert_eq!((art.app_id, art.cover, art.hero), (71, true, false));
    let cover = decode(&r.ctx.get_art(&game.id, "cover").unwrap().unwrap());
    assert_eq!((cover.width(), cover.height()), (460, 215));
    // The order tried: listed/fixed portrait covers first, the header last.
    let tried: Vec<String> = r.steam.urls().into_iter().filter(|u| u.contains("/apps/71/")).collect();
    assert_eq!(tried[0], format!("{ASSET_BASE}steam/apps/71/library_600x900_2x.jpg"));
    assert_eq!(tried[2], format!("{ASSET_BASE}steam/apps/71/header.jpg"));

    // Nothing at all: a clear error, and the artwork already stored is left as it was.
    let error = r.ctx.apply_artwork(&game.id, 72).unwrap_err().to_string();
    assert_eq!(error, "Steam has no artwork for that game.");
    assert_eq!(r.game(&game.id).artwork.unwrap().app_id, 71);
}

#[test]
fn manual_requests_report_why_they_failed() {
    let r = rig();
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    r.steam.set_offline(true);
    assert!(r.ctx.search_artwork("Baldur's Gate 3").unwrap_err().to_string().contains("internet connection"));
    assert!(r.ctx.apply_artwork(&game.id, BG3).unwrap_err().to_string().contains("internet connection"));
    r.steam.set_offline(false);
    r.steam.on("storesearch", 429, "");
    assert!(r.ctx.search_artwork("Baldur's Gate 3").unwrap_err().to_string().contains("limiting requests"));
    r.steam.on("store_item_assets", 429, "");
    assert!(r.ctx.apply_artwork(&game.id, BG3).unwrap_err().to_string().contains("limiting requests"));
    assert_eq!(r.game(&game.id).artwork, None);
}

#[test]
fn switching_automatic_artwork_on_catches_up_and_removal_cleans_up() {
    let r = rig();
    r.serve_bg3();
    r.steam.on_search("Hades", &[(1145360, "Hades")]);
    r.steam.on(&fixed(1145360, "library_600x900_2x.jpg"), 200, jpeg(600, 900));
    r.auto(false);
    let bg3 = r.add("Baldur's Gate 3 (GOG) v4.1.1");
    let hades = r.add("Hades");
    let unknown = r.add("My Own Prototype");
    r.settle();
    assert!(r.steam.urls().is_empty());

    // Turning the setting on looks up every game that has no artwork yet.
    r.auto(true);
    assert_eq!(r.wait_for_art(&bg3.id).app_id, BG3);
    assert_eq!(r.wait_for_art(&hades.id).app_id, 1145360);
    r.settle();
    assert_eq!(r.game(&unknown.id).artwork, None);
    assert!(r.steam.urls().iter().any(|u| u.contains("term=Baldur%27s+Gate+3&")), "release noise is not sent: {:?}", r.steam.urls());

    // Asking again only looks at the games still without artwork.
    let before = r.steam.count("storesearch");
    assert_eq!(r.ctx.match_all_artwork(), 1);
    r.settle();
    assert_eq!(r.steam.count("storesearch"), before + 1);

    // Removing a game removes its artwork from disk.
    let dir = r.ctx.data_dir.join("artwork").join(&bg3.id);
    assert!(dir.join("cover.jpg").is_file());
    r.ctx.remove_game(&bg3.id).unwrap();
    assert!(!dir.exists());
    assert!(r.ctx.data_dir.join("artwork").join(&hades.id).join("cover.jpg").is_file(), "only that game's");
}

/// The whole path against Steam's real servers: add a game, get its banner.
/// Needs internet: `cargo test -p fireplace -- --ignored live`.
#[test]
#[ignore = "needs internet"]
fn live_adding_baldurs_gate_3_fetches_its_artwork() {
    let tmp = tempfile::tempdir().unwrap();
    let http = Arc::new(fireplace_core::http::UreqClient::new());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), http, Arc::new(MemorySecretStore::default())));
    let add = |name: &str| {
        let exe = tmp.path().join("games").join(name).join("game.exe");
        ctx.add_game(&GameInput { name: name.into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() }).unwrap()
    };
    let bg3 = add("Baldurs Gate 3");
    let old = add("Half-Life");
    let nonsense = add("Zzqxjv Nonsense Game Xyzzy");
    let deadline = Instant::now() + Duration::from_secs(90);
    while ctx.game(&bg3.id).unwrap().artwork.is_none() || ctx.game(&old.id).unwrap().artwork.is_none() {
        assert!(Instant::now() < deadline, "artwork did not arrive");
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(3));
    let art = ctx.game(&bg3.id).unwrap().artwork.unwrap();
    assert_eq!((art.app_id, art.name.as_str()), (BG3, "Baldur's Gate 3"));
    assert!(art.cover && art.hero && art.logo, "{art:?}");
    let cover = decode(&ctx.get_art(&bg3.id, "cover").unwrap().unwrap());
    assert_eq!((cover.width(), cover.height()), (600, 900));
    assert!(decode(&ctx.get_art(&bg3.id, "hero").unwrap().unwrap()).width() >= 1200);
    assert_eq!(ctx.game(&old.id).unwrap().artwork.unwrap().app_id, 70);
    assert_eq!(ctx.game(&nonsense.id).unwrap().artwork, None);

    let found = ctx.search_artwork("Hollow Knight").unwrap();
    assert!(found.len() > 1 && found.len() <= 8);
    assert!(found.iter().any(|m| m.name == "Hollow Knight" && m.thumbnail.as_deref().is_some_and(|t| t.starts_with("data:image/jpeg;base64,"))));
    assert!(ctx.search_artwork("zzqxjv nonsense game xyzzy").unwrap().is_empty());
    assert_eq!(ctx.apply_artwork(&nonsense.id, 999_999_999).unwrap_err().to_string(), "Steam has no artwork for that game.");
}

#[test]
fn a_rate_limit_or_outage_stops_the_whole_batch_until_later() {
    let r = rig();
    r.serve_bg3();
    r.steam.on_search("Hades", &[(1145360, "Hades")]);
    r.steam.on(&fixed(1145360, "library_600x900_2x.jpg"), 200, jpeg(600, 900));
    r.auto(false);
    let games: Vec<Game> = ["Baldur's Gate 3", "Hades", "Third Game", "Fourth Game", "Fifth Game"].iter().map(|n| r.add(n)).collect();

    // Steam starts limiting requests. Turning the setting on queues all five games...
    r.steam.set_offline(true);
    r.auto(true);
    r.settle();
    // ...but only the first is asked about; the rest are dropped, not hammered one by one.
    assert_eq!(r.steam.count("storesearch"), 1, "{:?}", r.steam.urls());
    assert!(games.iter().all(|g| r.game(&g.id).artwork.is_none() && !r.game(&g.id).artwork_checked));

    // Later (here: the next time a game is added) the ones left behind are tried again.
    r.steam.set_offline(false);
    let sixth = r.add("Sixth Game");
    r.settle();
    assert_eq!(r.game(&games[0].id).artwork.unwrap().app_id, BG3);
    assert_eq!(r.game(&games[1].id).artwork.unwrap().app_id, 1145360);
    assert_eq!(r.steam.count("storesearch"), 1 + 6);
    // Games Steam has given a definite "no" for are not asked about again by themselves.
    assert!(r.game(&sixth.id).artwork_checked && r.game(&games[2].id).artwork_checked);
    let before = r.steam.count("storesearch");
    r.add("Seventh Game");
    r.settle();
    assert_eq!(r.steam.count("storesearch"), before + 1, "only the new game");

    // The same at start-up: only games never answered for are retried.
    let r = rig();
    r.auto(false);
    let waiting = r.add("Baldur's Gate 3");
    r.ctx.update_settings(&SettingsPatch { auto_artwork: Some(true), ..Default::default() }).unwrap();
    r.settle();
    assert!(r.game(&waiting.id).artwork_checked, "asked once, no match (nothing is served yet)");
    r.serve_bg3();
    r.ctx.startup();
    r.settle();
    assert_eq!(r.steam.count("storesearch"), 1, "a definite answer is not asked for again at every start");
}

#[test]
fn a_rate_limit_in_the_middle_of_one_game_stops_there() {
    let r = rig();
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    r.steam.on(&fixed(BG3, "library_600x900_2x.jpg"), 200, jpeg(600, 900));
    r.steam.on(&fixed(BG3, "library_hero.jpg"), 429, "");
    r.steam.on(&fixed(BG3, "logo.png"), 200, png(640, 360));
    let error = r.ctx.apply_artwork(&game.id, BG3).unwrap_err().to_string();
    assert!(error.contains("limiting requests"), "{error}");
    assert_eq!(r.steam.count("logo.png"), 0, "no further requests after the rate limit");
    assert_eq!(r.game(&game.id).artwork, None);
    assert!(!r.ctx.data_dir.join("artwork").join(&game.id).exists(), "nothing half-stored");
}

#[test]
fn a_background_match_never_overrides_what_the_user_did_meanwhile() {
    let r = rig();
    r.serve_bg3();
    r.steam.on(&fixed(70, "library_600x900_2x.jpg"), 200, jpeg(600, 900));
    r.auto(false);
    let game = r.add("Baldur's Gate 3");

    // A background match begins (it has seen the artwork as unset)...
    let seen = r.ctx.artwork_epoch(&game.id);
    // ...and while it downloads, the user picks something else by hand.
    r.ctx.apply_artwork(&game.id, 70).unwrap();
    let late = r.ctx.store_artwork(&r.game(&game.id), BG3, Some("Baldur's Gate 3"), Some(seen));
    assert!(late.is_err());
    assert_eq!(r.game(&game.id).artwork.unwrap().app_id, 70, "the user's choice stands");

    // Or the user clears the artwork while a match is downloading: it stays cleared.
    let seen = r.ctx.artwork_epoch(&game.id);
    r.ctx.clear_artwork(&game.id).unwrap();
    assert!(r.ctx.store_artwork(&r.game(&game.id), BG3, None, Some(seen)).is_err());
    assert_eq!(r.game(&game.id).artwork, None);
    assert!(!r.ctx.data_dir.join("artwork").join(&game.id).exists());
    // And having been cleared by hand, it is not matched again by itself.
    r.auto(true);
    r.ctx.startup();
    r.settle();
    assert_eq!(r.game(&game.id).artwork, None);

    // With nothing in between, the same call goes through.
    let untouched = r.add("Hades");
    let seen = r.ctx.artwork_epoch(&untouched.id);
    assert!(r.ctx.store_artwork(&untouched, BG3, None, Some(seen)).is_ok());
}

#[test]
fn games_with_a_cover_of_their_own_are_not_looked_up() {
    let r = rig();
    r.serve_bg3();
    r.auto(false);
    let own_cover = r.add("Baldur's Gate 3");
    let plain = r.add("Unknown Game");
    r.ctx.library.lock().unwrap().set_cover(&own_cover.id, "picked-by-user.jpg").unwrap();
    r.ctx.update_settings(&SettingsPatch { auto_artwork: Some(true), ..Default::default() }).unwrap();
    r.settle();
    assert_eq!(r.steam.count("storesearch"), 1, "only the game without a cover: {:?}", r.steam.urls());
    assert_eq!(r.game(&own_cover.id).artwork, None);
    assert_eq!(r.ctx.match_all_artwork(), 1);
    r.settle();
    assert_eq!(r.game(&own_cover.id).artwork, None);
    assert!(r.game(&plain.id).artwork_checked);
    // Asked for by hand it still works.
    assert!(r.ctx.apply_artwork(&own_cover.id, BG3).is_ok());
}

const ICON_HASH: &str = "d866cae7ea1e471fdbc206287111f1b642373bd9";

fn icon_url_part(app_id: u32) -> String {
    format!("steamcommunity/public/images/apps/{app_id}/{ICON_HASH}.jpg")
}

/// The item lookup answering with a `community_icon` (and nothing else of note).
fn serve_icon_lookup(r: &Rig, app_id: u32) {
    let answer = serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": app_id, "name": "Listed", "assets": { "community_icon": ICON_HASH } }] } });
    r.steam.on(&format!("%22appid%22%3A{app_id}%7D"), 200, answer.to_string());
}

#[test]
fn the_small_game_icon_is_fetched_with_the_artwork_and_cleared_with_it() {
    let r = rig();
    r.serve_bg3();
    serve_icon_lookup(&r, BG3);
    // Served as a PNG here, so that the stored file can be seen to be this app's own encoding.
    r.steam.on(&icon_url_part(BG3), 200, png(32, 32));
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    let art = r.ctx.apply_artwork(&game.id, BG3).unwrap().artwork.unwrap();
    assert!(art.cover && art.icon && art.icon_checked);
    let icon = r.ctx.get_art(&game.id, "icon").unwrap().expect("the icon");
    assert!(icon.starts_with("data:image/jpeg;base64,"));
    let decoded = decode(&icon);
    assert_eq!((decoded.width(), decoded.height()), (32, 32), "kept at the size Steam serves; never enlarged");
    let dir = r.ctx.data_dir.join("artwork").join(&game.id);
    let stored = fs::read(dir.join("icon.jpg")).unwrap();
    assert!(stored.starts_with(&[0xFF, 0xD8]) && stored != png(32, 32), "decoded and written out again as a JPEG, not the downloaded bytes");
    let asked: Vec<String> = r.steam.urls().into_iter().filter(|u| u.contains("/steamcommunity/public/images/apps/")).collect();
    assert_eq!(asked, vec![format!("https://cdn.akamai.steamstatic.com/{}", icon_url_part(BG3))]);
    assert!(r.steam.urls().iter().all(|u| is_allowed_url(u)));
    assert_eq!(serde_json::to_value(r.game(&game.id).artwork.unwrap()).unwrap()["icon"], true);

    // Cleared with the rest; removed with the game.
    r.ctx.clear_artwork(&game.id).unwrap();
    assert_eq!(r.ctx.get_art(&game.id, "icon").unwrap(), None);
    assert!(!dir.exists());
    r.ctx.apply_artwork(&game.id, BG3).unwrap();
    assert!(dir.join("icon.jpg").is_file());
    r.ctx.remove_game(&game.id).unwrap();
    assert!(!dir.exists());

    // The automatic match brings the icon too.
    r.auto(true);
    let auto = r.add("Baldur's Gate 3");
    assert!(r.wait_for_art(&auto.id).icon);
}

#[test]
fn a_missing_or_unusable_icon_never_fails_the_artwork() {
    // No icon named by Steam.
    let r = rig();
    r.serve_bg3();
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    r.steam.on("GetItems", 200, serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": BG3, "name": "Baldur's Gate 3", "assets": {} }] } }).to_string());
    let art = r.ctx.apply_artwork(&game.id, BG3).unwrap().artwork.unwrap();
    assert!(art.cover && !art.icon && art.icon_checked, "Steam answered: there is none");
    assert_eq!(r.ctx.get_art(&game.id, "icon").unwrap(), None);

    // Named, but the file is missing / too large / not an image / behind a redirect / rate limited.
    for (what, status, body) in [
        ("missing", 404u16, Vec::new()),
        ("too large", 200, vec![7u8; 256 * 1024 + 1]),
        ("not an image", 200, b"<html>oops</html>".to_vec()),
        ("rate limited", 429, Vec::new()),
    ] {
        let r = rig();
        r.serve_bg3();
        serve_icon_lookup(&r, BG3);
        r.steam.on(&icon_url_part(BG3), status, body);
        r.auto(false);
        let game = r.add("Baldur's Gate 3");
        let art = r.ctx.apply_artwork(&game.id, BG3).unwrap_or_else(|e| panic!("{what}: the apply failed: {e}")).artwork.unwrap();
        assert!(art.cover && art.hero && art.logo && !art.icon, "{what}");
        assert!(!r.ctx.data_dir.join("artwork").join(&game.id).join("icon.jpg").exists(), "{what}");
    }
    let r = rig();
    r.serve_bg3();
    serve_icon_lookup(&r, BG3);
    r.steam.redirect(&icon_url_part(BG3), "https://evil.example/icon.jpg");
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    assert!(!r.ctx.apply_artwork(&game.id, BG3).unwrap().artwork.unwrap().icon);
    assert!(r.steam.urls().iter().all(|u| is_allowed_url(u)), "the redirect was not followed");

    // An unexpectedly big picture is shrunk to icon size (and a small one is never enlarged, as above).
    let r = rig();
    r.serve_bg3();
    serve_icon_lookup(&r, BG3);
    r.steam.on(&icon_url_part(BG3), 200, jpeg(600, 600));
    r.auto(false);
    let game = r.add("Baldur's Gate 3");
    assert!(r.ctx.apply_artwork(&game.id, BG3).unwrap().artwork.unwrap().icon);
    let shrunk = decode(&r.ctx.get_art(&game.id, "icon").unwrap().unwrap());
    assert_eq!((shrunk.width(), shrunk.height()), (256, 256));
}

#[test]
fn games_matched_before_icons_existed_get_theirs_in_the_background() {
    let r = rig();
    r.auto(false);
    // (Achievement summaries are a separate background job; keep it out of the request counts.)
    r.ctx.update_settings(&SettingsPatch { achievements: Some(false), ..Default::default() }).unwrap();
    // Three games as an earlier version left them: Steam artwork, no icon, never asked.
    let old = |name: &str, app_id: u32| {
        let game = r.add(name);
        let art = Artwork { source: "steam".into(), app_id, name: name.into(), cover: true, hero: false, logo: false, icon: false, icon_checked: false, rev: "old".into(), tint: None };
        r.ctx.library.lock().unwrap().set_artwork(&game.id, Some(art)).unwrap();
        game
    };
    let (a, b, none) = (old("Game A", 11), old("Game B", 12), old("Game C", 13));
    let unmatched = r.add("Unmatched Game");
    serve_icon_lookup(&r, 11);
    serve_icon_lookup(&r, 12);
    r.steam.on(&icon_url_part(11), 200, jpeg(32, 32));
    r.steam.on(&icon_url_part(12), 200, jpeg(32, 32));
    r.steam.on("%22appid%22%3A13%7D", 200, serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": 13, "assets": {} }] } }).to_string());

    // With automatic artwork off, nothing is fetched.
    r.ctx.startup();
    r.settle();
    assert!(r.steam.urls().is_empty(), "{:?}", r.steam.urls());

    // Switched on: the icons arrive, `rev` changes so the interface reloads, and the
    // rest of the artwork is left as it was.
    r.auto(true);
    r.settle();
    for game in [&a, &b] {
        let art = r.game(&game.id).artwork.unwrap();
        assert!(art.icon && art.icon_checked && art.cover && art.rev != "old", "{art:?}");
        assert!(r.ctx.get_art(&game.id, "icon").unwrap().is_some());
    }
    let art = r.game(&none.id).artwork.unwrap();
    assert!(!art.icon && art.icon_checked && art.rev == "old", "Steam has none for it: noted, nothing else changed");
    assert_eq!(r.steam.count("images/apps/"), 2);
    assert!(r.steam.urls().iter().all(|u| !u.contains("Game+") && !u.contains("Game%20A")), "only app ids were sent");
    let _ = unmatched;

    // The next start has nothing left to do for them.
    let before = r.steam.urls().len();
    r.ctx.startup();
    r.settle();
    assert_eq!(r.steam.urls().len(), before, "everything has had its definite answer");

    // Steam limiting requests stops the whole batch, and the games stay owed.
    let r = rig();
    r.auto(false);
    let owed: Vec<Game> = (0..4)
        .map(|i| {
            let game = r.add(&format!("Owed {i}"));
            let art = Artwork { source: "steam".into(), app_id: 100 + i, name: "x".into(), cover: true, hero: false, logo: false, icon: false, icon_checked: false, rev: "old".into(), tint: None };
            r.ctx.library.lock().unwrap().set_artwork(&game.id, Some(art)).unwrap();
            game
        })
        .collect();
    r.steam.on("GetItems", 429, "");
    r.auto(true);
    r.settle();
    assert_eq!(r.steam.count("GetItems"), 1, "{:?}", r.steam.urls());
    assert!(owed.iter().all(|g| !r.game(&g.id).artwork.unwrap().icon_checked));
    // A game whose match has been cleared in the meantime gets nothing written.
    let game = &owed[0];
    r.ctx.clear_artwork(&game.id).unwrap();
    assert_eq!(r.ctx.backfill_icon(game, 100), AutoMatch::Unavailable);
    assert_eq!(r.game(&game.id).artwork, None);
}
