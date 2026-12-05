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
- **IPC**: everything that crosses from the backend to the web view: the JSON size of
  each command's result (what Tauri sends back), of every event the app emits
  (`AppCtx::record_event`, called at every `emit` site in tests, including each
  `games-changed` / `status-changed` delta), and every image the web view loads over
  the `fireplace-art` protocol: status line, headers and body, counted in
  `AppCtx::media_response`, which the real protocol handler calls. Images left IPC's
  JSON channel in Batch B, but they still cross from backend to web view, so they are
  counted here rather than dropped from the measurement.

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
| start | a new `AppCtx` on the library, `startup()` (and the artwork upgrade it starts in the background), `get_state`, the sidebar's 10 icons |
| view grid | 10 covers |
| open 3 game pages | per page: the banner and logo, `list_backups`, `list_sessions`, `suggest_save_folders`, `save_folder_stats` (the Overview's "Save protection" card; added to the harness after Batch E) |
| open the Achievements tab | `get_achievements`, 40 achievement icons |
| open the Saves tab | `backup_changes` (the timeline's "what changed"; added after Batch E) |

Before Batch B each image was a command (`get_art`, `get_achievement_icon`) answering a
base64 data URL; since, it is a `fireplace-art` URL. On the reference display (the default
1240 px window at 1x or 1.25x) the web view picks the 400x600 cover and the 1280 px banner
from each `srcset`, so that is what the harness loads.
| back up | one 500 KiB save changed, then `backup_now` |
| reload the backup list | `list_backups`, and (since the data-safety fixes' harness update) `save_folder_stats` and `backup_changes`: the game page reloads all three when the backup status changes |
| restore the previous backup | `restore_backup` of the second-newest backup |
| reload the backup list | as above |

The **backup-only session** is the start plus the backup step alone, so the result is not
overstated by the restore, which dominates the reference session.

## Result: merged master (Batches A, B, C, D)

Baseline is the commit the plan landed on (`9500bea`, before any v0.2 work) with only the
harness added; the numbers are in the next section. "Merged" is master after merging
Batch A into B + C + D, measured with this harness. MB = 10^6 bytes.

### Reference session

| Channel | Baseline | Merged master | Change | Meets −50%? |
|---|---:|---:|---:|---|
| Network | 6.83 MB (89 requests) | 0.67 MB (24 requests) | **−90%** | yes |
| Disk | 48.20 MB | 14.91 MB | **−69%** | yes |
| IPC | 2.48 MB | 0.80 MB | **−68%** | yes |
| **Total** | **57.51 MB** | **16.38 MB** | **−72%** | yes |

**Caveat: display density.** These are on the reference display (1x or 1.25x). On a dense
display (1.5x and up, or a maximised window) the web view loads the full-size cover and
banner, and IPC for images is only −36% (see "Images" below): there IPC does **not** meet
−50%.

**An everyday session, without the restore** (start, grid, 3 game pages, Achievements,
back up, reload the list), summed from the step tables (rounded per step), because the
restore's safety read dominates the headline:

| Channel | Baseline | Merged master | Change | Meets −50%? |
|---|---:|---:|---:|---|
| Network | 0.38 MB (41 requests) | 0.35 MB (21 requests) | −8% | **no**: it is almost all the one new blob, which has to go up |
| Disk | 13.93 MB | 2.75 MB | **−80%** | yes |
| IPC | 2.43 MB | 0.79 MB | **−67%** | yes (reference display only) |
| **Total** | **16.74 MB** | **3.89 MB** | **−77%** | yes |

| Step | Network | Requests | Disk read | Disk written | IPC |
|---|---:|---:|---:|---:|---:|
| start | 0 | 0 | 0.01 MB | 0 | 0.03 MB |
| view grid | 0 | 0 | 0.40 MB | 0 | 0.40 MB |
| open 3 game pages | 0.02 MB | 14 | 0.27 MB | 0 | 0.28 MB |
| open the Achievements tab | 0 | 0 | 0.46 MB | 0 | 0.07 MB |
| back up | 0.33 MB | 7 | 1.27 MB | 0.34 MB | 0.01 MB |
| reload the backup list | 0 | 0 | 0 | 0 | 0.00 MB |
| restore the previous backup | 0.32 MB | 3 | 11.31 MB | 0.84 MB | 0.00 MB |
| reload the backup list | 0 | 0 | 0 | 0 | 0.00 MB |
| **Total** | **0.67 MB** | **24** | **13.73 MB** | **1.18 MB** | **0.80 MB** |

Where the 0.80 MB of IPC goes: 0.75 MB is the 66 images over the protocol (10 icons, 10
covers at 400x600, 3 banners at 1280 px, 3 logos, 40 achievement icons; headers
included), 0.03 MB command results (`get_state` 9.8 KB, `get_achievements` 10 KB,
`suggest_save_folders`, `list_backups`), and 0.02 MB events: 4 `games-changed` and 10
`status-changed` deltas (18 KB in all, against ~9 KB per emit when every emit sent the
whole state) plus 11 `progress` events.

### Backup-only session

| Channel | Baseline | Merged master | Change | Meets −50%? |
|---|---:|---:|---:|---|
| Network | 0.35 MB (19 requests) | 0.33 MB (11 requests) | −5% | **no** (see below) |
| Disk | 11.77 MB | 1.62 MB | **−86%** | yes |
| IPC | 0.08 MB | 0.04 MB | **−56%** | yes |
| **Total** | **12.20 MB** | **1.99 MB** | **−84%** | yes |

Network in the backup-only session cannot halve: it is almost all the one new blob (the
changed 500 KiB save, compressed to about 320 KB), which has to be uploaded. What could go,
went: 19 requests became 11, and the JSON around them is compact.

### Images: what the harness's synthetic art does not show

The harness's pictures are synthetic. Batch B measured the same views with ten real Steam
games' public artwork (`docs/bytes-media.md`, `media_bytes_tests.rs`): images and state
over IPC 2.75 MB → 1.24 MB (**−55%**), image reads from disk −39%. On a dense display (1.5x
and up, or a maximised window) the web view loads the full-size banner and cover, and IPC
for images is −36% there: base64 is gone, but the image itself is the same. Achievement
icons (small JPEGs) save only the base64 overhead (−20%). With real art, then, IPC meets
−50% on the reference display and not on a dense one. Images never cost more than before.

### Still dominant, and why it stays

Disk is 14.91 MB, of which 11.31 MB is the restore reading the current saves in full for
the safety backup (10.5 MB) and checking them before the swap. Safety backups, and since
the merge pre-update backups too, never trust the remembered hashes: they are the copy a
user falls back on when something went wrong, so they read every byte. That is a choice
for safety over bytes, kept on purpose.

## Batch E (save protection) against merged master

Batch E adds pins and labels, a record of which PC made each backup, backups during long
sessions, browsing and partial restore, export, and setting up a new PC. None of it may
move more bytes in the reference session. Exact totals from the harness, before (`5f4863d`)
and after Batch E:

| Session | Channel | Before E | After E | Change |
|---|---|---:|---:|---:|
| Reference | Network | 670,298 B (24 requests) | 670,107 B (24 requests) | −191 B |
| Reference | Disk | 14,909,064 B | 14,900,609 B | −8,455 B |
| Reference | IPC | 797,917 B | 797,917 B | 0 |
| Backup-only | Network | 330,931 B (11 requests) | 330,920 B (11 requests) | −11 B |
| Backup-only | Disk | 1,619,884 B | 1,611,374 B | −8,510 B |
| Backup-only | IPC | 35,132 B | 35,132 B | 0 |

How the new data was kept from costing bytes:

- **Which PC made a backup** lives only in the backup's own manifest (`"pc": {id, name}`,
  a 64-bit random id). It is not repeated in Drive's `appProperties`, so listings are as
  small as before; it is read from the (cached) manifest only when it is needed: the
  "newer save from another PC" check, the timeline's "on LAPTOP", and new-PC setup.
- The interface is told about a PC only when it is another one, so this PC's own backups
  serialise exactly as before.
- New settings (`sessionBackups`, `sessionBackupMinutes`) are left out of the state while
  they hold their defaults.
- The unused `format` property (the file name already says it is a snapshot) is no
  longer written to Drive.
- The manifest cache now keeps another name (a hard link) for a just-stored manifest
  instead of reading and rewriting it: the disk saving above. Manifests are never
  written in place once stored (only replaced), so the link always holds what was stored.
- Pins and labels add bytes only to the backups that have them.

## Data-safety fixes against Batch E

The fixes after the council review of v0.2 (branch `t3/fix-backup-data-safety`) trade a
few bytes for safety. The harness was first brought up to date with what the interface
asks for since Batch E (`save_folder_stats` on each game page, `backup_changes` when the
Saves tab opens and when its list reloads, see the steps table); "Before" is Batch E
(`85b656a`) run with that same updated harness, "After" is the fixes. Exact totals:

| Session | Channel | Before (E, updated harness) | After the fixes | Change |
|---|---|---:|---:|---:|
| Reference | Network | 670,107 B (24 requests) | 680,279 B (25 requests) | +10,172 B (+1.5%), +1 request |
| Reference | Disk | 14,972,377 B | 14,972,372 B | 0 |
| Reference | IPC | 799,672 B | 799,672 B | 0 |
| Backup-only | Network | 330,920 B (11 requests) | 336,890 B (12 requests) | +5,970 B (+1.8%), +1 request |
| Backup-only | Disk | 1,611,284 B | 1,611,284 B | 0 |
| Backup-only | IPC | 35,132 B | 35,132 B | 0 |

The updated harness itself (Batch E's per-page calls) adds, against the Batch E figures
above, no network, +1,755 B of IPC and +71,768 B of disk (reading the kept lists of files
for `backup_changes` and the folder listings for `save_folder_stats`).

Where the extra network goes, all on purpose:

- **+1 request per backup (+5,970 B)**: right before a backup's list of files goes up,
  the blobs it counts on without sending them are listed once more. Another PC's
  clean-up may have removed one since the listing the backup was built from; storing
  the list of files anyway would leave a backup that cannot be restored.
- **`createdTime` on every blob listed (+3,102 B over 3 game pages, +1,100 B in the
  restore)**: clean-up never deletes a blob stored in the last 24 hours, and needs to know
  when each arrived.
- Not in this session: a backup that adds no blob of its own now checks the blob folder
  is still the live one (one small request), and Drive backups carry the id of the PC
  that made them (one ~30-byte property per backup in listings) so retention can keep
  each PC's newest backup.

Reference session after the fixes, per step:

| Step | Network | Requests | Disk read | Disk written | IPC |
|---|---:|---:|---:|---:|---:|
| start | 0 | 0 | 0.01 MB | 0 | 0.03 MB |
| view grid | 0 | 0 | 0.40 MB | 0 | 0.40 MB |
| open 3 game pages | 0.03 MB | 14 | 0.27 MB | 0 | 0.28 MB |
| open the Achievements tab | 0 | 0 | 0.46 MB | 0 | 0.07 MB |
| open the Saves tab | 0 | 0 | 0.02 MB | 0 | 0.00 MB |
| back up | 0.33 MB | 8 | 1.26 MB | 0.34 MB | 0.01 MB |
| reload the backup list | 0 | 0 | 0.03 MB | 0 | 0.00 MB |
| restore the previous backup | 0.32 MB | 3 | 11.31 MB | 0.84 MB | 0.00 MB |
| reload the backup list | 0 | 0 | 0.03 MB | 0 | 0.00 MB |
| **Total** | **0.68 MB** | **25** | **13.79 MB** | **1.18 MB** | **0.80 MB** |

Against the baseline (57.51 MB) the reference session is now 16.45 MB: still **−71%**
(network −90%, disk −69%, IPC −68%).

## Round-2 data-safety fixes

Measured on branch `t3/repair-backup-gc-and-restore-safety` against the data-safety fixes
above (same harness). Network and IPC are byte-for-byte the same; disk differs by the
few small files the fixes keep (the destination recorded beside each queued backup, and
the "clean-up due" mark per game), within the harness's run-to-run noise on the
backup-only session.

| Session | Channel | Before | After | Change |
|---|---|---:|---:|---:|
| Reference | Network | 680,279 B (25 requests) | 680,279 B (25 requests) | 0 |
| Reference | Disk | 14,972,372 B | 14,976,915 B | +4,543 B (+0.03%) |
| Reference | IPC | 799,672 B | 799,672 B | 0 |
| Backup-only | Network | 336,890 B (12 requests) | 336,890 B (12 requests) | 0 |
| Backup-only | Disk | 1,611,284 B | 1,611,311 B | +27 B |
| Backup-only | IPC | 35,132 B | 35,132 B | 0 |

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

## History: Batch A alone (backup and Drive: R1, R2, R5, R6, R7, R9)

Measured on branch `t3/backup-drive-efficiency` before the merge, with the harness as it
was then. Images and IPC (R3, R4, R8, R10) are Batch B's and are not in these numbers, so
IPC had not moved yet.

### Reference session

| Step | Network | Requests | Disk read | Disk written | IPC |
|---|---:|---:|---:|---:|---:|
| start | 0 | 0 | 0.11 MB | 0 | 0.03 MB |
| view grid | 0 | 0 | 1.00 MB | 0 | 1.33 MB |
| open 3 game pages | 0.02 MB | 14 | 0.69 MB | 0 | 0.93 MB |
| open the Achievements tab | 0 | 0 | 0.46 MB | 0 | 0.09 MB |
| back up | 0.33 MB | 7 | 1.27 MB | 0.34 MB | 0.05 MB |
| reload the backup list | 0 | 0 | 0 | 0 | 0.00 MB |
| restore the previous backup | 0.32 MB | 3 | 11.31 MB | 0.84 MB | 0.05 MB |
| reload the backup list | 0 | 0 | 0 | 0 | 0.00 MB |
| **Total** | **0.67 MB** | **24** | **14.85 MB** | **1.18 MB** | **2.48 MB** |

| Channel | Baseline | After A | Change |
|---|---:|---:|---:|
| Network | 6.83 MB (89 requests) | 0.67 MB (24 requests) | **−90%** |
| Disk | 48.20 MB | 16.03 MB | **−67%** |
| IPC | 2.48 MB | 2.48 MB | 0% (Batch B) |
| **Total** | **57.51 MB** | **19.18 MB** | **−67%** |

### Backup-only session

| Channel | Baseline | After A | Change |
|---|---:|---:|---:|
| Network | 0.35 MB (19 requests) | 0.33 MB (11 requests) | −4% |
| Disk | 11.77 MB | 1.72 MB | **−85%** |
| IPC | 0.08 MB | 0.08 MB | 0% |
| **Total** | **12.20 MB** | **2.13 MB** | **−83%** |

The backup-only network figure barely moves, and cannot move much: it is almost all the
one new blob (the changed 500 KiB save, compressed to about 320 KB), which has to be
uploaded. What went is the overhead around it (19 requests down to 11; 11 rather than
the reference session's 7 because nothing has looked the folders up yet in that session).

### What moved the numbers

- **Restore (R1)**: 6.44 MB → 0.32 MB network, 34.27 MB → 12.15 MB disk. Only the one
  blob that differs is downloaded; the 24 unchanged files are hard links to the current
  ones (no bytes). What remains on disk is the safety backup's full read of the current
  saves (10.5 MB), which is kept on purpose: safety backups never trust the hash cache.
- **Backup (R2)**: 11.67 MB → 1.61 MB disk. 23 files are known by their remembered
  hash and not read; the changed save is read once (hashed while compressed); one file
  that was itself written just before the previous backup is read once more (a file
  touched in the 3 s before it is hashed is not remembered).
- **Requests (R6, R7)**: no folder check before reads (10-minute trust), one check right
  before any upload; one listing shared by a backup, its upload and its pruning, and by a
  restore and its safety backup; the game page's list served from that listing; blobs
  under 5 MB in one multipart request; `prettyPrint=false` on every Drive call.
- **R5 and R9** do not show in this session (no pruning happens in it, and the manifest
  is small), but garbage collection after a prune no longer downloads every manifest,
  and manifests are written compact.

### Not measured by the harness

- The updater's check (Tauri's plugin, its own HTTP client): one small `latest.json`
  request a few seconds after start, unchanged by this batch.
- Achievement lists are fresh in the session, so the start makes no Steam request (R10
  would only matter for lists older than 7 days).
