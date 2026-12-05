# Bytes moved

The v0.2 goal (see `docs/v0.2-plan.md`, section 1) is to move at least 50% fewer bytes
over a fixed reference session, on the total and on each channel. This file records the
measurements. They come from one test:

```
cd src-tauri
cargo test -p fireplace bytes_tests -- --nocapture
```

## How it is measured

`src-tauri/src/bytes_tests.rs` builds the library the session starts from, then runs
the session in a child process of its own (so nothing else the test runner does at the
same time is counted) and prints a table per step plus the full counters as JSON.

- **Network**: every request and response through `CountingHttp`
  (`fireplace-core/src/metered.rs`). Google is the in-memory `FakeDrive`, Steam is
  `MockSteam`. Counted: request line, headers and body; status line, headers and body
  (a download streamed to a file counts by its size). The fakes send far fewer headers
  than real servers, so a fixed 120 bytes per request and 500 bytes per response are
  added: fewer requests then shows, as it does on a real connection. `FakeDrive` answers
  JSON indented (as Google's APIs do unless asked for `prettyPrint=false`) and returns
  only the `files(...)` fields asked for (as Drive does).
- **Disk**: the bytes the process read and wrote, from Windows' own per-process I/O
  counters (`GetProcessIoCounters`). This needs no adapter at each file access, so any
  new code is measured too. A hard link moves no bytes and counts as none.
- **IPC**: the JSON size of each command's result (what Tauri sends back) and of every
  event the app emits (`AppCtx::record_event`, called at every `emit` site in tests).

The session's own write of the changed save is the game's, not Fireplace's, and is not
counted.

### The reference session

10 games, all matched to Steam (cover, hero, logo, icon) with 40 achievements each and
their lists already fetched (fresh, so the start makes no Steam request); Google Drive as
the destination, retention 10; each game 10 MiB of saves in 25 files (data that
compresses to about 60%), already backed up twice. Stored artwork per game: cover 100 KB,
hero 221 KB, logo 11 KB, icon 1 KB (sizes like real Steam art after Fireplace's
re-encoding). The first game's achievement icons were already seen once.

Steps, with the commands the interface sends for each:

| Step | What the interface asks for |
|---|---|
| start | a new `AppCtx` on the library, `startup()`, `get_state`, the sidebar's 10 icons (`get_art icon`) |
| view grid | 10 covers (`get_art cover`) |
| open 3 game pages | per page: `get_art hero` and `logo`, `list_backups`, `list_sessions`, `suggest_save_folders` |
| open the Achievements tab | `get_achievements`, 40 × `get_achievement_icon` |
| back up | one 500 KiB save changed, then `backup_now` |
| reload the backup list | `list_backups` (the game page reloads when the backup status changes) |
| restore the previous backup | `restore_backup` of the second-newest backup |
| reload the backup list | `list_backups` |

The **backup-only session** is the start plus the backup step alone, so the result is not
overstated by the restore, which dominates the reference session.

## Baseline

Measured on the commit the plan landed on (`9500bea`), plus only the harness. MB = 10^6 bytes.

### Reference session

| Step | Network | Requests | Disk read | Disk written | IPC |
|---|---:|---:|---:|---:|---:|
| start | 0 | 0 | 0.11 MB | 0 | 0.03 MB |
| view grid | 0 | 0 | 1.00 MB | 0 | 1.33 MB |
| open 3 game pages | 0.03 MB | 19 | 0.69 MB | 0 | 0.93 MB |
| open the Achievements tab | 0 | 0 | 0.46 MB | 0 | 0.09 MB |
| back up | 0.34 MB | 17 | 11.33 MB | 0.34 MB | 0.05 MB |
| reload the backup list | 0.01 MB | 5 | 0 | 0 | 0.00 MB |
| restore the previous backup | 6.44 MB | 43 | 17.38 MB | 16.88 MB | 0.05 MB |
| reload the backup list | 0.01 MB | 5 | 0 | 0 | 0.00 MB |
| **Total** | **6.83 MB** | **89** | **30.98 MB** | **17.22 MB** | **2.48 MB** |

Per channel: **network 6.83 MB, disk 48.20 MB, IPC 2.48 MB** (total 57.5 MB). Of the
IPC, 2.27 MB is the 26 artwork images sent as base64 data URLs and 0.10 MB is events
(each `state-changed` carries the whole app state, about 9 KB).

### Backup-only session

| Step | Network | Requests | Disk read | Disk written | IPC |
|---|---:|---:|---:|---:|---:|
| start | 0 | 0 | 0.11 MB | 0 | 0.03 MB |
| back up | 0.35 MB | 19 | 11.33 MB | 0.34 MB | 0.05 MB |
| **Total** | **0.35 MB** | **19** | **11.44 MB** | **0.34 MB** | **0.08 MB** |

### Where the bytes go (baseline)

- The restore downloads every blob of the backup (about 6.4 MB compressed) although 24
  of its 25 files are already in the save folder unchanged, then unpacks all 10 MiB into
  staging (written), and reads every save once more for the safety backup.
- A backup reads all 10 MiB of saves to hash them, to find the one 500 KiB file that changed.
- Every Drive call first checks that the remembered folder still exists (`folder_is_live`),
  and the backup and its pruning list the game's backups and blobs several times: 17
  requests for one backup that sends one blob.
- Drive's JSON comes back indented.
