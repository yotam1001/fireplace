# Fireplace — the landing page

A static site: hand-written HTML, CSS and JavaScript. No build step, no framework, no
third-party requests (fonts and images are served from this folder), no cookies, no analytics.

## The idea

A pixel-art room at night: a knight, a wizard, a farmer, an astronaut and a little robot sitting
round the fire. Scroll, and the camera flies into the fireplace until the fire fills the window
("Step in."). Inside the fire is **a working demo of Fireplace** with real games: open one, press
Play (a live clock runs; Baldur's Gate 3 unlocks a real achievement while you play), quit it (its
saves are backed up and the session is added to its play history), break the save (the fire goes
out), restore a backup (the fire roars back). Then two more rooms of the house: the mantel full of
trophies (achievements, with Baldur's Gate 3's real list) and the bookcase (play history). Then
"Good to know", the camera pulls back out to the room for "Pull up a chair." and the download, and
as the footer comes up the fire burns down and goes out, and the camera pulls back through a window, out over a snowy village.

```
index.html          the page
css/site.css        all styles (palette and type match the app's src/styles.css)
js/scene.js         the fire: the room, the camera, the full-window flames, embers, the words cut out of
                    the dark ("Every save, kept."), the tour's transitions and the village at the end
js/demo.js          the demo (nothing is launched or uploaded)
js/sound.js         the fire's sound, made in the browser with Web Audio; off until the header button
fonts/              Fraunces and Hanken Grotesk, Latin, variable woff2 (SIL OFL)
img/room.png        the room with its guests, 480 x 268, drawn with the fire out (see Images)
img/scene-*.png     the trophy mantel and the bookcase (480 x 268), and the village (1376 x 768)
img/ach/            Baldur's Gate 3 achievement icons; js/achievements.js has their names and rarity
img/room-lit.png    one lit frame of it, for the still version
img/games/          cover, banner and logo for each demo game
img/og.jpg          the social preview; icon-* are the favicons
```

## Preview

Serve the folder over HTTP — the fire reads the room's pixels, which browsers forbid on a
`file://` page (it then shows the still room instead):

```powershell
npx serve site            # or: python -m http.server 8080 --directory site
```

## Deploy

Publish the contents of `site/` as they are. GitHub Pages: a workflow that uploads `site/` with
`actions/upload-pages-artifact` (`path: site`). Elsewhere: set the publish directory to `site`.
All paths are relative.

## Before it goes live

1. **Download link.** There is no public download yet. The download buttons point at `#download`.
   Search `index.html` for `DOWNLOAD LINK` and set the installer URL.
2. **Open Graph.** Add `og:url`, and make `og:image` an absolute URL.
3. **The game art.** `img/games/*` is real games' artwork (from Steam's library cache on the
   owner's PC), used at the owner's request. It belongs to the publishers; the page says so twice.
   Decide whether you have the right to show it on a public page. To change the games, edit the
   list at the top of `js/demo.js` and the play log in `index.html`, and add `<slug>-cover.webp`
   (320 x 480), `<slug>-hero.webp` and `<slug>-logo.webp`.

## How the fire works

- `room.png` is drawn with the fire out. `scene.js` finds the firebox by its pure-black
  (`#000000`) pixels and simulates a fire inside exactly that shape; every pixel of the room is
  relit from it, in dithered bands so it stays pixel art. The canvas carries `data-mantel="x0,x1,y"`
  and `data-floor="y"` (picture pixels). A different picture needs a pure-black firebox and new hints.
- It opens frosted: pixel frost on the window's edges melts as the fire catches (the headline
  catches the light at the same time). On desktop the mouse carries a small warm light in the room.
- The intro section (`[data-into]`, pinned) drives the fly-in: progress goes to `--z` for the CSS,
  and the camera zooms geometrically into the firebox (the room falls into shadow around it) until
  the fire fills the window, then hands over to a full-window fire made of the same flame colours.
- `[data-kept]` ("Every save, kept."): the window goes dark except inside the letters, where the fire
  shows through; then the camera flies into one stroke of a letter, back into the flames (`--kp`).
- `[data-tour]` (pinned, `--tp`): the flames burn away into the trophy mantel (the four achievements
  unlock one by one, with gold sparks from the mantel), a whip pan along the wall to the bookcase
  (the play log writes itself in), and the room glows back in from its fire.
- `[data-out]`: a pool of firelight on the rug marks a free seat; hovering a download button stokes
  the fire. `[data-goodnight]` (the footer): the fire burns down and goes out, the camera pulls back
  through a lit window of the village's centre house and out over the whole village in falling snow, and the name is written in the sky (`--night`, `--pull`).
- Each section's `data-heat` sets how high the full-window fire burns; it surges as a section arrives.
  The demo changes its section's `data-heat` and sends `fireplace:heat` as you play, and
  `fireplace:relight` (a wave of sparks) when a lost save is restored. Inside the fire the mouse leaves
  a trail of sparks. A fuse along the top of the window burns across as you read.
- Both fires step about 11 times a second (bottom-up, so a flame reaches its height in one step). It stops
  while the tab is hidden. Clicking anywhere that isn't text or a control stokes the fire.
- Sound (`js/sound.js`) is off until the header button or a one-time card turns it on: rumble, hiss
  and crackles made with Web Audio, following the fire's heat; a whoosh through the letters and a hiss
  as the fire goes out.
- Without JavaScript, with `prefers-reduced-motion`, or if the room cannot be read, the page shows
  `room-lit.png` as a still background and reads as an ordinary page.

## Images

- `room.png` and `scene-*.png`: generated with Gemini's image tool (Antigravity, `image-generator`)
  as pixel art in one style, then downscaled to a 480-wide pixel grid with a limited palette. The
  characters are original designs, not any game's characters. `room.png`'s firebox is made pure black.
- `img/games/` and `img/ach/`: real games' covers, banners, logos and achievement icons (see
  Before it goes live). Baldur's Gate 3's come from Fireplace's own data folder on the owner's PC,
  the others from Steam's local library cache.
- `room-lit.png` and `og.jpg` are captures of `scene.js` itself.
