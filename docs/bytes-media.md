# Bytes moved: images and state (Batch B)

Batch B's share of the v0.2 bytes goal (plan §1): R3 image protocol, R4 smaller artwork,
R8 state deltas, R10 achievement refresh. The combined result for the whole reference
session, all channels, is in `docs/bytes.md`; this file keeps Batch B's own measurement,
including the run on real Steam artwork.

Measured by `reference_session_media_and_state_bytes` in `src-tauri/src/media_bytes_tests.rs`:

```
cd src-tauri
cargo test -p fireplace media_bytes -- --nocapture
# with real Steam images (a folder of <app id>\library_600x900_2x.jpg, library_hero.jpg, logo.png):
FIREPLACE_MEDIA_SAMPLES=<folder> cargo test -p fireplace media_bytes -- --nocapture
```

## Session

The plan's reference session, limited to what crosses IPC and the disk reads behind it: 10
Steam-matched games (cover, hero, logo, icon), 40 achievements each. Start, view the grid
(10 covers + 10 icons), open 3 game pages (hero + logo), open one Achievements tab (40 icons),
change one 500 KB save, back up, restore the previous backup (local-folder destination; the
state traffic does not depend on where backups go).

- **Before** (v0.1): base64 data URLs as JSON strings from `get_art` / `get_cover` /
  `get_achievement_icon` (600x900 cover in the grid, PNG logo as v0.1 encoded it), and the
  whole `AppState` on every `state-changed`.
- **After**: binary bodies from the `fireplace-art` protocol, headers counted, and the
  `games-changed` / `status-changed` deltas. `get_state` at start is the same on both sides.
- The **reference display** is the default 1240 px window at 1x or 1.25x: the game page's
  banner is drawn under 1280 device px wide and grid covers under 400. Both copies come from
  `srcset` + `sizes="auto"`, so the web view picks by drawn size × devicePixelRatio. A
  **dense display** (1.5x and up, or a maximised window) gets the full-size banner and cover.
- Disk reads are the image bytes read to answer the requests.

## Results

Real Steam artwork (10 popular games' public library images, through the app's real
download pipeline):

| Channel | Before | After | Change |
|---|---:|---:|---:|
| IPC: grid (10 covers + 10 icons) | 1,410,556 | 572,126 | −59.4% |
| IPC: 3 game pages (hero + logo) | 1,171,355 | 585,765 | −50.0% |
| IPC: Achievements tab (40 icons) | 80,440 | 64,000 | −20.4% |
| IPC: state (start + 10 emits) | 89,974 | 16,285 | −81.9% |
| **IPC total** | **2,752,325** | **1,238,176** | **−55.0%** |
| Disk: image reads | 1,995,480 | 1,214,568 | −39.1% |
| IPC total, dense display | 2,752,325 | 1,765,532 | −35.9% |

Synthetic artwork (the default run, no network): IPC 946,269 → 356,468 (−62.3%), disk
640,937 → 332,860 (−48.1%), dense display IPC −39.9%.

One-time upgrade of v0.1 artwork, on the real set: reads 3.88 MB, writes 2.39 MB (logos
recompressed, 400x600 cover and 1280 px hero copies). Artwork on disk grows 3.89 → 5.04 MB
for the extra copies.

Where the savings come from:

- **Base64 is gone.** Every image was 4/3 its size, plus a JSON string, before it crossed
  IPC. The protocol sends the bytes as they are. This alone is about −25% on every image.
- **Smaller copies where images are drawn small.** The grid's 400x600 cover is about half
  the 600x900 one (−59% with base64 gone); the 1280 px hero about 45% of the 1920 px one.
- **Logos.** The image crate's lossless WebP encoder is simple and beat a well-compressed
  PNG on only 5 of the 10 real logos, so a logo is stored in whichever lossless form is
  smaller: WebP, or PNG at the strongest compression. Same pixels either way. On the real
  set that is −21% against v0.1's PNGs. The upgrade never replaces a logo with a larger file.
- **State deltas.** A backup + restore sent 10 whole `AppState`s (~9 KB each for 10 games).
  Now 12 small events: only the game that changed, and the status block when it changed.
- **Caching.** Versioned URLs are `immutable`. In the real app (WebView2), 16 of 21 images
  came from the web view's cache after a page reload, so revisits cost nothing. Not counted
  above: v0.1 also kept images in an in-page cache, so both sides count one load per image.

Not changed: achievement icons are already small 64x64 JPEGs, so they save only the base64
overhead (−20%). On a dense display the game page loads the full banner and cover, so its
images save only that overhead too. They never cost more than before.

## R10: achievement refresh at start

At start, only games played in the last 30 days have their achievement summary refreshed
(`ACHIEVEMENT_REFRESH_WINDOW` in `app_achievements.rs`). Their unlock files cannot have changed
otherwise. They are still refreshed when their page is opened or when they are played. Network
bytes depend on how many games were played lately. With the reference library played within
the month, nothing changes. In a large library mostly unplayed for a month, the start-up list
requests (one Steam call per game whose list is older than its freshness window) drop to the
recently played ones. Covered by
`summaries_are_refreshed_in_the_background_and_the_batch_stops_when_steam_is_away`.
