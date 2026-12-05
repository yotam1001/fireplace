//! Adding games well: the Steam app id found in a game's files (for an exact artwork
//! match), a preview of that match for the add dialogs, and save-folder suggestions
//! for a game that is not in the library yet.

use fireplace_core::gamefiles::detect_app_id;
use fireplace_core::library::clean_exe_path;

use super::*;

/// Steam previews already fetched this run, by app id (`None`: Steam has no such app).
/// Scanning the same folder twice asks Steam nothing the second time.
fn preview_cache() -> &'static Mutex<HashMap<u32, Option<ArtworkMatch>>> {
    static CACHE: OnceLock<Mutex<HashMap<u32, Option<ArtworkMatch>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

impl AppCtx {
    /// Look for a Steam app id in the game's files and record what was found. Never
    /// fails: a game without one is simply matched by name, as before.
    pub(crate) fn note_steam_app(&self, game: Game) -> Game {
        let found = detect_app_id(Path::new(&game.exe_path), None);
        if found == game.steam_app {
            return game;
        }
        self.library.lock().unwrap().set_steam_app(&game.id, found).unwrap_or(game)
    }

    /// The artwork for a game whose files name its Steam app. Same outcomes as the
    /// search path in [`AppCtx::auto_match_one`].
    pub(super) fn auto_match_detected(&self, game: &Game, app_id: u32, epoch: u64) -> AutoMatch {
        let outcome = match self.store_artwork(game, app_id, None, Some(epoch)) {
            Ok(_) => AutoMatch::Applied,
            Err(e) if steam_unavailable(&e) => return AutoMatch::Unavailable,
            Err(Error::Validation(m)) if m.starts_with("Steam has no artwork") => AutoMatch::NoMatch,
            Err(_) => return AutoMatch::Skipped,
        };
        if outcome == AutoMatch::NoMatch && self.artwork_epoch(&game.id) == epoch {
            let _ = self.library.lock().unwrap().set_artwork_checked(&game.id);
        }
        self.emit();
        outcome
    }

    /// Save folders for a game about to be added (from the add and scan dialogs).
    /// Folders other games already use are left out, since they could not be added.
    pub fn suggest_save_folders_for_exe(&self, name: &str, exe_path: &str) -> Result<Vec<SaveSuggestion>> {
        let exe = clean_exe_path(exe_path)?;
        if name.chars().count() > 200 || name.chars().any(char::is_control) {
            return Err(Error::validation("Invalid name."));
        }
        let app_id = detect_app_id(Path::new(&exe), None).map(|a| a.app_id);
        let taken: Vec<String> = self.library.lock().unwrap().list().into_iter().flat_map(|g| g.save_folders).collect();
        let roots = default_search_roots(&self.known);
        let name = if name.trim().is_empty() { fireplace_core::library::default_game_name(&exe) } else { name.trim().to_string() };
        Ok(suggest_save_folders(&SuggestInput { name: &name, exe_path: &exe, roots: &roots, existing: &taken, known: &self.known, limit: 4, app_id }))
    }

    /// The Steam store's name and capsule image for an app id found in a game's files.
    /// Only asked when automatic artwork is on (the same choice that lets the app ask
    /// Steam about games by itself); `None` otherwise, or when Steam has no such app.
    pub fn steam_app_preview(&self, app_id: u32) -> Result<Option<ArtworkMatch>> {
        if app_id == 0 {
            return Err(Error::validation("That is not a Steam game."));
        }
        if !self.settings().auto_artwork {
            return Ok(None);
        }
        if let Some(known) = preview_cache().lock().unwrap().get(&app_id) {
            return Ok(known.clone());
        }
        let found = self.steam.app_preview(app_id)?.map(|app| {
            let thumbnail = app.thumbnail_url.as_deref().and_then(|url| {
                let bytes = self.steam.get(url, artwork::MAX_THUMBNAIL_BYTES).ok()?;
                let jpeg = art::reencode(&bytes, art::ArtKind::Thumbnail)?;
                Some(art::data_url("image/jpeg", &jpeg))
            });
            ArtworkMatch { app_id: app.app_id, name: app.name, thumbnail }
        });
        preview_cache().lock().unwrap().insert(app_id, found.clone());
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fireplace_core::artwork::testing::MockSteam;
    use fireplace_core::oauth::MemorySecretStore;
    use std::io::Cursor;

    const HK: u32 = 367520;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(width, height, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    fn rig() -> (tempfile::TempDir, Arc<AppCtx>, Arc<MockSteam>) {
        let tmp = tempfile::tempdir().unwrap();
        let steam = Arc::new(MockSteam::new());
        let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), steam.clone(), Arc::new(MemorySecretStore::default())));
        (tmp, ctx, steam)
    }

    fn release_folder(tmp: &Path) -> PathBuf {
        let dir = tmp.join("games").join("Hollow.Knight.v1.5.78-GOG");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("steam_appid.txt"), HK.to_string()).unwrap();
        fs::write(dir.join("hollow_knight.exe"), b"MZ").unwrap();
        dir
    }

    #[test]
    fn a_game_whose_files_name_its_app_is_matched_without_a_search() {
        let (tmp, ctx, steam) = rig();
        let item = serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": HK, "name": "Hollow Knight", "assets": {} }] } });
        steam.on("GetItems", 200, item.to_string());
        steam.on(&format!("steam/apps/{HK}/library_600x900_2x.jpg"), 200, jpeg(600, 900));
        let dir = release_folder(tmp.path());

        let game = ctx.add_game(&GameInput { exe_path: dir.join("hollow_knight.exe").to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        assert_eq!(game.name, "Hollow Knight", "the release name is cleaned");
        assert_eq!(game.steam_app.as_ref().map(|a| (a.app_id, a.source.as_str())), Some((HK, "steam_appid.txt")));
        let deadline = Instant::now() + Duration::from_secs(20);
        let art = loop {
            if let Some(art) = ctx.game(&game.id).unwrap().artwork {
                break art;
            }
            assert!(Instant::now() < deadline, "artwork never arrived");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!((art.app_id, art.name.as_str(), art.cover), (HK, "Hollow Knight", true));
        assert!(!steam.urls().iter().any(|u| u.contains("storesearch")), "no title search: {:?}", steam.urls());
    }

    #[test]
    fn the_add_dialogs_get_a_preview_and_suggestions_for_a_game_not_yet_added() {
        let (tmp, ctx, steam) = rig();
        let item = serde_json::json!({ "response": { "store_items": [{ "success": 1, "appid": HK, "name": "Hollow Knight",
            "assets": { "asset_url_format": format!("steam/apps/{HK}/${{FILENAME}}?t=5"), "small_capsule": "abc/capsule_231x87.jpg" } }] } });
        steam.on("GetItems", 200, item.to_string());
        steam.on("abc/capsule_231x87.jpg", 200, jpeg(231, 87));

        let preview = ctx.steam_app_preview(HK).unwrap().unwrap();
        assert_eq!(preview.name, "Hollow Knight");
        assert!(preview.thumbnail.unwrap().starts_with("data:image/jpeg;base64,"));
        let asked = steam.urls().len();
        assert!(ctx.steam_app_preview(HK).unwrap().is_some());
        assert_eq!(steam.urls().len(), asked, "asked once per run");
        assert!(ctx.steam_app_preview(0).is_err());

        ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
        assert!(ctx.steam_app_preview(730).unwrap().is_none(), "with automatic artwork off, Steam is not asked");
        assert!(!steam.urls().iter().any(|u| u.contains("730")));

        let dir = release_folder(tmp.path());
        fs::create_dir_all(dir.join("Saves")).unwrap();
        let found = ctx.suggest_save_folders_for_exe("", &dir.join("hollow_knight.exe").to_string_lossy()).unwrap();
        assert!(found.iter().any(|s| s.path.ends_with("Saves") && s.display_path == r"%GAMEDIR%\Saves"), "{found:?}");
        assert!(ctx.suggest_save_folders_for_exe("x", "relative.exe").is_err());
    }
}
