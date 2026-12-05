//! Saves spotted after play (see `fireplace_core::spotted`): the first look taken while a
//! game with no save folder starts, the comparison when it exits, and what the user then
//! does with the folders found. Nothing is ever set up without the user saying so.

use fireplace_core::spotted::{self, Snapshot, SpotInput, WatchRoot};
use serde::Deserialize;

use super::*;

pub(crate) const NOTICE_KIND: &str = "savesSpotted";
/// The longest the end of a session waits for the first look (which has its own, shorter,
/// limit; a drive that stops answering mid-read could still hold it up).
const FIRST_LOOK_WAIT: Duration = Duration::from_secs(5);

/// The first looks under way, and what was found per game until it is used or turned
/// down (kept in `<data>\spotted-saves.json`, so the game page still offers it after a
/// restart).
pub(crate) struct Spots {
    file: PathBuf,
    watching: Mutex<HashMap<String, mpsc::Receiver<Snapshot>>>,
    found: Mutex<BTreeMap<String, Vec<SaveSuggestion>>>,
}

impl Spots {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("spotted-saves.json");
        let found = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Spots { file, watching: Mutex::new(HashMap::new()), found: Mutex::new(found) }
    }

    fn store(&self, found: &BTreeMap<String, Vec<SaveSuggestion>>) {
        if let Ok(json) = serde_json::to_vec(found) {
            let _ = fireplace_core::fsutil::write_atomic(&self.file, &json);
        }
    }

    pub(crate) fn all(&self) -> BTreeMap<String, Vec<SaveSuggestion>> {
        self.found.lock().unwrap().clone()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UseSpotted {
    pub path: String,
}

impl AppCtx {
    /// Network drives are left out: reading them may be slow, or hang, while the game runs.
    fn spot_roots(&self, game: &Game) -> Vec<WatchRoot> {
        let mut roots = spotted::watch_roots(&self.known, paths::parent_dir(&game.exe_path).as_deref());
        roots.retain(|r| !super::watch::on_network(&r.dir.to_string_lossy()));
        roots
    }

    /// As a game with no save folder starts: the first look, on a thread of its own, so
    /// the launch is not held up by it.
    pub(crate) fn watch_for_saves(&self, game: &Game) {
        if !game.save_folders.is_empty() || game.exe_path.is_empty() {
            return;
        }
        let roots = self.spot_roots(game);
        let (look, taken) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = look.send(Snapshot::take(&roots));
        });
        self.spots.watching.lock().unwrap().insert(game.id.clone(), taken);
    }

    /// The game did not start after all.
    pub(crate) fn stop_watching_for_saves(&self, id: &str) {
        self.spots.watching.lock().unwrap().remove(id);
    }

    /// As the game's session ends: compare, and offer what the session wrote.
    pub(crate) fn spot_saves(&self, id: &str, started_at: DateTime<Utc>) {
        let Some(look) = self.spots.watching.lock().unwrap().remove(id) else { return };
        let Ok(before) = look.recv_timeout(FIRST_LOOK_WAIT) else { return };
        let Ok(game) = self.game(id) else { return };
        if !game.save_folders.is_empty() {
            return;
        }
        let taken: Vec<String> = self.library.lock().unwrap().list().into_iter().filter(|g| g.id != id).flat_map(|g| g.save_folders).collect();
        let game_dir = Self::game_dir(&game);
        let names = vec![game.name.clone(), paths::file_stem(&game.exe_path), paths::file_name(&game_dir)];
        let roots = self.spot_roots(&game);
        let found = spotted::spot(&SpotInput { roots: &roots, before: &before, since: SystemTime::from(started_at), names: &names, known: &self.known, taken: &taken });
        let Some(best) = found.first() else { return };
        let message = format!("Spotted saves from your session of {}: {}", game.name, best.display_path);
        {
            let mut all = self.spots.found.lock().unwrap();
            all.insert(id.to_string(), found);
            self.spots.store(&all);
        }
        self.notify(NOTICE_KIND, Some(id), message);
        self.emit();
    }

    /// Set one of the spotted folders as the game's save folder (checked like any folder
    /// the user picks), then take the first backup.
    pub fn use_spotted_save(self: &Arc<Self>, id: &str, input: &UseSpotted) -> Result<BackupOutcome> {
        let offered = self.spots.found.lock().unwrap().get(id).cloned().unwrap_or_default();
        let pick = offered
            .iter()
            .find(|s| paths::same_path(&s.path, &input.path))
            .ok_or_else(|| Error::validation("That folder is no longer offered. Choose the save folder on the game's Saves tab."))?;
        let mut folders = self.game(id)?.save_folders;
        folders.push(pick.path.clone());
        self.update_game(id, &GamePatch { save_folders: Some(folders), ..Default::default() })?;
        self.backup(id, BackupKind::Manual)
    }

    /// "Not these": forget what was spotted for the game.
    pub fn dismiss_spotted(&self, id: &str) {
        self.forget_spotted(id);
        self.emit();
    }

    /// Nothing more to offer: the game has a save folder now, was removed, or the user said no.
    pub(crate) fn forget_spotted(&self, id: &str) {
        {
            let mut all = self.spots.found.lock().unwrap();
            if all.remove(id).is_some() {
                self.spots.store(&all);
            }
        }
        self.notices.lock().unwrap().retain(|n| !(n.kind == NOTICE_KIND && n.game_id.as_deref() == Some(id)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    /// A game with no save folder whose "executable" (cmd.exe) writes a save under the
    /// user's LocalLow folder, plus a log, and exits.
    fn rig() -> GameRig {
        let rig = game_rig("Ember Tide", "/c exit", Arc::new(fireplace_core::artwork::testing::MockSteam::new()), true);
        let local_low = PathBuf::from(rig.known.local_low().unwrap());
        fs::create_dir_all(&local_low).unwrap();
        let script = format!(r#"/c mkdir "{dir}" & echo slot>"{dir}\slot1.sav" & echo log>"{dir}\output.log""#, dir = local_low.join("Glowworm").join("Ember Tide").display());
        // The rig's game comes with a save folder; this one has none.
        let patch = GamePatch { save_folders: Some(Vec::new()), args: Some(script), ..Default::default() };
        rig.ctx.update_game(&rig.id, &patch).unwrap();
        rig
    }

    #[test]
    fn saves_written_during_a_session_are_offered_and_used_only_when_asked() {
        let rig = rig();
        rig.ctx.launch_game(&rig.id).unwrap();
        wait_until("the session to end and the saves to be spotted", || rig.ctx.snapshot().spotted_saves.contains_key(&rig.id));

        let state = rig.ctx.snapshot();
        let offered = &state.spotted_saves[&rig.id];
        assert!(offered[0].path.ends_with(r"Glowworm\Ember Tide"), "{offered:?}");
        assert_eq!(offered[0].display_path, r"%LOCALLOW%\Glowworm\Ember Tide");
        let notice = state.notices.iter().find(|n| n.kind == NOTICE_KIND).expect("a notice");
        assert_eq!(notice.message, r"Spotted saves from your session of Ember Tide: %LOCALLOW%\Glowworm\Ember Tide");
        // Never applied by itself.
        assert!(rig.ctx.snapshot().games[0].save_folders.is_empty());

        // Only an offered folder can be used this way.
        let other = UseSpotted { path: text(&rig.tmp.path().join("elsewhere")) };
        assert!(rig.ctx.use_spotted_save(&rig.id, &other).is_err());

        // A restart still offers it.
        let again = AppCtx::new(rig.tmp.path().join("data"), rig.known.clone(), rig.http.clone(), rig.secrets.clone());
        assert_eq!(again.snapshot().spotted_saves[&rig.id], *offered);
        drop(again);

        let outcome = rig.ctx.use_spotted_save(&rig.id, &UseSpotted { path: offered[0].path.clone() }).unwrap();
        assert_eq!(outcome.state, BackupState::Ok, "{outcome:?}");
        let state = rig.ctx.snapshot();
        assert_eq!(state.games[0].save_folders, vec![offered[0].path.clone()]);
        assert!(state.spotted_saves.is_empty() && !state.notices.iter().any(|n| n.kind == NOTICE_KIND));
        assert_eq!(rig.backups().len(), 1);
    }

    #[test]
    fn not_these_forgets_and_a_game_with_saves_is_not_watched() {
        let rig = rig();
        rig.ctx.launch_game(&rig.id).unwrap();
        wait_until("the saves to be spotted", || rig.ctx.snapshot().spotted_saves.contains_key(&rig.id));
        rig.ctx.dismiss_spotted(&rig.id);
        let state = rig.ctx.snapshot();
        assert!(state.spotted_saves.is_empty() && state.notices.is_empty());

        // With a save folder set, nothing is looked at.
        let folder = text(&rig.saves);
        rig.ctx.update_game(&rig.id, &GamePatch { save_folders: Some(vec![folder]), ..Default::default() }).unwrap();
        rig.ctx.launch_game(&rig.id).unwrap();
        assert!(rig.ctx.spots.watching.lock().unwrap().is_empty());
        wait_until("the session to end", || !rig.running() && rig.backups().len() == 1);
        assert!(rig.ctx.snapshot().spotted_saves.is_empty());
    }

    #[test]
    fn a_first_look_stuck_on_a_slow_drive_does_not_hold_up_the_end_of_the_session() {
        let rig = rig();
        // A first look that never comes back.
        let (_never, stuck) = mpsc::channel();
        rig.ctx.spots.watching.lock().unwrap().insert(rig.id.clone(), stuck);
        let started = Instant::now();
        rig.ctx.spot_saves(&rig.id, Utc::now());
        assert!(started.elapsed() < FIRST_LOOK_WAIT + Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(rig.ctx.snapshot().spotted_saves.is_empty());
    }
}
