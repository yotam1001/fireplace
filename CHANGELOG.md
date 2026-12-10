# Changelog

Per-version notes, as shown in the app, are in [release-notes/](release-notes/).
This file keeps the longer write-up of the 0.2 release.

## 0.2

**Incremental backups.** A backup is now a small file list plus content-addressed files
shared by every backup that has them (see [Backup format](README.md#backup-format)), so a new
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

- **Diagnostics.** Fireplace keeps a small log (see [Logs and diagnostics](README.md#logs-and-diagnostics))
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

