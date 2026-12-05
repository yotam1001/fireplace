<img src="assets/icon.svg" width="64" height="64" alt="">

# Fireplace

A launcher for the PC games that don't come with one — standalone, DRM-free and
downloaded games sitting in ordinary folders — with automatic backup of each game's
save files to **your own Google Drive**.

Windows 11. Built with [Tauri 2](https://tauri.app): a Rust backend and a React +
TypeScript interface.

## What it does

**Library**

- Add a game by choosing its `.exe`, or scan a folder and let Fireplace propose one game
  per subfolder (it skips uninstallers, redistributables, crash handlers and the like).
- Per game: name, launch arguments, working directory, cover art (your own image, or
  the executable's icon), and one or more save folders.
- Artwork from Steam: when you add a game, Fireplace looks its title up in Steam's
  public store and, if exactly that game is there, downloads its cover, banner,
  logo and small icon. If the match is not certain it does nothing, and you can search and pick by
  hand from the game's page. Turn **automatic artwork** off in Settings and no lookup
  is made unless you search yourself; turning it on looks up the games that have none.
  The game's title is the only thing sent (no account, no key, nothing about your PC),
  requests go only to Steam's store and image servers, and images are re-encoded
  before being stored in `artwork\<game>\` in the app's data folder.
- Cover grid, searchable sidebar, and a game page with a Play button, last played,
  total playtime and backup status.
- Launches the game, follows it until it (and anything it started) exits, and records
  the session. A hung game can be ended from its page.
- Closing the window while a game is running (or a backup is under way) does not lose
  the session: Fireplace moves to the notification area, records the playtime and
  makes the exit backup when the game ends, then exits. If Fireplace is killed or
  crashes instead, the next start picks a still-running game up again, or records
  the playtime it knows of and backs the saves up.

- Session history: every play session (start and length) is kept, the most recent
  500 per game, besides the running total.
- Achievements: for a game matched to Steam, Fireplace shows Steam's achievement list
  and marks what you have unlocked, read from the files that Steam emulators keep on
  this PC (Goldberg / GSE Saves in `%APPDATA%`; CODEX, RUNE and OnlineFix under
  `%PUBLIC%\Documents`). While a game runs, new unlocks are noticed within a few
  seconds. Those files are only ever read. The only thing sent to Steam is the game's
  app id. Turn **achievements** off in Settings and nothing is read or requested.

**Save backup**

- Backups are incremental. Each one is a small list of the game's save files with their
  content hashes; the files themselves are stored once per distinct content and shared
  by every backup that has them. A new backup uploads only the files that changed, so
  with 100 save slots and one new save, one save's worth goes up and is stored.
- Taken automatically when a game closes, or with **Back up now** (while the game is
  closed). Nothing is uploaded when the saves have not changed. Only the short step of
  reading the saves holds the game; you can play again while the backup uploads.
- The newest *N* backups per game are kept (default 10). **Pinned** backups are never
  removed and do not count towards *N* (they still take space). The app's own safety
  copies ("Before a restore", "Before an update") and backups taken during long
  sessions each have their own room, the newest three of each, so they never push your
  ordinary backups out.
- **Restore** any backup from the list. A restore is a true rollback: afterwards each
  save folder holds exactly what the backup holds, so files created since then are
  removed. Fireplace asks you to confirm, first backs up the current saves (a "Before
  a restore" backup, which you can restore to undo), and only writes inside the game's
  configured save folders.
- Restoring never deletes the backup being restored, and retention is only applied
  once the restore has succeeded.
- If Fireplace or the PC stops in the middle of a restore, the save folders are put
  back exactly as they were before that restore (all of them together, if the game
  has several) and you are told. Until that has been done the game cannot be played,
  backed up or restored. If the saves have changed in the meantime they are left
  alone instead, and the older files are kept in a `fireplace-restore-leftovers-…`
  folder beside the save folder. Nothing Fireplace cannot account for is deleted.
- Only one Fireplace runs per data folder. Starting it again brings the running one's
  window back (for example when it is waiting in the notification area).
- Two games cannot share or nest save folders (restoring one would roll back the
  other), and a restore is refused if an older library already has such an overlap.
- A restore is all-or-nothing. The backup is unpacked and fully verified beside the
  save folder before anything is replaced; if swapping the files in fails (a file is
  in use, say), the saves are put back exactly as they were.
- Save paths are stored relative to Windows folders (`%APPDATA%`, `%USERPROFILE%`, …),
  so a backup made under one Windows account restores correctly under another.
- If Google Drive can't be reached when a game closes, or nothing is connected yet,
  the backup is kept on this PC and uploaded automatically later. The game page says so
  until it has gone up. Backups waiting on this PC can be restored and deleted like any
  other, and are limited to the same number per game.
- Junctions and symbolic links inside a save folder are never followed. A backup says
  how many it left out, and Fireplace will not restore into a save folder that
  contains one.

Backups go to `GameSaves/<game>/` in your Google Drive by default. A plain folder on
this PC is available as an alternative in Settings.

## What's new in 0.2

**Incremental backups.** A backup is now a small file list plus content-addressed files
shared by every backup that has them (see [Backup format](#backup-format)), so a new
backup uploads and stores only what changed, and a restore downloads only the files that
differ from what is already on this PC. Backups made by 0.1 (single zips) are left as they
are and still list, restore and count towards retention.

**New**

1. **Steam app detection and cleaner names.** Fireplace reads the game's Steam app id from
   the files in its folder (`steam_appid.txt`, emulator `.ini` files and the like), so its
   artwork and achievements match exactly, and says where it found it. Names from repacks
   and scene releases lose their tags, version numbers and group suffixes.
2. **Emulator-aware save detection.** Save folders kept by Steam emulators (Goldberg / GSE,
   CODEX, RUNE, OnlineFix, EMPRESS, saves inside the game folder) are found by app id and
   ranked above guesses by name, each shown with where it came from and how sure Fireplace
   is. The Saves page can apply the confident suggestions for every game at once; nothing
   is set without your click.
3. **Setting up a new PC.** Games that have backups at your destination but are not in the
   library are listed; add each again (with its executable, or saves only for now), get its
   save folder from the backup, and restore it.
4. **Browse a backup and restore single files.** Open any backup's file list and restore
   just the files or folders you pick, with the same checks and safety backup as a full
   restore.
5. **Export a backup** as a plain folder or a `.zip`, readable without Fireplace.
6. **A backup before a game update.** When a game's executable has changed since it was
   last played, its saves are backed up ("Before an update") before it starts.
7. **Pin and label backups.** A pinned backup is never removed to make room; a label
   (a few words) helps you find it again.
8. **A newer save from another PC.** Each backup records which PC made it. When the newest
   backup came from another PC and is newer than the saves here, Play offers to restore it
   first. Nothing is restored without asking.
9. **Backups during long sessions** (off by default): every 30 minutes of play (you can
   change it), once the save files have been left alone for a minute. The newest three
   are kept.
10. **Launch profiles and a before-launch program.** A game can have several ways to start
    (each with its own executable, arguments and folder), picked from the Play button, and
    a program to run first (a trainer, a mod manager), optionally waited for.
11. **Achievement pop-ups over the game** (on by default). When you earn an achievement
    while playing, a pop-up rises in the corner of the screen with its icon, name and how
    many of the game's achievements you now have, with a short chime (brighter for rare
    ones). Achievements that count something (kills, pages, hours) also pop up as they pass
    each quarter of the way. The pop-up never takes focus or a click from the game; it shows
    over windowed and borderless games, not over exclusive full-screen mode. Pop-ups,
    progress and sound each have a switch in Settings, Achievements, with "Show an example".
    The chimes are made by Fireplace itself; no sound files ship with it.
12. **100% badges.** Earn every achievement in a game (counted against Steam's full list,
    not just the ones a file names) and it gets a gold badge: on its cover, beside its name
    on its page, and under a "100%" filter in the library, with a pop-up of its own when it
    happens. The badge stays if the achievement files later go (a reinstall, another PC); a
    game update that adds achievements takes it away until those are earned too.
13. **Saves spotted after play.** Play a game that has no save folder yet and Fireplace
    compares the usual save places (Documents, My Games, Saved Games, AppData, emulator
    folders, the game's folder) before and after the session. The folders the game created
    or wrote saves to are offered ("Spotted saves from your session of …"), on the game page
    and as a notice: **Use and back up now** sets the folder and takes the first backup;
    nothing is set up by itself. Caches, logs, crash dumps and browser or launcher folders
    are left out, and the look is capped at a few seconds.
14. **Shortcuts that go through Fireplace.** Manage, **Create desktop shortcut** or **Add
    to Start menu**: the shortcut starts the game through Fireplace, so the session is timed
    and the saves are backed up however you start it. If Fireplace is already open, it
    starts the game without bringing its window up; if not, it waits in the notification
    area while you play and closes once the exit backup is done. A shortcut to a game you
    have since removed says so.
15. **Watched library folders.** Settings, Library & artwork: folders Fireplace looks
    through when it starts (and on **Check now**) for games not in your library yet, also
    offered as "Watch this folder" when you scan one. Fireplace also checks that every
    game's executable is still there. The library then shows one quiet line per finding,
    "2 new games in D:\Games — Review" (the scan checklist, ready) or "1 game's executable
    is missing — Find it / Remove", each dismissable for good.

**Redesigned**

- **Library:** the large banner at the top is gone; a short **Continue** row (what is
  running, then what you played last, Play on hover) sits above the grid. In the default
  order (recently played, as a grid) the grid carries on after the games the row shows.
- **Sidebar:** cleaned-up names, an "All games" list, a dot only where a game's saves need
  something, the same right-click menu as the covers, and play time on hover.
- **Game page:** a Steam-style bar with Play (and its profiles), last played, play time,
  achievement progress, and where the saves stand with the one thing to do about them,
  then a **Manage** menu for everything else.
- **Overview:** a "Save protection" card (the folders, the last three backups, anything
  that needs doing) leads, followed by achievements and activity.
- **Saves tab:** a timeline where each backup says what changed since the one before, its
  kind, and which PC made it, with Restore and a menu (browse, export, pin, label, delete)
  per row, the total stored and what sharing unchanged files saved, and the save folders
  as cards with their size and last change.
- **Saves page, "Not set up":** each suggestion with its source and how sure it is,
  `%APPDATA%`-style short paths that never break inside a folder's name, and "Use the
  N suggested folders".
- **Settings** in sections (Backups, Google Drive, Library & artwork, Achievements,
  Updates, About & diagnostics). Google Drive setup is one list of steps with links
  straight to the right Google Cloud pages, and the client ID is checked as you paste it.
- **First run:** a third step, "Protect your saves", runs the save suggestions for the
  games you just added; a local folder is offered as an equal choice to Google Drive.
- **Adding games:** the scan is a checklist with each game's editable cleaned name, a
  switch between the executables found, its Steam match and its likely save folder, and
  one "Add N games".
- **Backups at work in the title bar:** while something is being backed up or uploaded,
  is waiting to upload, or failed, a small indicator opens a list of what is going on,
  with **Retry now** for the waiting queue.

**Also**

- **Diagnostics.** Fireplace keeps a small log (see [Logs and diagnostics](#logs-and-diagnostics))
  and **Settings → About & diagnostics → Copy diagnostics** copies what a bug report needs.
  If the interface itself fails, an error page offers **Reload**.
- **Accessibility.** Windows contrast themes are supported, muted text meets 4.5:1
  contrast, notifications are announced by screen readers, and the cover grid, the list
  and the sidebar's game list are each one Tab stop that the arrow keys move through.

**Removed**

- The large "feature" banner at the top of the library (it repeated the sidebar's "Running
  now", the recently played games and the first cover).
- The "Running" filter (what is running is in the sidebar and the Continue row).
- Controls the game page had twice: the second **Back up now** in the Saves tab, and Play,
  Back up, Open game page and the favourite star in the page's right-click menu (each is
  in the bar under the banner).

Also cleaned up: code only the tests used since backups became incremental.

## Install

Download the installer (`Fireplace_<version>_x64-setup.exe`) from the
[releases page](https://github.com/yotam1001/fireplace-releases/releases/latest) and
run it. Fireplace then keeps itself up to date (see [Releases and updates](#releases-and-updates)).

- **Windows SmartScreen.** The installer is not code-signed with a Windows (Authenticode)
  certificate, so the first time you run it Windows may show *Windows protected your PC*.
  Choose **More info → Run anyway**. Updates are still verified: the app installs only
  update packages signed with Fireplace's own update key.
- **Uninstalling** (Windows Settings → Apps) removes the program but leaves your data:
  the library, settings, artwork, logs and any backups still waiting on this PC stay in
  `%APPDATA%\dev.fireplace.launcher\`, and the Google sign-in stays in Windows Credential
  Manager. Backups already in Google Drive or your backup folder are never touched.
  To remove everything, choose **Disconnect** in Settings first, then delete that folder
  after uninstalling.

## Logs and diagnostics

Fireplace writes `fireplace.log` in `%APPDATA%\dev.fireplace.launcher\logs\`: start-up,
every operation that failed (with the message you were shown), crashes, and interface
errors. It is capped at 1 MB, with the two previous files kept beside it
(`fireplace.1.log`, `fireplace.2.log`). Before anything is written, sign-in tokens, the
client secret, sign-in codes, email addresses and your Windows user folder are removed.

**Settings → About & diagnostics → Copy diagnostics** copies the version, a summary of
your setup (counts and switches, no game names) and the end of the log, ready to paste
into a bug report. If the interface itself breaks, the error page offers **Reload** and
the same **Copy diagnostics**.

## Run it

Requirements: [Node.js](https://nodejs.org) 20 or newer, [Rust](https://rustup.rs)
(stable, MSVC toolchain), the Visual Studio 2022 Build Tools with the "Desktop
development with C++" workload, and the WebView2 runtime (included with Windows 11).

```powershell
npm install
npm run dev        # run the app with live reload
```

Other scripts:

| Command | What it does |
| --- | --- |
| `npm run typecheck` | Type-check the interface |
| `npm run build` | Type-check and build the interface into `dist/` |
| `npm test` | Interface unit tests, then all Rust tests |
| `npm run package` | Build the release app and its installer (`src-tauri/target/release/bundle/`) |
| `npm run tauri -- build --debug --no-bundle` | A debug `fireplace.exe` with the interface built in |
| `npm run version:set 0.1.2` | Set the app version everywhere it is written |
| `npm run release` | Build, sign and publish a release from this PC (see below) |

Your library and settings live in `%APPDATA%\dev.fireplace.launcher\`. To try the app
against a different folder, set `FIREPLACE_DATA_DIR` to an absolute path before starting
it. A copy started that way also keeps its Google sign-in in separate Windows
Credential Manager entries, so it cannot touch the real app's.

## Releases and updates

Installers are published to the public repository
[yotam1001/fireplace-releases](https://github.com/yotam1001/fireplace-releases) (this source
repository stays private). It holds only release files: the installer, its signature and
`latest.json`, the small file the app reads to find out about new versions.

**How users get updates.** Fireplace reads
`https://github.com/yotam1001/fireplace-releases/releases/latest/download/latest.json` a few
seconds after it starts and every six hours (switch this off in **Settings → Updates**, which
also has **Check for updates**, the current version and the last check time). A newer version
is downloaded in the background and its signature is checked against the public key built
into the app (`plugins.updater.pubkey` in `tauri.conf.json`); an installer that does not match
is never installed, and the signature must also name the version the manifest announces
(`requireSignedVersion`). A calm notice then offers **Restart to update**. Nothing is
installed while a game is running, a backup, restore or upload is in flight, or an interrupted
restore is still unsettled: Fireplace says why and offers **Update when I'm done**, which
installs as soon as that work is finished (if the window was closed meanwhile, Fireplace
updates and stays closed). The installer runs in passive mode, for the current user, and starts
the new version. A failed check (offline, GitHub limiting requests, a missing manifest, a bad
signature) changes nothing: the reason is shown in Settings only and written to `updates.log`
in the data folder.

The web view has no updater permission; the app's own commands drive the updater from Rust.

### Cutting a release

1. `npm run version:set 0.1.2` sets the version in `package.json`, `package-lock.json`,
   `src-tauri/tauri.conf.json`, both `Cargo.toml` files and `Cargo.lock`.
2. Write the notes in `release-notes/0.1.2.md` (plain text; shown in the app and on the release).
3. Commit both on master and push.
4. Then either:
   - **GitHub Actions:** `git tag v0.1.2 && git push origin v0.1.2`. The `Release` workflow
     (`.github/workflows/release.yml`) checks that the tag matches the version, runs
     `npm test`, builds and signs the NSIS installer with
     [`tauri-apps/tauri-action@v1`](https://github.com/tauri-apps/tauri-action) and publishes it,
     its `.sig` and `latest.json` as a release of `fireplace-releases`. It needs
     `RELEASES_TOKEN` (below).
   - **This PC:** `npm run release` (`scripts/release.ps1`). It requires a clean master, runs
     `npm test`, builds with the signing key from `%USERPROFILE%\.fireplace-signing\`, writes
     `latest.json`, creates the release in `fireplace-releases` with `gh` and pushes the tag
     (the workflow that tag starts sees the release exists and does nothing).
     `npm run release -- -DryRun` builds everything without publishing.

v0.1.1 was published with the local script. The workflow's build-and-publish path has not run
yet (it needs `RELEASES_TOKEN`); watch the first tagged release made through it.

Publishing a release makes it the one every installed copy updates to; there is no staged
rollout. To withdraw a bad release, delete it (or mark an older one as *Latest*) in
`fireplace-releases`.

### The `RELEASES_TOKEN` secret

The workflow runs in this repository but publishes to another one, which the built-in
`GITHUB_TOKEN` cannot write to. Create a token limited to that one repository:

1. GitHub → **Settings → Developer settings → Personal access tokens → Fine-grained tokens →
   Generate new token**.
2. Name: `fireplace-releases publishing`. Resource owner: **yotam1001**. Expiration: your
   choice (a year is reasonable; the workflow fails with a clear message once it expires).
3. Repository access: **Only select repositories → `yotam1001/fireplace-releases`**.
4. Permissions → Repository permissions: **Contents: Read and write**. (Metadata: Read-only is
   added automatically.) Nothing else.
5. Generate, copy the token, then in **this** repository open **Settings → Secrets and variables
   → Actions → New repository secret**, name it `RELEASES_TOKEN` and paste the token.
   (Or: `gh secret set RELEASES_TOKEN -R yotam1001/steam-launcher-for-downloaded-games-with-back-up-to-drive`
   and paste it at the prompt.)

### The signing key

Updates are signed with a private key that lives only on the release PC, in
`%USERPROFILE%\.fireplace-signing\` (`fireplace-updater.key`, its password in
`fireplace-updater.key.password`, and the public key `fireplace-updater.key.pub`). The folder
is readable only by your Windows account. The same key and password are stored as the
encrypted Actions secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
of this repository, which GitHub never shows again.

> **Back the key folder up somewhere safe (an encrypted drive or a password manager).** If the
> key or its password is lost, installed copies of Fireplace can never receive another update:
> they accept only installers signed with this key, and a new key would mean every user
> reinstalling by hand. Never commit it, and never put it anywhere public.

### Trying an update locally

A copy started with `FIREPLACE_DATA_DIR` (its own data folder) may also be given
`FIREPLACE_UPDATE_ENDPOINT=http://127.0.0.1:<port>/latest.json` to read a manifest served from
this PC. Anything else is ignored (another host, https, the normal data folder), and the
signature is still checked against the real public key, so a test installer must be signed
with the real key.

## Connect Google Drive

Fireplace does not ship with Google credentials. You create a free OAuth client in your
own Google Cloud project and paste its ID into the app; Fireplace then signs in as you,
with access limited to the files it creates. This takes about five minutes, once.

### 1. Create a Google Cloud project

1. Open <https://console.cloud.google.com/> and sign in with the Google account whose
   Drive you want to use.
2. In the project picker at the top, choose **New project**, give it any name (for
   example "Fireplace backups"), and create it. Make sure it is the selected project.

### 2. Enable the Google Drive API

1. Go to **APIs & Services → Library**.
2. Search for **Google Drive API**, open it, and click **Enable**.

### 3. Set up the consent screen (testing mode)

1. Go to **APIs & Services → OAuth consent screen** (Google now calls this area
   **Google Auth Platform**) and click **Get started**.
2. App name: anything, e.g. "Fireplace". Support email: your address.
3. Audience: **External**.
4. Contact email: your address. Accept the policy and create.
5. Open **Audience**. Leave the publishing status on **Testing**, and under
   **Test users** click **Add users** and add your own Google address.

### 4. Create the OAuth client

1. Go to **Clients** (or **APIs & Services → Credentials**) and choose
   **Create client** / **Create credentials → OAuth client ID**.
2. Application type: **Desktop app**. Name: anything.
3. Create it, then copy the **Client ID** (it ends in `.apps.googleusercontent.com`)
   and the **Client secret**.

### 5. Connect in Fireplace

Settings → **Google Drive** lists these same steps, each with a link to its page in the
Cloud console, followed by:

1. Make sure Google Drive is the destination (Settings → **Backups**; it is the default).
2. Paste the **Client ID**. Fireplace checks its shape as you paste it, and says so if
   you pasted the secret by mistake.
3. Paste the **Client secret** (it is saved when you press Enter or leave the field). Google issues a secret for Desktop
   clients and requires it during sign-in, so Fireplace will not start the sign-in
   without one. The two can be entered in either order. (Changing an existing Client
   ID to a different one clears the stored secret and sign-in.)
4. Click **Connect Google Drive**. Your browser opens Google's sign-in page.
5. Choose your account. Google warns that the app isn't verified — that is expected
   for a personal client in testing mode; choose **Continue**, then **Allow**.
   If Google's permission screen shows a checkbox for access to Google Drive files,
   leave it ticked; without it Fireplace cannot store anything.
6. The browser shows "Sign-in received". Go back to Fireplace: it checks that Drive
   really works and only then shows **Connected as** your address in Settings (the setup
   steps are then folded into that one line until you disconnect). If the
   Drive API is not enabled, or the Drive permission was not granted, it stays
   disconnected and tells you which.

**Keep in mind**

- **Testing mode sign-ins expire after 7 days.** Google limits refresh tokens for
  projects whose consent screen is in *Testing*. When that happens Fireplace shows
  "Reconnect needed", keeps new backups on this PC, and uploads them once you click
  **Reconnect**. To avoid the weekly reconnect, open **Audience** in the Cloud console
  and click **Publish app**; the `drive.file` permission Fireplace uses is non-sensitive,
  so Google does not require a verification review for it.
- Fireplace requests only `https://www.googleapis.com/auth/drive.file`. It cannot see or
  change anything in your Drive that it did not create.
- Because of that, backups are tied to the OAuth client that made them. Keep using
  the same Cloud project (on any PC) and Fireplace will find them again.
- The Client ID is stored in `settings.json`; it is not a secret. The client secret
  and the sign-in token are stored in **Windows Credential Manager** (under "Fireplace"),
  never in a file. **Disconnect** removes the token and asks Google to revoke it.
- Deleting a backup, or retention removing an old one, moves the file to your Drive's
  trash, where Google keeps it for 30 days; so do the stored files no remaining backup
  needs any more.

### Using a folder instead

In **Settings → Backups** choose **A folder on this PC** and pick any
folder on a drive of this PC (network `\\server\share` paths are not supported; map
them to a drive letter). Backups are written there as
`<folder>\<game>\<timestamp>_<type>_<hash>.snapshot.json`, with the save files they
share in `<folder>\<game>\blobs\`. The folder must be outside every
game's save folders. If it is on a drive that is unplugged, backups wait on this PC
until it is back.

## How it is put together

```
src/                         React interface (presentation only)
src-tauri/
  crates/fireplace-core/        All real logic. No Tauri or UI dependencies.
    src/library.rs           Library + settings: validation, atomic JSON storage
    src/scan.rs              Folder scan and executable scoring
    src/suggest.rs           Save-folder suggestions
    src/paths.rs             Windows path helpers and %TOKEN% paths
    src/snapshot.rs          Incremental backup format: manifests and content blobs
    src/archive.rs           Older zip format, hashing, safe extraction and swap
    src/backup.rs            Backup / restore / retention / offline queue
    src/provider.rs          The destination trait, the local folder, the queue
    src/drive.rs             Google Drive destination (Drive v3 REST)
    src/oauth.rs             OAuth: PKCE, loopback redirect, tokens
    src/artwork.rs           Steam store search, title matching, artwork locations
    src/achievements.rs      Local unlock files, Steam's achievement list, unlock watching
    src/http.rs              The HTTP seam (real client + what tests replace)
  src/                       The desktop shell
    app.rs                   App state and operations
    commands.rs              Tauri commands (input checks, then call app.rs)
    launch.rs                Start a game and wait for it
    art.rs                   Cover import, artwork re-encoding, executable icon extraction
    secrets.rs               Windows Credential Manager
    history.rs               Play-session history
    app_achievements.rs      Achievements in the app: cache, icons, watcher
    updates.rs               Update checks, background download, install when idle
  capabilities/default.json  What the web view may do
```

The web view is given no file-system, shell, HTTP or dialog permissions: it can listen
for events, control its own window frame (minimise, maximise, close, drag) and call the
app's own commands, and every command validates its input in
Rust. File and folder pickers are native dialogs opened from Rust.

### Backup format

```
<game>/
  <timestamp>_<kind>_<hash8>.snapshot.json
                             kind: manual, auto (after playing), safety (before a
                             restore), preUpdate (before an update) or session (during
                             play); game, time, source folders, content hash, the PC
                             that made it, and every file: folder index, path, size,
                             time, SHA-256
  <backup>.note.json         only for a pinned or labelled backup (in Google Drive the
                             pin and label are properties of the manifest file instead)
  blobs/<sha256>             one file's content, zlib-compressed, named by the SHA-256
                             of the uncompressed bytes; shared by every backup with it
```

A backup sends the blobs the destination does not have first and its manifest last,
so a stored manifest never names a missing blob. Changed files are read once into the
blob, and the manifest records the hash of exactly the bytes stored. Deleting a
backup (or retention) is followed by garbage collection: blobs that no stored backup
and no backup still waiting on this PC needs are removed. It runs under a per-game lock
that new backups also take while they decide which stored blobs they can count on, and
it does nothing if any backup's file list cannot be read. A backup made offline keeps
the blobs it needs on this PC (once, however many backups are waiting) and uploads only
those the destination lacks.

Clean-up never deletes a blob stored in the last 24 hours (on Drive, measured by
Google's clock, so a PC clock that is off cannot shorten it); what it leaves for that
reason is cleaned up once it is old enough, at the next backup, round of uploads or
start. If a file there that looks like a backup cannot be read, clean-up deletes nothing
and names the file once, so it can be removed. A waiting backup that counts on a blob
another PC's clean-up removed meanwhile is put right from the save files where they
still hold it; otherwise the saves are backed up again in its place, and it stays on
this PC marked incomplete (never sent, never pruned, never deleted by this). It cannot be
restored whole, but the files it does have can be restored from **Browse files** (the
missing ones are shown as such) and exported. Nothing is put right while the game has no save
folders, while a restore of it is unsettled, or for a backup made while a different
destination was set.

Limit: a folder kept in step between two PCs by a sync client (OneDrive, Dropbox, a NAS
tool), each PC with Fireplace pointing at it. Fireplace only sees what the sync client
has delivered so far. If it takes longer than a day to deliver one PC's backup to the
other, the other PC's clean-up can remove a blob that backup needs, and the backup is
then missing a file. Restoring it is refused cleanly and changes nothing (every other
backup is unaffected). Google Drive narrows this to a clean-up and a backup happening on
two PCs at nearly the same moment; a restore of an affected backup refuses cleanly. One
PC per folder does not have this gap.

Backups made by earlier versions are single zips (`saves/<folder index>/...` plus a
`manifest.json`). They still list, restore, count towards retention and can be deleted;
nothing converts them. The content hash is computed the same way in both formats, so
"no changes since the last backup" works across them.

On restore of an incremental backup every blob it needs is fetched first; if any is
missing the restore is refused before anything is touched. Each blob is decompressed
and hashed as it is unpacked and must match the hash it is filed under.

On restore, a folder in the backup is written only if its recorded location resolves,
on this PC, to one of the game's configured save folders; anything else is skipped and
reported. Before anything in a save folder is touched, the archive is checked (entry
names, so `..` or absolute paths reject it whole; links; number of entries) and then
unpacked into a `.fireplace-restore-…` folder beside the save folder, where every
entry's CRC and the manifest's content hash are verified and the decompressed size is
capped at what the manifest states. Only then are the contents of the save folder
exchanged for the unpacked files; files that are not in the backup are removed.

## Tests

```powershell
npm test
```

The Rust tests use temporary folders throughout, including a full
backup → change → restore round trip. The Google Drive code is tested against an
in-memory stand-in for Google's token endpoint and the Drive API (sign-in exchange,
token refresh and revocation, folder lookup, chunked resumable upload and resume,
listing, download, trash, retention, and queue-when-offline).

The Steam artwork code is tested the same way, against a scripted stand-in for Steam.

A few extra tests talk to real servers (Google's without credentials, to check the
network layer; Steam's store, to check search and artwork). They need internet and run
only on request:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --workspace -- --ignored
```

Besides the tests, the Google Drive integration has been run against a real Google
account: sign-in, backup, restore, and files shared between backups being stored only
once were checked live on 2026-12-04.
