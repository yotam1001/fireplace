# Round 3 plan: leaner code, three removals, three features, five UI changes, better motion

Baseline (commit 88f6cfb): 43,716 code lines (non-blank, non-comment; rust 18.4k incl. inline
tests, test files 8.3k, TS 9.5k, CSS 6.0k, dev mock 1.35k), 4,861 comment lines.

Owner's goals: delete up to 3 features that are genuinely not useful; add 3 features that change
the UX; 5 UI changes (at least one a redesign, at least one a removal); reduce code as far as it
goes toward 50% **without losing any feature, safety guarantee or meaningful test coverage**;
better animations. An audit found 50% is not reachable without losing features: the honest
target is the safe reductions below plus removing comments that restate the code.

## Ground rules for every batch

- No feature or behaviour lost unless this plan names it. Backup integrity, restore rollback,
  GC grace periods, strict cleanup listing, journal ordering: untouched in behaviour.
- No line-count tricks: do not join statements onto one line, do not reformat files to be denser.
  Code lines are counted non-blank, non-comment, as they are written today.
- Comments that explain *why* (safety rules, ordering, races, Windows quirks) stay. Comments that
  restate *what* the next lines do go.
- Tests keep their coverage. Duplicated helpers may be shared; scenarios stay.
- `npm test` (vitest + cargo test --workspace), `npm run typecheck`, and
  `cargo clippy --workspace --all-targets` clean before committing.

## Phase 1: reduction (parallel, disjoint files)

- **A. CSS** (`src/styles.css`, `src/styles/*.css`, `src/overlay/overlay.css`): remove dead rules
  (`.btn-square`, `.icon-btn-large`, `.folder-row`/`.folder-open`, `.hide-narrow`, `.facts-row`,
  `--ember-deep`, and any other selector a grep proves unused, minding dynamically built names like
  `card-alert-${tone}`); merge identical rule bodies into grouped selectors without renaming
  classes or changing the cascade; share design tokens between the app and the overlay.
- **B. TS** (`src/components/**`, `src/lib/**`, `src/types.ts`, `src/api.ts`, `src/App.tsx`):
  a `useAction()` hook for the busy-flag + try/catch + error toast + finally pattern; a `<Panel>`
  component for `section.panel > header.panel-head > div.panel-titles > h2`; `<SwitchRow>`;
  `ConfirmDialog` owning its try/close/toast and a shared dialog footer; `useLoad()` for the
  `let alive = true` load effects; type aliases (`LaunchProfileInput`); reuse `describeFlush`;
  remove `forgetSuggestions`; comments.
- **C. Rust core** (`src-tauri/crates/fireplace-core/**`): one configurable provider double in
  place of `Flaky`/`Picky`/`Lagging`/`LagsOnce`; move test-only functions into test code;
  collapse the `flush_queue*` forwarders; small duplicates (`stage_blobs_reporting`, Drive
  upload); comments in `backup.rs`/`archive.rs` and elsewhere.
- **D. Rust app** (`src-tauri/src/**`): shared `test_support` (`wait_until`, image encoders, rigs,
  settle); macro for the `Observed` pass-through methods; share setup between `bytes_tests.rs` and
  `media_bytes_tests.rs` keeping every check; `strip_verbatim` reuse; comments in `app.rs`,
  `launch.rs` and elsewhere.

## Phase 2: removals, features, UI (after phase 1 merges)

Removals:
1. The in-window unlock toast (`UnlockToasts`, its queue in `achievementStore.ts`, `.unlock*`
   CSS). It only shows when pop-ups over the game are off, behind the game, and still chimes.
   Unlocks seen live still update an open Achievements tab.
2. The editable "Backup folder name" (`backupKey`) in the Edit dialog: changing it orphans the
   existing backups; the new-PC flow covers re-linking.
3. "Choose a cover image after adding" in the Add dialog: artwork is matched automatically and
   the game page opens right after adding, with Change artwork one click away.

Features:
1. **Saves spotted after play.** A game with no save folder is watched while it runs: the known
   save roots (and the game folder) are compared before and after, and the folders created or
   changed are offered on exit ("Spotted saves from this session: %APPDATA%\... [Use and back up
   now]"), on the game page and as a notice.
2. **Desktop and Start menu shortcuts that go through Fireplace** (`Fireplace.exe --play <id>`,
   passed to the running copy), so sessions and backups happen however the game is started.
3. **Watched library folders.** Folders Fireplace looks in at start (and on request) for new games
   and for games whose executable has gone missing; the library shows a short banner to review
   the new ones (the scan checklist) or relocate/remove the missing ones.

UI changes:
1. Redesign: the game Overview. Save protection full width on top; achievements and activity
   beneath, evenly; the achievements card shows the latest unlock icons; no card, tab or bar stat
   for achievements when they are off. The 100% badge no longer contradicts a 0/15 count when the
   unlock files are gone ("15/15, earned before; the files aren't on this PC now").
2. Removal: the sidebar's separate Favourites group (each favourite is listed twice). Favourites
   sort first in "All games" with a star.
3. Removal: the upload-queue panel and the static tray note in Settings, Backups (the title-bar
   activity indicator and the Saves page show the queue).
4. Saves page: set up a save folder in place (use a suggestion, pick another, choose a folder)
   without leaving for the game page.
5. Title-bar search from any page shows a dropdown of matching games (arrows, Enter to open)
   instead of jumping to the library on the first key.

Owner requests added mid-round:

- **No "AI-looking" highlights.** Remove decorative accent glows and flourishes: the orange
  curved/left bar on the selected item in the Settings sub-nav and the sidebar, radial ember glows
  behind headings (first run "Pull up a chair", settings, game hero), gradient fills on selected
  rows/chips, glowing borders and shimmer on ordinary controls. Selected = a quiet neutral fill and
  full-strength text, as in Steam. The brand orange stays for the primary action (Play) and real
  status (warnings, running), not for decoration.
- **Achievements like Steam's** (behaviour and layout; our own sound and artwork, never Valve's
  assets):
  - Pop-up: a compact toast (about 280x76 at 100%) with the icon on the left, "Achievement
    Unlocked!" and the achievement name only, rising from the chosen corner for about 5 s, queued
    one at a time; a Settings choice of corner (bottom-right default, bottom-left, top-right,
    top-left). Progress toast: "Achievement Progress", name and "5 / 10" with a bar. The 100%
    pop-up stays (owner asked for badges) but in the same compact form.
  - Achievements tab: header "You've unlocked X/Y (Z%)" with a bar; unlocked achievements first,
    each with "Unlocked <date> @ <time>"; then locked ones sorted by global unlock rate (most
    common first) with their progress bars; hidden locked ones collapsed into "N hidden
    achievements remaining: details for each are revealed once unlocked" with a reveal option;
    global percentage on every row, rare ones (<10%) marked.
  - Game page Overview: Steam's achievements block: "You've unlocked X/Y (Z%)", a bar, a row of
    the newest unlocked icons and a row of locked icons, "View my achievements".

## Phase 3: motion

- While a game runs only one compositor-only pulse (the ember, opacity/transform); no infinite
  `filter`/`box-shadow` animations; animations pause while the window is hidden/unfocused.
- Exit transitions for modals (and the activity panel), 120-160 ms.
- Tabs: a sliding indicator and a short panel fade/rise.
- Sidebar collapse animates its width with label fades.
- Artwork "develop": lighter (no large blur on grid covers).
- An unlock seen live on the Achievements tab: icon to colour and a brief ember flash.
- Overlay pop-up: taut rise without overshoot (medal keeps its spring); ring via transform.
- Grid cross-fade on filter/sort change. Reduced-motion fallbacks for every new and existing loop
  (incl. `.bg-activity-bar.is-indeterminate`, `.bg-activity-glyph`).

## Phase 4: council (Claude and Gemini Neon), fix, loop until satisfied.

## Results (master 8a389c6)

- Removed: the in-window unlock toast; the editable backup folder name; "choose a cover after
  adding". Also removed from the UI: the sidebar's Favourites group, the upload-queue panel and tray
  note in Settings > Backups, decorative glows and accent bars throughout.
- Added: saves spotted after play; shortcuts that start games through Fireplace (`--play`, per-user
  pipe); watched library folders with a missing-executable check. Achievements reworked to Steam's
  layout (compact corner toast with a corner setting, "You've unlocked X/Y (Z%)", Steam ordering,
  hidden-achievement row, Overview icon block).
- UI: Overview redesign; in-place save setup on the Saves page; title-bar search dropdown.
- Motion: one compositor-only running pulse (paints while a game runs: 932 -> 3 per 3 s on the game
  page), modal/menu exits, sliding tab indicator, sidebar fold, lighter artwork fade, live unlock
  highlight, grid cross-fade, reduced-motion fallbacks, animations paused while away.
- Code size: phase 1 removed ~800 code lines (-1.8%) with no feature lost; an audit put the honest
  ceiling at 5-8%. With the new features, the safety fixes and their tests the total is 45,688 code
  lines (+4.5% vs 43,716).
- Council (Claude + Gemini Neon, three rounds): final scores safety 9 / 9, UX 8.5 / 9, all satisfied
  for release. Live checks on the release build: achievement pop-ups over a running game (9/9) and
  `--play` warm hand-over, bad id refused, cold start hidden, exit after the session.
