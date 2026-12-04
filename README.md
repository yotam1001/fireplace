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

- A backup is a timestamped zip of the game's save folders plus a small manifest.
- Taken automatically when a game closes, or with **Back up now** (while the game is
  closed). Nothing is uploaded when the saves have not changed. Only the short zipping
  step holds the game; you can play again while the backup uploads.
- The newest *N* backups per game are kept (default 10).
- **Restore** any backup from the list. A restore is a true rollback: afterwards each
  save folder holds exactly what the backup holds, so files created since then are
  removed. Fireplace asks you to confirm, first backs up the current saves (a "Before
  restore" backup, which you can restore to undo), and only writes inside the game's
  configured save folders.
- Restoring never deletes the backup being restored, and retention is only applied
  once the restore has succeeded. "Before restore" backups are kept separately (the
  newest three) and never push your ordinary backups out.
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

Your library and settings live in `%APPDATA%\dev.fireplace.launcher\`. To try the app
against a different folder, set `FIREPLACE_DATA_DIR` to an absolute path before starting
it. A copy started that way also keeps its Google sign-in in separate Windows
Credential Manager entries, so it cannot touch the real app's.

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

1. Open **Settings**. Google Drive is already selected as the destination.
2. Paste the **Client ID**.
3. Paste the **Client secret** and click **Save**. Google issues a secret for Desktop
   clients and requires it during sign-in, so Fireplace will not start the sign-in
   without one. The two can be entered in either order. (Changing an existing Client
   ID to a different one clears the stored secret and sign-in.)
4. Click **Connect Google Drive**. Your browser opens Google's sign-in page.
5. Choose your account. Google warns that the app isn't verified — that is expected
   for a personal client in testing mode; choose **Continue**, then **Allow**.
   If Google's permission screen shows a checkbox for access to Google Drive files,
   leave it ticked; without it Fireplace cannot store anything.
6. The browser shows "Sign-in received". Go back to Fireplace: it checks that Drive
   really works and only then shows **Connected as** your address in Settings. If the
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
  trash, where Google keeps it for 30 days.

### Using a folder instead

In **Settings → Backup destination** choose **A folder on this PC** and pick any
folder on a drive of this PC (network `\\server\share` paths are not supported; map
them to a drive letter). Backups are written there as
`<folder>\<game>\<timestamp>_<type>_<hash>.zip`. The folder must be outside every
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
    src/archive.rs           Backup zip format, hashing, safe extraction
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
  capabilities/default.json  What the web view may do
```

The web view is given no file-system, shell, HTTP or dialog permissions: it can listen
for events, control its own window frame (minimise, maximise, close, drag) and call the
app's own commands, and every command validates its input in
Rust. File and folder pickers are native dialogs opened from Rust.

### Backup format

```
<timestamp>_<manual|auto|safety>_<hash8>.zip
  saves/0/...                contents of the first save folder
  saves/1/...                contents of the second, and so on
  manifest.json              game, time, kind, file count/size, content hash, source folders
```

The manifest is written last. Its hash and sizes are computed from the bytes as they
are streamed into the zip, so they always describe what the zip really contains.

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

> The Google Drive integration has **not** been run against a real Google account —
> no credentials were available while it was written. Treat the first real sign-in
> and backup as the test, and check the files appear in Drive.
