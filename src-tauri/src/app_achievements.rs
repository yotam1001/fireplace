//! Achievements in the app: Steam's list (kept on disk), the local unlock files, the
//! cached summary on each game, lazily fetched icons, and the watcher that reports
//! unlocks while a game runs.
//!
//! Nothing here takes the running / busy / uploading locks or waits on them: the
//! watcher has its own stop flag, so it can never delay a launch, an exit or a backup.

use std::sync::mpsc;

use fireplace_core::achievements::{self, SteamAchievement, UnlockWatcher};
use fireplace_core::model::{Achievement, AchievementList, AchievementSummary};
use serde::{Deserialize, Serialize};

use super::*;

/// Carries an [`UnlockedEvent`] when a running game earns an achievement.
pub const ACHIEVEMENT_EVENT: &str = "achievement-unlocked";
/// How often a running game's unlock files are looked at (one `stat` each unless changed).
const WATCH_INTERVAL: Duration = Duration::from_secs(3);
/// At start, only games played this recently have their achievements looked at again.
/// The others cannot have earned any since (their unlock files only change while they
/// run); they are refreshed when their page is opened, or when they are played.
pub(super) const ACHIEVEMENT_REFRESH_WINDOW: chrono::TimeDelta = chrono::TimeDelta::days(30);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnlockedEvent {
    pub game_id: String,
    pub achievement: Achievement,
}

/// Steam's list as kept on disk.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredList {
    fetched_at: String,
    items: Vec<SteamAchievement>,
}

const OFF: &str = "Achievements are switched off in Settings.";
const NO_MATCH: &str = "This game has no Steam match yet, so its achievements are not known. Match its artwork to Steam first.";

impl AppCtx {
    fn achievements_on(&self) -> bool {
        self.settings().achievements
    }

    fn app_id_of(game: &Game) -> Option<u32> {
        game.artwork.as_ref().map(|a| a.app_id).filter(|id| *id > 0)
    }

    /// `<data>\achievements\<app id>`: Steam's list and icons for one app.
    fn achievement_dir(&self, app_id: u32) -> PathBuf {
        self.data_dir.join("achievements").join(app_id.to_string())
    }

    fn stored_list(&self, app_id: u32) -> Option<StoredList> {
        fs::read(self.achievement_dir(app_id).join("list.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    /// Steam's list for an app: from disk while it is fresh, otherwise fetched. A fetch
    /// that fails keeps (and returns) the list already on disk, along with the error.
    fn steam_list(&self, app_id: u32, refresh: bool) -> (Option<Vec<SteamAchievement>>, Option<Error>) {
        let stored = self.stored_list(app_id);
        if !refresh {
            if let Some(list) = stored.as_ref().filter(|l| achievements::list_is_fresh(&l.fetched_at, Utc::now())) {
                return (Some(list.items.clone()), None);
            }
        }
        match achievements::fetch_list(&self.steam, app_id) {
            Ok(items) => {
                let list = StoredList { fetched_at: iso(Utc::now()), items };
                if let Ok(text) = serde_json::to_string(&list) {
                    let _ = fireplace_core::fsutil::write_atomic(&self.achievement_dir(app_id).join("list.json"), text.as_bytes());
                }
                (Some(list.items), None)
            }
            Err(e) => (stored.map(|l| l.items), Some(e)),
        }
    }

    /// Keep the game's cached summary in step with what was just worked out. The
    /// library is only written (and state only reported) when the numbers changed.
    fn set_achievement_summary(&self, game_id: &str, items: &[Achievement]) {
        let next = (!items.is_empty()).then(|| (items.len() as u32, items.iter().filter(|a| a.unlocked).count() as u32));
        let current = self.game(game_id).ok().and_then(|g| g.achievements).map(|s| (s.total, s.unlocked));
        if next == current {
            return;
        }
        let summary = next.map(|(total, unlocked)| AchievementSummary { total, unlocked, updated_at: iso(Utc::now()) });
        if self.library.lock().unwrap().set_achievements(game_id, summary).is_ok() {
            self.emit();
        }
    }

    /// Work out a game's achievements. The second value is the error from Steam, if
    /// the list could not be fetched just now (so a batch can stop when Steam is away).
    fn achievement_list(&self, game: &Game, refresh: bool) -> (AchievementList, Option<Error>) {
        let empty = |app_id: Option<u32>, error: &str| AchievementList { app_id, source: None, items: Vec::new(), error: Some(error.to_string()) };
        if !self.achievements_on() {
            // Off means off: no request to Steam and no file is read.
            return (empty(Self::app_id_of(game), OFF), None);
        }
        let Some(app_id) = Self::app_id_of(game) else { return (empty(None, NO_MATCH), None) };
        let (steam, fetch_error) = self.steam_list(app_id, refresh);
        let local = achievements::read_local(&achievements::unlock_locations(&self.known), app_id);
        let items = achievements::combine(steam.as_deref(), &local);
        let error = match (&steam, &fetch_error) {
            (None, Some(e)) if local.sources.is_empty() => Some(format!("Steam's achievement list could not be fetched: {e}")),
            (None, Some(e)) => Some(format!("Steam's achievement list could not be fetched ({e}), so names and descriptions are missing. What is unlocked is shown under its internal name.")),
            (Some(list), _) if list.is_empty() => Some("Steam lists no achievements for this game.".to_string()),
            _ => None,
        };
        self.set_achievement_summary(&game.id, &items);
        (AchievementList { app_id: Some(app_id), source: local.source_label(), items, error }, fetch_error)
    }

    pub fn get_achievements(&self, id: &str) -> Result<AchievementList> {
        Ok(self.achievement_list(&self.game(id)?, false).0)
    }

    /// Re-read the local files and fetch Steam's list again.
    pub fn refresh_achievements(&self, id: &str) -> Result<AchievementList> {
        Ok(self.achievement_list(&self.game(id)?, true).0)
    }

    /// An achievement's icon (JPEG): the colour one when unlocked, the grey one
    /// otherwise. Fetched the first time it is asked for, then served from disk.
    /// `None` when there is none to show (unknown achievement, Steam away, setting off).
    /// Reaches the interface through the image protocol (`app_media.rs`).
    pub fn achievement_icon_bytes(&self, id: &str, achievement_id: &str, unlocked: bool) -> Result<Option<Vec<u8>>> {
        let game = self.game(id)?;
        let Some(app_id) = Self::app_id_of(&game).filter(|_| self.achievements_on()) else { return Ok(None) };
        // The list on disk is enough to know the file name; no request is made for it here.
        let Some(list) = self.stored_list(app_id) else { return Ok(None) };
        let Some(entry) = list.items.iter().find(|a| a.id.eq_ignore_ascii_case(achievement_id)) else { return Ok(None) };
        let Some(file) = (if unlocked { entry.icon.as_deref() } else { entry.icon_gray.as_deref() }) else { return Ok(None) };
        let Some(url) = achievements::icon_url(app_id, file) else { return Ok(None) };
        let cached = self.achievement_dir(app_id).join("icons").join(format!("{file}.jpg"));
        if let Ok(bytes) = fs::read(&cached) {
            return Ok(Some(bytes));
        }
        // Decoded and written out again by this app, like every other downloaded image.
        let Some(jpeg) = self.steam.get(&url, achievements::MAX_ICON_BYTES).ok().and_then(|bytes| art::reencode(&bytes, art::ArtKind::AchievementIcon)) else {
            return Ok(None);
        };
        let _ = fireplace_core::fsutil::write_atomic(&cached, &jpeg);
        Ok(Some(jpeg))
    }

    // ---- background refresh of the summaries -------------------------------------

    /// Start the one worker that refreshes summaries in the background.
    pub(super) fn start_achievement_worker(self: &Arc<Self>) {
        let mut queue = self.achievement_queue.lock().unwrap();
        if queue.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel::<String>();
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || achievement_worker(weak, receiver));
        *queue = Some(sender);
    }

    /// Ask for a game's summary to be refreshed in the background. Returns at once.
    pub(super) fn queue_achievement_refresh(&self, ids: Vec<String>) {
        if !self.achievements_on() {
            return;
        }
        if let Some(sender) = self.achievement_queue.lock().unwrap().as_ref() {
            for id in ids {
                self.achievement_pending.fetch_add(1, Ordering::SeqCst);
                if sender.send(id).is_err() {
                    self.achievement_pending.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }
    }

    /// Games with a Steam app id that were played within `window` of now.
    pub(super) fn games_played_within(&self, window: chrono::TimeDelta) -> Vec<String> {
        let since = Utc::now() - window;
        let recent = |g: &Game| {
            g.last_played_at.as_deref().and_then(|at| DateTime::parse_from_rfc3339(at).ok()).is_some_and(|at| at.with_timezone(&Utc) >= since)
        };
        self.library.lock().unwrap().list().into_iter().filter(|g| Self::app_id_of(g).is_some() && recent(g)).map(|g| g.id).collect()
    }

    // ---- watching a running game -------------------------------------------------

    fn emit_unlocked(&self, event: UnlockedEvent) {
        if let Some(app) = self.app.get() {
            let _ = app.emit(ACHIEVEMENT_EVENT, &event);
        }
        #[cfg(test)]
        {
            self.record_event(ACHIEVEMENT_EVENT, &event);
            self.unlocked_seen.lock().unwrap().push(event);
        }
    }

    /// Look at a running game's unlock files once and report what is newly earned.
    /// Uses only what is on disk: no request is made from here.
    pub(super) fn watch_step(&self, game_id: &str, app_id: u32, watcher: &mut UnlockWatcher) {
        let Some((local, new)) = watcher.poll() else { return };
        let steam = self.stored_list(app_id).map(|l| l.items);
        let items = achievements::combine(steam.as_deref(), &local);
        for id in new {
            // Shown with its real name when Steam's list is on disk, otherwise by its id.
            let known = items.iter().find(|a| a.id.to_lowercase() == id).cloned();
            let fallback = || {
                achievements::combine(None, &local).into_iter().find(|a| a.id.to_lowercase() == id)
            };
            if let Some(achievement) = known.or_else(fallback) {
                self.emit_unlocked(UnlockedEvent { game_id: game_id.to_string(), achievement });
            }
        }
        self.set_achievement_summary(game_id, &items);
    }

    /// Follow a running game's unlock files on a thread of its own until `stop` is
    /// set, then look one last time. Does nothing when achievements are off or the
    /// game has no Steam app id.
    pub(super) fn watch_unlocks(self: &Arc<Self>, game_id: &str, stop: Arc<AtomicBool>) {
        let Some(app_id) = self.game(game_id).ok().as_ref().and_then(Self::app_id_of).filter(|_| self.achievements_on()) else { return };
        let ctx = Arc::clone(self);
        let game_id = game_id.to_string();
        std::thread::spawn(move || {
            // What is unlocked right now is the baseline and is never reported.
            let mut watcher = UnlockWatcher::start(achievements::unlock_locations(&ctx.known), app_id);
            loop {
                let mut waited = Duration::ZERO;
                while waited < WATCH_INTERVAL && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(100));
                    waited += Duration::from_millis(100);
                }
                // Read the flag first: a stop seen here means this look is the last one,
                // taken after the game has exited and its files are complete.
                let last = stop.load(Ordering::SeqCst);
                if !ctx.achievements_on() {
                    return;
                }
                ctx.watch_step(&game_id, app_id, &mut watcher);
                if last {
                    return;
                }
            }
        });
    }
}

/// The one thread that refreshes achievement summaries in the background.
fn achievement_worker(ctx: Weak<AppCtx>, queue: mpsc::Receiver<String>) {
    while let Ok(id) = queue.recv() {
        let Some(ctx) = ctx.upgrade() else { return };
        let outcome = ctx.game(&id).ok().map(|game| ctx.achievement_list(&game, false).1);
        ctx.achievement_pending.fetch_sub(1, Ordering::SeqCst);
        // Steam is away or limiting requests: asking about the rest now would fail the
        // same way. They are refreshed at the next start, or when they are opened.
        if matches!(outcome, Some(Some(ref e)) if steam_unavailable(e)) {
            while queue.try_recv().is_ok() {
                ctx.achievement_pending.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
}
