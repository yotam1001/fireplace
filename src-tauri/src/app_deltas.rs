//! State changes sent to the interface as deltas instead of the whole state.
//!
//! Each `emit` compares the state now with what the interface was last given and sends
//! only the difference: `games-changed` (games that changed, whole; ids removed; the new
//! order when it changed) and `status-changed` (everything that is not a game, which is
//! small). Every event carries a `seq` that goes up by one per event. `get_state`
//! answers with the current `seq` and makes its answer the new baseline, so the
//! interface applies events with a higher `seq` in order and, on a gap, asks for the
//! whole state again.

use serde_json::{Map, Value};

use super::*;

pub const GAMES_EVENT: &str = "games-changed";
pub const STATUS_EVENT: &str = "status-changed";

/// What the interface was last given. Held while an event is built and sent, so that
/// events leave in `seq` order.
#[derive(Default)]
pub(super) struct Baseline {
    seq: u64,
    games: Vec<Game>,
    /// The non-game part of the state, as it was serialised; `None` before the first.
    status: Option<Map<String, Value>>,
}

/// The state without its games, as the `status-changed` event carries it.
fn status_part(state: &AppState) -> Map<String, Value> {
    let Ok(Value::Object(mut map)) = serde_json::to_value(state) else { return Map::new() };
    map.remove("games");
    map.remove("seq");
    map
}

impl Baseline {
    /// The events that bring the interface from the baseline to `state`, which becomes
    /// the new baseline.
    pub(super) fn diff(&mut self, state: AppState) -> Vec<(&'static str, Value)> {
        let mut events = Vec::new();
        let before: HashMap<&str, &Game> = self.games.iter().map(|g| (g.id.as_str(), g)).collect();
        let upserts: Vec<&Game> = state.games.iter().filter(|g| before.get(g.id.as_str()) != Some(g)).collect();
        let now: HashSet<&str> = state.games.iter().map(|g| g.id.as_str()).collect();
        let removed: Vec<&str> = self.games.iter().map(|g| g.id.as_str()).filter(|id| !now.contains(id)).collect();
        let reordered = !self.games.iter().map(|g| &g.id).eq(state.games.iter().map(|g| &g.id));
        if !upserts.is_empty() || !removed.is_empty() || reordered {
            self.seq += 1;
            let mut event = serde_json::json!({ "seq": self.seq, "upserts": upserts, "removed": removed });
            if reordered {
                event["order"] = state.games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>().into();
            }
            events.push((GAMES_EVENT, event));
        }
        let status = status_part(&state);
        if self.status.as_ref() != Some(&status) {
            self.seq += 1;
            let mut event = status.clone();
            event.insert("seq".into(), self.seq.into());
            events.push((STATUS_EVENT, Value::Object(event)));
            self.status = Some(status);
        }
        self.games = state.games;
        events
    }

    /// `state` is what the interface is about to be given whole.
    pub(super) fn rebase(&mut self, state: &AppState) -> u64 {
        self.games = state.games.clone();
        self.status = Some(status_part(state));
        self.seq
    }
}

impl AppCtx {
    /// The whole state for `get_state`. From here on, events are relative to it.
    pub fn state_for_ui(&self) -> AppState {
        let mut emitter = self.emitter.lock().unwrap();
        let mut state = self.snapshot();
        state.seq = emitter.rebase(&state);
        state
    }

    /// Tell the interface what changed since it was last told.
    pub(super) fn emit_deltas(&self) {
        let mut emitter = self.emitter.lock().unwrap();
        let state = self.snapshot();
        #[cfg(test)]
        let whole = serde_json::to_vec(&state).map_or(0, |b| b.len());
        let events = emitter.diff(state);
        #[cfg(test)]
        self.emitted.lock().unwrap().push(EmitRecord { whole_bytes: whole, delta_bytes: events.iter().map(|(_, e)| serde_json::to_vec(e).map_or(0, |b| b.len())).sum(), events: events.len() });
        #[cfg(test)]
        for (name, event) in &events {
            self.record_event(name, event);
        }
        if let Some(app) = self.app.get() {
            for (name, event) in events {
                let _ = app.emit(name, event);
            }
        }
    }
}

/// One `emit` as the tests see it: how big the whole state was, and what was sent instead.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(super) struct EmitRecord {
    pub whole_bytes: usize,
    pub delta_bytes: usize,
    pub events: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use fireplace_core::oauth::MemorySecretStore;

    fn ctx() -> (tempfile::TempDir, Arc<AppCtx>) {
        let tmp = tempfile::tempdir().unwrap();
        let http: Arc<dyn HttpClient> = Arc::new(fireplace_core::artwork::testing::MockSteam::new());
        let ctx = Arc::new(AppCtx::new(tmp.path().join("data"), KnownDirs::default(), http, Arc::new(MemorySecretStore::default())));
        ctx.update_settings(&SettingsPatch { auto_artwork: Some(false), ..Default::default() }).unwrap();
        (tmp, ctx)
    }

    fn add(tmp: &tempfile::TempDir, ctx: &Arc<AppCtx>, name: &str) -> Game {
        let exe = tmp.path().join("games").join(name).join("game.exe");
        ctx.add_game(&GameInput { name: name.into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() }).unwrap()
    }

    /// What the interface does with the events: the state it ends up holding.
    fn apply(state: &mut Value, events: &[(&'static str, Value)]) {
        for (name, event) in events {
            assert_eq!(event["seq"].as_u64().unwrap(), state["seq"].as_u64().unwrap() + 1, "no gaps");
            state["seq"] = event["seq"].clone();
            if *name == GAMES_EVENT {
                let mut games: Vec<Value> = state["games"].as_array().unwrap().clone();
                let removed: Vec<&str> = event["removed"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
                games.retain(|g| !removed.contains(&g["id"].as_str().unwrap()));
                for up in event["upserts"].as_array().unwrap() {
                    match games.iter_mut().find(|g| g["id"] == up["id"]) {
                        Some(g) => *g = up.clone(),
                        None => games.push(up.clone()),
                    }
                }
                if let Some(order) = event.get("order").and_then(Value::as_array) {
                    games.sort_by_key(|g| order.iter().position(|id| *id == g["id"]).unwrap());
                }
                state["games"] = games.into();
            } else {
                for (k, v) in event.as_object().unwrap() {
                    state[k] = v.clone();
                }
            }
        }
    }

    #[test]
    fn deltas_carry_only_what_changed_and_add_up_to_the_whole_state() {
        let (tmp, ctx) = ctx();
        let a = add(&tmp, &ctx, "Alpha");
        let b = add(&tmp, &ctx, "Beta");
        let mut ui = serde_json::to_value(ctx.state_for_ui()).unwrap();
        let mut emitter = ctx.emitter.lock().unwrap();
        // Nothing changed: nothing is sent.
        assert!(emitter.diff(ctx.snapshot()).is_empty());

        // One game changes: only it is sent, and nothing about the rest.
        ctx.library.lock().unwrap().set_favorite(&a.id, true).unwrap();
        let events = emitter.diff(ctx.snapshot());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, GAMES_EVENT);
        assert_eq!(events[0].1["upserts"].as_array().unwrap().len(), 1);
        assert_eq!(events[0].1["upserts"][0]["id"], a.id.as_str());
        assert!(events[0].1.get("order").is_none(), "the order is only sent when it changes");
        apply(&mut ui, &events);

        // A status change: only the status is sent.
        ctx.activity.lock().unwrap().busy.insert(b.id.clone());
        let events = emitter.diff(ctx.snapshot());
        assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), vec![STATUS_EVENT]);
        assert_eq!(events[0].1["busy"], serde_json::json!([b.id]));
        assert!(events[0].1.get("games").is_none());
        apply(&mut ui, &events);
        ctx.activity.lock().unwrap().busy.clear();
        let events = emitter.diff(ctx.snapshot());
        apply(&mut ui, &events);

        // Removed and added games, and the order. (Straight in the library: the app's
        // own operations would emit, and so move the baseline, themselves.)
        ctx.library.lock().unwrap().remove(&a.id).unwrap();
        let exe = tmp.path().join("games").join("Gamma").join("game.exe");
        let input = GameInput { name: "Gamma".into(), exe_path: exe.to_string_lossy().into_owned(), ..Default::default() };
        let c = ctx.library.lock().unwrap().add(&input, Utc::now()).unwrap();
        let events = emitter.diff(ctx.snapshot());
        let games = events.iter().find(|e| e.0 == GAMES_EVENT).unwrap();
        assert_eq!(games.1["removed"], serde_json::json!([a.id]));
        assert_eq!(games.1["order"], serde_json::json!([b.id, c.id]));
        apply(&mut ui, &events);

        // Applied in order, the events give exactly the state the app holds.
        let mut whole = serde_json::to_value(ctx.snapshot()).unwrap();
        whole["seq"] = ui["seq"].clone();
        assert_eq!(ui, whole);
    }

    #[test]
    fn get_state_is_the_new_baseline_and_carries_the_seq() {
        let (tmp, ctx) = ctx();
        let a = add(&tmp, &ctx, "Alpha");
        let first = ctx.state_for_ui();
        ctx.library.lock().unwrap().set_favorite(&a.id, true).unwrap();
        ctx.emit();
        let second = ctx.state_for_ui();
        assert!(second.seq > first.seq, "events were sent in between");
        // Right after get_state nothing is owed: the next emit sends nothing.
        let before = ctx.emitted.lock().unwrap().len();
        ctx.emit();
        let last = ctx.emitted.lock().unwrap()[before];
        assert_eq!((last.events, last.delta_bytes), (0, 0));
        assert!(last.whole_bytes > 300, "before, every emit sent the whole state");
    }
}
