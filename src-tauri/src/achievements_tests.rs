//! Achievement and session-history tests. Steam is `MockSteam`; the "emulator" files
//! live in a temporary folder standing in for %APPDATA% and %PUBLIC%.

use super::*;
use fireplace_core::achievements::{unlock_locations, UnlockLocation, UnlockWatcher};
use fireplace_core::artwork::testing::MockSteam;
use fireplace_core::artwork::is_allowed_url;
use fireplace_core::model::{AchievementSummary, PopupCorner};
use fireplace_core::oauth::MemorySecretStore;
use std::io::Cursor;

const APP: u32 = 1086940;

struct Rig {
    tmp: tempfile::TempDir,
    ctx: Arc<AppCtx>,
    steam: Arc<MockSteam>,
    known: KnownDirs,
}

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let known = KnownDirs {
        app_data: Some(tmp.path().join("Roaming").to_string_lossy().into_owned()),
        public: Some(tmp.path().join("Public").to_string_lossy().into_owned()),
        system_root: std::env::var("SystemRoot").ok(),
        ..Default::default()
    };
    let steam = Arc::new(MockSteam::new());
    let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), known.clone(), steam.clone(), Arc::new(MemorySecretStore::default())));
    ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
    Rig { tmp, ctx, steam, known }
}

fn jpeg(side: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(side, side, |x, y| image::Rgb([(x * 3 % 256) as u8, (y * 5 % 256) as u8, 40]));
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

fn steam_answer() -> String {
    serde_json::json!({ "response": { "achievements": [
        { "internal_name": "CH1", "localized_name": "Chapter One", "localized_desc": "Finish the first chapter.", "icon": "colour1.jpg", "icon_gray": "grey1.jpg", "hidden": false, "player_percent_unlocked": "88.9" },
        { "internal_name": "CH2", "localized_name": "Chapter Two", "localized_desc": "Finish the second chapter.", "icon": "colour2.jpg", "icon_gray": "grey2.jpg", "hidden": false, "player_percent_unlocked": "41.0" },
        { "internal_name": "SECRET", "localized_name": "The Secret", "localized_desc": "Find what was hidden.", "icon": "colour3.jpg", "icon_gray": "grey3.jpg", "hidden": true, "player_percent_unlocked": "2.5" }
    ] } })
    .to_string()
}

impl Rig {
    /// A game matched to a Steam app (as artwork matching would leave it).
    fn game(&self, name: &str, app_id: Option<u32>) -> Game {
        let folder = self.tmp.path().join("games").join(name);
        fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("game.exe");
        fs::copy(std::env::var("ComSpec").unwrap(), &exe).unwrap();
        let game = self.ctx.add_game(&GameInput { name: name.into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        if let Some(app_id) = app_id {
            let art = Artwork { source: "steam".into(), app_id, name: name.into(), cover: true, hero: false, logo: false, icon: true, icon_checked: true, rev: "r1".into(), tint: None };
            self.ctx.library.lock().unwrap().set_artwork(&game.id, Some(art)).unwrap();
        }
        self.ctx.game(&game.id).unwrap()
    }

    fn locations(&self) -> Vec<UnlockLocation> {
        unlock_locations(&self.known)
    }

    /// Write one of the five unlock files (0 Goldberg, 1 GSE, 2 CODEX, 3 RUNE, 4 OnlineFix).
    fn put(&self, location: usize, app_id: u32, text: &str) {
        let path = self.locations()[location].path(app_id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn summary(&self, id: &str) -> Option<(u32, u32)> {
        self.ctx.game(id).unwrap().achievements.map(|s| (s.total, s.unlocked))
    }

    fn unlocked(&self) -> Vec<(String, String, String)> {
        self.ctx.unlocked_seen.lock().unwrap().iter().map(|e| (e.game_id.clone(), e.achievement.id.clone(), e.achievement.name.clone())).collect()
    }

    fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.ctx.achievement_pending.load(Ordering::SeqCst) > 0 {
            assert!(Instant::now() < deadline, "the achievement worker never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn achievements_join_steams_list_with_the_local_files_and_cache_a_summary() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    let game = r.game("Baldur's Gate 3", Some(APP));
    assert_eq!(game.achievements, None);
    // Two emulators have written files for this app.
    r.put(3, APP, "[CH1]\r\nAchieved=1\r\nCurProgress=0\r\nMaxProgress=0\r\nUnlockTime=1782649458\r\n\r\n[SteamAchievements]\r\n00000=CH1\r\nCount=1\r\n");
    r.put(4, APP, "[SECRET]\r\nachieved=true\r\ntimestamp=1783549233\r\n");

    let list = r.ctx.get_achievements(&game.id).unwrap();
    assert_eq!((list.app_id, list.source.as_deref(), list.error.clone()), (Some(APP), Some("RUNE, OnlineFix"), None));
    assert_eq!(list.items.iter().map(|a| (a.id.as_str(), a.unlocked)).collect::<Vec<_>>(), vec![("CH1", true), ("CH2", false), ("SECRET", true)]);
    assert_eq!(list.items[0].name, "Chapter One");
    assert_eq!(list.items[0].unlocked_at.as_deref(), Some("2026-06-28T12:24:18Z"));
    assert_eq!(list.items[0].global_percent, Some(88.9));
    assert!(list.items[2].hidden && list.items[2].name == "The Secret" && !list.items[2].description.is_empty(), "hidden ones come with their real text");
    assert_eq!(
        serde_json::to_value(&list.items[1]).unwrap(),
        serde_json::json!({ "id": "CH2", "name": "Chapter Two", "description": "Finish the second chapter.", "hidden": false, "unlocked": false, "unlockedAt": null, "globalPercent": 41.0, "progress": null })
    );

    // The summary is on the game, so state carries it without any work.
    assert_eq!(r.summary(&game.id), Some((3, 2)));
    let state = serde_json::to_value(r.ctx.snapshot()).unwrap();
    assert_eq!(state["games"][0]["achievements"]["total"], 3);
    assert_eq!(state["games"][0]["achievements"]["unlocked"], 2);
    assert!(state["games"][0]["achievements"]["updatedAt"].is_string());
    assert_eq!(state["settings"]["achievements"], true);

    // What went to Steam: the app id and a fixed language. No title, no path, no game id.
    let requests = r.steam.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url, format!("https://api.steampowered.com/IPlayerService/GetGameAchievements/v1/?appid={APP}&language=english"));
    for forbidden in ["Baldur", "Gate", game.id.as_str(), "Roaming", "Public", "game.exe"] {
        assert!(!requests[0].url.contains(forbidden), "{forbidden} was sent to Steam");
    }
    assert!(requests[0].body.is_none() && requests[0].headers.iter().all(|(n, _)| n == "Accept"));

    // Asked again, the list comes from disk; only the local files are read anew.
    r.put(4, APP, "[SECRET]\r\nachieved=true\r\ntimestamp=1783549233\r\n\r\n[CH2]\r\nachieved=true\r\ntimestamp=1783549999\r\n");
    let again = r.ctx.get_achievements(&game.id).unwrap();
    assert_eq!(r.steam.requests().len(), 1, "no second request within the list's lifetime");
    assert_eq!(again.items.iter().filter(|a| a.unlocked).count(), 3);
    assert_eq!(r.summary(&game.id), Some((3, 3)));

    // Refresh fetches again; a refresh that fails keeps the list it had.
    r.ctx.refresh_achievements(&game.id).unwrap();
    assert_eq!(r.steam.requests().len(), 2);
    r.steam.set_offline(true);
    let kept = r.ctx.refresh_achievements(&game.id).unwrap();
    assert_eq!(kept.items.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["Chapter One", "Chapter Two", "The Secret"]);
    assert_eq!(kept.error, None);
    // A new start of the app reads the same list from disk.
    let reopened = Arc::new(AppCtx::new(r.tmp.path().join("data"), r.known.clone(), r.steam.clone(), Arc::new(MemorySecretStore::default())));
    assert_eq!(reopened.get_achievements(&game.id).unwrap().items[0].name, "Chapter One");
    assert_eq!(reopened.game(&game.id).unwrap().achievements.map(|s| (s.total, s.unlocked)), Some((3, 3)), "the summary survives a restart");
}

#[test]
fn a_game_without_a_steam_match_or_without_files_or_without_steam() {
    let r = rig();
    // No Steam match: nothing is guessed, nothing is asked.
    let unmatched = r.game("Some Game", None);
    r.put(1, 555, r#"{"X": {"earned": true}}"#);
    let list = r.ctx.get_achievements(&unmatched.id).unwrap();
    assert_eq!((list.app_id, list.source.clone(), list.items.len()), (None, None, 0));
    assert!(list.error.unwrap().contains("no Steam match"));
    assert!(r.steam.urls().is_empty());
    assert_eq!(r.summary(&unmatched.id), None);
    assert_eq!(r.ctx.get_achievement_icon(&unmatched.id, "X", true).unwrap(), None);

    // A Steam list and no local file: everything locked, which is the normal state.
    r.steam.on(&format!("appid={APP}&"), 200, steam_answer());
    let fresh = r.game("Fresh Game", Some(APP));
    let list = r.ctx.get_achievements(&fresh.id).unwrap();
    assert_eq!((list.source.clone(), list.error.clone()), (None, None));
    assert!(list.items.len() == 3 && list.items.iter().all(|a| !a.unlocked));
    assert_eq!(r.summary(&fresh.id), Some((3, 0)));

    // Steam says the game has no achievements.
    r.steam.on("appid=70&", 200, r#"{"response":{}}"#);
    let none = r.game("Old Game", Some(70));
    let list = r.ctx.get_achievements(&none.id).unwrap();
    assert!(list.items.is_empty() && list.error.as_deref() == Some("Steam lists no achievements for this game."));
    assert_eq!(r.summary(&none.id), None);

    // A local file but Steam unreachable and nothing on disk: unlocks are shown by id.
    r.steam.set_offline(true);
    let offline = r.game("Offline Game", Some(4242));
    r.put(1, 4242, r#"{"ACH_A": {"earned": true, "earned_time": 1782649458}, "ACH_B": {"earned": false, "earned_time": 0}}"#);
    let list = r.ctx.get_achievements(&offline.id).unwrap();
    assert_eq!(list.source.as_deref(), Some("GSE Saves"));
    assert_eq!(list.items.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.unlocked)).collect::<Vec<_>>(), vec![("ACH_A", "ACH_A", true), ("ACH_B", "ACH_B", false)]);
    let error = list.error.unwrap();
    assert!(error.contains("names and descriptions are missing") && error.contains("internet connection"), "{error}");
    assert_eq!(r.summary(&offline.id), Some((2, 1)));
    // Neither Steam nor a file: an explanation, and no made-up summary.
    let nothing = r.game("Nothing Game", Some(4343));
    let list = r.ctx.get_achievements(&nothing.id).unwrap();
    assert!(list.items.is_empty() && list.source.is_none() && list.error.unwrap().contains("could not be fetched"));
    assert_eq!(r.summary(&nothing.id), None);
    assert!(r.ctx.get_achievements("no-such-game").is_err(), "an unknown game is still an error");
}

#[test]
fn with_achievements_switched_off_nothing_is_asked_and_nothing_is_read() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    r.steam.on("colour1.jpg", 200, jpeg(64));
    let game = r.game("Baldur's Gate 3", Some(APP));
    r.put(3, APP, "[CH1]\nAchieved=1\nUnlockTime=1782649458\n");
    r.ctx.update_settings(&SettingsPatch { achievements: Some(false), ..Default::default() }).unwrap();

    let list = r.ctx.get_achievements(&game.id).unwrap();
    assert!(list.items.is_empty() && list.source.is_none(), "nothing from the files: {list:?}");
    assert_eq!(list.error.as_deref(), Some("Achievements are switched off in Settings."));
    assert!(r.ctx.refresh_achievements(&game.id).unwrap().items.is_empty());
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "CH1", true).unwrap(), None);
    // The background paths do nothing either: start-up, the refresh queue, the watcher.
    r.ctx.startup();
    r.ctx.queue_achievement_refresh(vec![game.id.clone()]);
    r.settle();
    let stop = Arc::new(AtomicBool::new(false));
    r.ctx.watch_unlocks(&game.id, stop.clone());
    r.put(3, APP, "[CH1]\nAchieved=1\n[CH2]\nAchieved=1\n");
    stop.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(400));
    assert!(r.steam.urls().is_empty(), "requests were made: {:?}", r.steam.urls());
    assert!(r.unlocked().is_empty());
    assert_eq!(r.summary(&game.id), None);
    assert!(!r.ctx.data_dir.join("achievements").exists());

    // Switched back on, it works.
    r.ctx.update_settings(&SettingsPatch { achievements: Some(true), ..Default::default() }).unwrap();
    assert_eq!(r.ctx.get_achievements(&game.id).unwrap().items.iter().filter(|a| a.unlocked).count(), 2);
}

#[test]
fn icons_are_fetched_once_reencoded_and_served_from_disk() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    r.steam.on("colour1.jpg", 200, jpeg(256));
    r.steam.on("grey1.jpg", 200, jpeg(64));
    r.steam.on("colour2.jpg", 200, "<html>not an image</html>");
    r.steam.on("grey2.jpg", 200, vec![7u8; 1024 * 1024 + 1]);
    r.steam.redirect("colour3.jpg", "https://evil.example/icon.jpg");
    let game = r.game("Baldur's Gate 3", Some(APP));
    // Before the list is known there is no icon to name, and no request is made for one.
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "CH1", true).unwrap(), None);
    assert!(r.steam.urls().is_empty());
    r.ctx.get_achievements(&game.id).unwrap();

    let colour = r.ctx.get_achievement_icon(&game.id, "ch1", true).unwrap().expect("the colour icon");
    assert!(colour.starts_with("data:image/jpeg;base64,"));
    let grey = r.ctx.get_achievement_icon(&game.id, "CH1", false).unwrap().expect("the grey icon");
    assert_ne!(colour, grey);
    let asked: Vec<String> = r.steam.urls().into_iter().filter(|u| u.contains("/images/apps/")).collect();
    assert_eq!(
        asked,
        vec![
            format!("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/{APP}/colour1.jpg"),
            format!("https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/{APP}/grey1.jpg"),
        ]
    );
    // Stored re-encoded and no larger than the app shows them.
    let stored = fs::read(r.ctx.data_dir.join("achievements").join(APP.to_string()).join("icons").join("colour1.jpg.jpg")).unwrap();
    assert_ne!(stored, jpeg(256), "not the downloaded bytes");
    let decoded = image::load_from_memory(&stored).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (128, 128));
    // Asked again: from disk, no request.
    let before = r.steam.urls().len();
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "CH1", true).unwrap().as_deref(), Some(colour.as_str()));
    assert_eq!(r.steam.urls().len(), before);

    // Not an image, too large, redirected elsewhere, unknown achievement: no icon, nothing stored.
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "CH2", true).unwrap(), None);
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "CH2", false).unwrap(), None);
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "SECRET", true).unwrap(), None);
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "NOT_AN_ACHIEVEMENT", true).unwrap(), None);
    assert_eq!(r.ctx.get_achievement_icon(&game.id, "../../x", true).unwrap(), None);
    assert!(r.steam.urls().iter().all(|u| is_allowed_url(u)), "every request stayed on Steam's hosts");
    let icons: Vec<String> = fs::read_dir(r.ctx.data_dir.join("achievements").join(APP.to_string()).join("icons")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(icons.len(), 2, "{icons:?}");
}

#[test]
fn unlocks_earned_while_watching_are_reported_once_each_with_their_names() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    let game = r.game("Baldur's Gate 3", Some(APP));
    // One was earned in an earlier session.
    r.put(3, APP, "[CH1]\nAchieved=1\nUnlockTime=1782649458\n");
    r.ctx.get_achievements(&game.id).unwrap();
    assert_eq!(r.summary(&game.id), Some((3, 1)));
    let requests = r.steam.urls().len();

    // The game starts: watching begins. What is already earned is the baseline.
    let mut watcher = UnlockWatcher::start(r.locations(), APP);
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    assert!(r.unlocked().is_empty(), "nothing is reported for what was earned before");

    // The player earns one.
    std::thread::sleep(Duration::from_millis(20));
    r.put(3, APP, "[CH1]\nAchieved=1\nUnlockTime=1782649458\n\n[CH2]\nAchieved=1\nUnlockTime=1783000000\n");
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    assert_eq!(r.unlocked(), vec![(game.id.clone(), "CH2".to_string(), "Chapter Two".to_string())]);
    let event = r.ctx.unlocked_seen.lock().unwrap()[0].clone();
    assert!(event.achievement.unlocked && event.achievement.unlocked_at.as_deref() == Some("2026-07-02T13:46:40Z"));
    assert_eq!(serde_json::to_value(&event).unwrap()["gameId"], game.id.as_str());
    assert_eq!(serde_json::to_value(&event).unwrap()["achievement"]["name"], "Chapter Two");
    assert_eq!(r.summary(&game.id), Some((3, 2)), "the summary follows");
    // Looked at again, with or without the file having been rewritten: nothing more.
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    r.put(3, APP, "[CH1]\nAchieved=1\nUnlockTime=1782649458\n[CH2]\nAchieved=1\nUnlockTime=1783000000\n");
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    assert_eq!(r.unlocked().len(), 1);
    // A hidden one, written by a different emulator.
    r.put(4, APP, "[SECRET]\nachieved=true\ntimestamp=1783100000\n");
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    assert_eq!(r.unlocked().last().unwrap().2, "The Secret");
    assert_eq!(r.unlocked().len(), 2);
    assert_eq!(r.steam.urls().len(), requests, "watching makes no requests");

    // A game whose list was never fetched: the unlock is still reported, under its id.
    let other = r.game("Offline Game", Some(777));
    let mut watcher = UnlockWatcher::start(r.locations(), 777);
    r.put(1, 777, r#"{"FIRST_BLOOD": {"earned": true, "earned_time": 1783100000}}"#);
    r.ctx.watch_step(&other.id, 777, &mut watcher);
    assert_eq!(r.unlocked().last().unwrap(), &(other.id.clone(), "FIRST_BLOOD".to_string(), "FIRST_BLOOD".to_string()));
    assert_eq!(r.steam.urls().len(), requests);
}

#[test]
fn pop_ups_announce_unlocks_progress_and_a_finished_game_and_the_badge_is_kept() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    let game = r.game("Glimmerwood", Some(APP));
    r.put(1, APP, r#"{"CH1": {"earned": true, "earned_time": 1782649458}, "CH2": {"earned": false, "progress": 1, "max_progress": 4}}"#);
    r.ctx.get_achievements(&game.id).unwrap();
    let mut watcher = UnlockWatcher::start(r.locations(), APP);
    let kinds = |p: &[achievements::Popup]| p.iter().map(|p| (p.kind, p.achievement.as_ref().map(|a| a.id.clone()), p.sound)).collect::<Vec<_>>();

    // A step of progress: shown, without a chime.
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, APP, r#"{"CH1": {"earned": true, "earned_time": 1782649458}, "CH2": {"earned": false, "progress": 2, "max_progress": 4}}"#);
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    let popups = r.ctx.take_popups();
    assert_eq!(kinds(&popups), vec![(achievements::PopupKind::Progress, Some("CH2".into()), None)]);
    assert_eq!((popups[0].game_name.as_str(), popups[0].corner), ("Glimmerwood", PopupCorner::BottomRight));
    // What the window gets: the toast's few facts, no counts.
    let sent = serde_json::to_value(&popups[0]).unwrap();
    let keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["achievement", "appId", "corner", "gameId", "gameName", "id", "kind", "sound"]);
    assert_eq!(sent["corner"], "bottomRight");
    assert_eq!(popups[0].achievement.as_ref().unwrap().progress.as_ref().map(|p| (p.current, p.max)), Some((2, 4)));
    assert!(r.ctx.take_popups().is_empty(), "taken once");

    // Two more: an ordinary one, then the rare last one, which finishes the game.
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, APP, r#"{"CH1": {"earned": true}, "CH2": {"earned": true, "earned_time": 1783000000}, "SECRET": {"earned": true, "earned_time": 1783100000}}"#);
    r.ctx.watch_step(&game.id, APP, &mut watcher);
    assert_eq!(
        kinds(&r.ctx.take_popups()),
        vec![
            (achievements::PopupKind::Unlock, Some("CH2".into()), Some(achievements::Chime::Unlock)),
            (achievements::PopupKind::Unlock, Some("SECRET".into()), Some(achievements::Chime::Rare)),
            (achievements::PopupKind::Complete, None, Some(achievements::Chime::Complete)),
        ]
    );
    let badge = r.ctx.game(&game.id).unwrap().achievements.unwrap();
    assert_eq!(badge.completed_at.as_deref(), Some("2026-07-03T17:33:20Z"), "the badge is dated by the last unlock");
    // Looked at again later: the badge and its date stay, and nothing is announced again.
    r.ctx.refresh_achievements(&game.id).unwrap();
    assert_eq!(r.ctx.game(&game.id).unwrap().achievements.unwrap().completed_at, badge.completed_at);
    assert!(r.ctx.take_popups().is_empty());

    // The unlock file goes (a reinstall): the badge stays, the count follows the files.
    fs::remove_file(r.locations()[1].path(APP)).unwrap();
    r.ctx.refresh_achievements(&game.id).unwrap();
    let after = r.ctx.game(&game.id).unwrap().achievements.unwrap();
    assert_eq!((after.unlocked, after.completed_at.clone()), (0, badge.completed_at.clone()));
    // A game update adds an achievement: the badge is gone until that one is earned too.
    let mut more: serde_json::Value = serde_json::from_str(&steam_answer()).unwrap();
    more["response"]["achievements"].as_array_mut().unwrap().push(serde_json::json!({ "internal_name": "DLC1", "localized_name": "New Ground", "localized_desc": "", "icon": "c4.jpg", "icon_gray": "g4.jpg", "hidden": false, "player_percent_unlocked": "5.0" }));
    // (The mock answers with its first matching rule, so the update is seen through a
    // second app sharing this one's library: same game, same summary, the longer list.)
    let updated = MockSteam::new();
    updated.on("GetGameAchievements", 200, more.to_string());
    let ctx = Arc::new(AppCtx::new(r.tmp.path().join("data"), r.known.clone(), Arc::new(updated), Arc::new(MemorySecretStore::default())));
    ctx.refresh_achievements(&game.id).unwrap();
    let summary = ctx.game(&game.id).unwrap().achievements.unwrap();
    assert_eq!((summary.total, summary.completed_at), (4, None));
}

#[test]
fn a_game_is_only_complete_against_steams_full_list_and_pop_ups_follow_the_settings() {
    let r = rig();
    // Steam is away: the file names two achievements, both earned. That is not "all".
    r.steam.on("GetGameAchievements", 503, "");
    let game = r.game("Offline Game", Some(777));
    let mut watcher = UnlockWatcher::start(r.locations(), 777);
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}}"#);
    r.ctx.watch_step(&game.id, 777, &mut watcher);
    let popups = r.ctx.take_popups();
    assert_eq!(popups.iter().map(|p| p.kind).collect::<Vec<_>>(), vec![achievements::PopupKind::Unlock, achievements::PopupKind::Unlock], "no 'all done' without Steam's list");
    assert_eq!(r.ctx.game(&game.id).unwrap().achievements.unwrap().completed_at, None);

    // Sound off: the pop-up comes without a chime. Pop-ups off: nothing is queued,
    // but the unlock is still reported (an open Achievements tab takes it in).
    r.ctx.update_settings(&SettingsPatch { achievement_sound: Some(false), ..Default::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}, "C": {"earned": true}}"#);
    r.ctx.watch_step(&game.id, 777, &mut watcher);
    assert_eq!(r.ctx.take_popups().iter().map(|p| p.sound).collect::<Vec<_>>(), vec![None]);
    r.ctx.update_settings(&SettingsPatch { achievement_popups: Some(false), ..Default::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}, "C": {"earned": true}, "D": {"earned": true}}"#);
    r.ctx.watch_step(&game.id, 777, &mut watcher);
    assert!(r.ctx.take_popups().is_empty());
    assert_eq!(r.unlocked().len(), 4);
    assert!(r.ctx.preview_popups().is_err(), "no example while pop-ups are off");

    // Progress pop-ups can be switched off on their own.
    r.ctx.update_settings(&SettingsPatch { achievement_popups: Some(true), achievement_progress: Some(false), ..Default::default() }).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}, "C": {"earned": true}, "D": {"earned": true}, "E": {"earned": false, "progress": 1, "max_progress": 2}}"#);
    r.ctx.watch_step(&game.id, 777, &mut watcher);
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}, "C": {"earned": true}, "D": {"earned": true}, "E": {"earned": false, "progress": 1, "max_progress": 3}}"#);
    std::thread::sleep(Duration::from_millis(20));
    r.put(1, 777, r#"{"A": {"earned": true}, "B": {"earned": true}, "C": {"earned": true}, "D": {"earned": true}, "E": {"earned": false, "progress": 2, "max_progress": 3}}"#);
    r.ctx.watch_step(&game.id, 777, &mut watcher);
    assert!(r.ctx.take_popups().is_empty());

    // The example in Settings: an unlock and a finished game (progress is off), in the
    // chosen corner.
    r.ctx.update_settings(&SettingsPatch { achievement_popup_corner: Some(PopupCorner::TopLeft), ..Default::default() }).unwrap();
    r.ctx.preview_popups().unwrap();
    let shown = r.ctx.take_popups().iter().map(|p| (p.kind, p.corner)).collect::<Vec<_>>();
    assert_eq!(shown, vec![(achievements::PopupKind::Unlock, PopupCorner::TopLeft), (achievements::PopupKind::Complete, PopupCorner::TopLeft)]);
}

#[test]
fn a_running_game_is_watched_until_it_exits_and_sessions_are_kept() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    let game = r.game("Baldur's Gate 3", Some(APP));
    r.put(4, APP, "[CH1]\nachieved=true\ntimestamp=1782649458\n");
    r.ctx.get_achievements(&game.id).unwrap();
    assert!(r.ctx.list_sessions(&game.id).unwrap().is_empty());

    // Runs about four seconds.
    r.ctx.update_game(&game.id, &GamePatch { args: Some("/c ping -n 5 127.0.0.1 >nul".into()), ..Default::default() }).unwrap();
    r.ctx.launch_game(&game.id).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    r.put(4, APP, "[CH1]\nachieved=true\ntimestamp=1782649458\n\n[CH2]\nachieved=true\ntimestamp=1783000000\n");
    wait_until("the unlock to be noticed while the game runs", || r.unlocked().len() == 1 && !r.ctx.snapshot().running.is_empty());
    assert_eq!(r.unlocked()[0].2, "Chapter Two");
    // Launching again is not held up or confused by the watcher.
    assert!(r.ctx.launch_game(&game.id).unwrap_err().to_string().contains("already running"));
    // One more right at the end: picked up by the last look after the game exits.
    wait_until("the game to be about to exit", || r.ctx.snapshot().running.is_empty());
    r.put(4, APP, "[CH1]\nachieved=true\n[CH2]\nachieved=true\n[SECRET]\nachieved=true\ntimestamp=1783100000\n");
    wait_until("everything to settle", || r.ctx.pending_work().is_none());
    // (The file above was written after the exit, so whether the final look saw it
    // depends on timing; what must hold is that nothing is ever reported twice.)
    let ids: Vec<String> = r.unlocked().into_iter().map(|e| e.1).collect();
    assert!(ids == vec!["CH2".to_string()] || ids == vec!["CH2".to_string(), "SECRET".to_string()], "{ids:?}");

    // The session is in the history, and the total is what it always was.
    let sessions = r.ctx.list_sessions(&game.id).unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].seconds >= 3 && sessions[0].seconds <= 30, "{sessions:?}");
    assert_eq!(r.ctx.game(&game.id).unwrap().playtime_seconds, sessions[0].seconds);
    assert_eq!(r.ctx.game(&game.id).unwrap().last_played_at.as_deref(), Some(sessions[0].started_at.as_str()));

    // A second session, ended with Stop: also recorded, newest first.
    r.ctx.update_game(&game.id, &GamePatch { args: Some("/c ping -n 60 127.0.0.1 >nul".into()), ..Default::default() }).unwrap();
    r.ctx.launch_game(&game.id).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    r.ctx.stop_game(&game.id).unwrap();
    wait_until("the stopped session to finish", || r.ctx.pending_work().is_none() && r.ctx.list_sessions(&game.id).unwrap().len() == 2);
    let sessions = r.ctx.list_sessions(&game.id).unwrap();
    assert!(sessions[0].started_at > sessions[1].started_at, "newest first");
    assert_eq!(r.ctx.game(&game.id).unwrap().playtime_seconds, sessions[0].seconds + sessions[1].seconds, "totals are the sum, computed as before");
    assert!(r.ctx.list_sessions("no-such-game").is_err());

    // Removing the game removes its history.
    let file = r.ctx.data_dir.join("session-history.json");
    assert!(fs::read_to_string(&file).unwrap().contains(&game.id));
    r.ctx.remove_game(&game.id).unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains(&game.id));
}

#[test]
fn a_session_settled_after_a_crash_is_in_the_history_too() {
    let r = rig();
    r.ctx.update_settings(&SettingsPatch { achievements: Some(false), ..Default::default() }).unwrap();
    let game = r.game("Crashed Game", None);
    let ago = |minutes: i64| iso(Utc::now() - chrono::Duration::minutes(minutes));
    let started = ago(10);
    let sessions = serde_json::json!([{ "gameId": game.id, "processes": [{ "pid": 4_000_000_000u32, "created": 1 }], "startedAt": started, "lastSeen": ago(4) }]);
    fs::write(r.ctx.data_dir.join("sessions.json"), sessions.to_string()).unwrap();
    let next = Arc::new(AppCtx::new(r.tmp.path().join("data"), r.known.clone(), r.steam.clone(), Arc::new(MemorySecretStore::default())));
    next.startup();
    wait_until("the lost session to be settled", || next.pending_work().is_none() && !next.list_sessions(&game.id).unwrap().is_empty());
    let history = next.list_sessions(&game.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].started_at, started);
    assert!((355..=365).contains(&history[0].seconds), "{history:?}");
    assert_eq!(next.game(&game.id).unwrap().playtime_seconds, history[0].seconds);
}

#[test]
fn summaries_are_refreshed_in_the_background_and_the_batch_stops_when_steam_is_away() {
    let r = rig();
    r.steam.on("appid=11&", 200, steam_answer());
    r.steam.on("appid=12&", 200, steam_answer());
    r.steam.on("appid=13&", 200, steam_answer());
    r.steam.on("appid=14&", 200, steam_answer());
    let a = r.game("Game A", Some(11));
    let b = r.game("Game B", Some(12));
    let unmatched = r.game("Game C", None);
    let idle = r.game("Game D", Some(13));
    let never = r.game("Game E", Some(14));
    let played = |id: &str, days: i64| {
        r.ctx.library.lock().unwrap().set_last_played(id, Utc::now() - chrono::Duration::days(days)).unwrap();
    };
    played(&a.id, 1);
    played(&b.id, 29);
    played(&unmatched.id, 1);
    played(&idle.id, 31);
    r.put(1, 11, r#"{"CH1": {"earned": true}, "CH2": {"earned": true}}"#);
    // At start-up every game with an app id played in the last 30 days gets its summary.
    r.ctx.startup();
    r.settle();
    assert_eq!(r.summary(&a.id), Some((3, 2)));
    assert_eq!(r.summary(&b.id), Some((3, 0)));
    assert_eq!(r.summary(&unmatched.id), None);
    assert_eq!(r.steam.count("GetGameAchievements"), 2, "one request per recently played matched game, none for the unmatched one");
    assert!(!r.steam.urls().iter().any(|u| u.contains("appid=13&") || u.contains("appid=14&")), "games not played lately are left alone: {:?}", r.steam.urls());
    assert!(r.steam.urls().iter().all(|u| !u.contains("Game A") && !u.contains("Game+") && !u.contains("Game%20") && !u.contains("Game B")), "no title leaves the machine");
    // The next start reads the lists from disk: no requests at all.
    r.ctx.startup();
    r.settle();
    assert_eq!(r.steam.count("GetGameAchievements"), 2);
    // The others are still looked at when their page asks.
    assert_eq!(r.ctx.get_achievements(&idle.id).unwrap().items.len(), 3);
    assert_eq!(r.ctx.get_achievements(&never.id).unwrap().items.len(), 3);

    // Steam is limiting requests: the batch stops at the first refusal.
    let r = rig();
    r.steam.on("GetGameAchievements", 429, "");
    for (i, name) in ["One", "Two", "Three", "Four"].iter().enumerate() {
        let game = r.game(name, Some(100 + i as u32));
        r.ctx.library.lock().unwrap().set_last_played(&game.id, Utc::now()).unwrap();
    }
    r.ctx.startup();
    r.settle();
    assert_eq!(r.steam.count("GetGameAchievements"), 1, "{:?}", r.steam.urls());
}

#[test]
fn matching_artwork_brings_the_achievement_summary_with_it() {
    let r = rig();
    r.steam.on("GetGameAchievements", 200, steam_answer());
    let img = image::RgbImage::from_fn(600, 900, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
    let mut cover = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut cover, image::ImageFormat::Jpeg).unwrap();
    r.steam.on("library_600x900_2x.jpg", 200, cover.into_inner());
    let game = r.game("Baldur's Gate 3", None);
    r.put(3, APP, "[CH1]\nAchieved=1\n");
    r.ctx.startup();
    r.settle();
    assert_eq!(r.summary(&game.id), None, "no app id yet");
    r.ctx.apply_artwork(&game.id, APP).unwrap();
    wait_until("the summary to follow the match", || r.summary(&game.id) == Some((3, 1)));
    // Clearing the match clears what depended on it.
    r.ctx.clear_artwork(&game.id).unwrap();
    assert_eq!(r.ctx.game(&game.id).unwrap().achievements, None::<AchievementSummary>);
    assert!(r.ctx.get_achievements(&game.id).unwrap().app_id.is_none());
}
