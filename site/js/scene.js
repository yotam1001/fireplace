/* Fireplace — the fire.
   One canvas behind the page, two layers:
   - the room: a pixel-art picture (data-src, drawn with the fire out), relit every step by a live
     fire simulated inside its firebox, seen through a camera;
   - the flames: a fire that fills the whole window.
   Scrolling through the intro flies the camera into the firebox until the room's fire fills the
   window, and hands over to the flames, which then burn behind the features (each section's
   data-heat says how high; they surge as a section arrives). Scrolling through the outro flies
   back out to the room.

   The firebox is found by the picture's pure black (#000000) pixels; data-mantel="x0,x1,y" and
   data-floor="y" give the mantel top and the floor line, in picture pixels.
   Without JavaScript, with reduced motion, or if anything here fails, the still room shows. */
(function () {
  'use strict'

  var root = document.documentElement
  var canvas = document.getElementById('fire')
  var reduce = window.matchMedia('(prefers-reduced-motion: reduce)')
  if (!canvas || !canvas.getContext || reduce.matches) return
  var out = canvas.getContext('2d')
  var world = document.createElement('canvas')
  var wctx = world.getContext('2d')
  var flame = document.createElement('canvas')
  var fctx = flame.getContext('2d')
  if (!out || !wctx || !fctx) return

  var BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
  function clamp(v, a, b) { return v < a ? a : v > b ? b : v }
  function ramp(p, a, b) { return clamp((p - a) / (b - a), 0, 1) }
  function smooth(t) { return t * t * (3 - 2 * t) }
  function lerp(a, b, t) { return a + (b - a) * t }

  var intro = document.querySelector('[data-into]')
  var outro = document.querySelector('[data-out]')
  var zones = [].slice.call(document.querySelectorAll('[data-heat]'))
  var night = document.querySelector('[data-goodnight]')
  var tour = document.querySelector('[data-tour]')
  var keptEl = document.querySelector('[data-kept]')
  var fuse = document.querySelector('.fuse i')
  var demoEl = document.querySelector('.demo'), demoNear = false
  var risers = [].slice.call(document.querySelectorAll('[data-rise]'))

  // the other rooms of the house, drawn in this same canvas so that every move between them is a
  // transition, not a cut (pixel art, 480 x 268, from Gemini's image tool)
  function art(src) { var im = new Image(); im.onload = function () { dirty = true }; im.src = src; return im }
  var artTrophies = art('img/scene-trophies.png')
  var artShelf = art('img/scene-bookcase.png')
  var artVillage = art('img/scene-village.png')
  var PW = 1376, PH = 768
  var WIN = { x: 734, y: 449, w: 15, h: 25 } // the cabin's front window, in its picture's pixels
  var cabinCut = null // the cabin with that window's glass cut out, so the room shows through it

  /* ---- the fire ------------------------------------------------------------------------------------
     Both fires (the small one in the room's firebox and the one that fills the window) are the same
     fire: a heat field made from smooth noise that scrolls upward, as in shader flames, rather than a
     cell-by-cell simulation. Heat falls off with height; the noise adds to it or eats into it, so
     tongues lick up, lean, and break off into rising wisps. The field depends only on time, so it moves
     in steady sub-pixel steps however often it is drawn, without the frame-to-frame jitter of a random
     cellular fire. It is drawn in a few flat bands of colour, as a pixel artist would, with a short
     ordered dither only where one band meets the next. */
  var PAL = [null, [92, 18, 6], [156, 38, 10], [212, 70, 22], [240, 108, 42], [246, 156, 70], [252, 208, 142], [255, 243, 218]]
  var TH = [0.1, 0.16, 0.26, 0.4, 0.58, 0.84, 0.97] // the heat where each band starts (bands 1..7)
  var LE = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1
  function pack(r, g, b) { return LE ? ((255 << 24) | (b << 16) | (g << 8) | r) >>> 0 : ((r << 24) | (g << 16) | (b << 8) | 255) >>> 0 }
  var PAL32 = PAL.map(function (c) { return c ? pack(c[0], c[1], c[2]) : 0 })
  // heat (0..1, in 256 steps) to a band, and how far into the dithered seam with the next band it is
  var LUTB = new Uint8Array(257), LUTS = new Float32Array(257)
  for (var li = 0; li <= 256; li++) {
    var lh = li / 256, b0 = 0
    while (b0 < 7 && lh >= TH[b0]) b0++
    var lo = b0 ? TH[b0 - 1] : 0, hi = b0 < 7 ? TH[b0] : 2
    var seam = b0 === 0 ? 0.3 : 0.38
    LUTB[li] = b0
    LUTS[li] = b0 < 7 ? clamp(((lh - lo) / (hi - lo) - (1 - seam)) / seam, 0, 1) : 0
  }
  var DITH = new Float32Array(16)
  for (var di = 0; di < 16; di++) DITH[di] = (BAYER[di] + 0.5) / 16
  function band(h, x, y) {
    var i = h <= 0 ? 0 : h >= 1 ? 256 : (h * 256) | 0
    return LUTB[i] + (LUTS[i] > DITH[(y & 3) * 4 + (x & 3)] ? 1 : 0)
  }

  // smooth, tileable value noise (128 x 128 texels, three octaves), baked once
  var NT = 128, NOISE = new Float32Array(NT * NT)
  ;(function () {
    var seed = 20231, rnd = function () { seed = (seed * 16807) % 2147483647; return seed / 2147483647 }
    ;[[8, 0.56], [16, 0.29], [32, 0.15]].forEach(function (o) {
      var n = o[0], L = new Float32Array(n * n)
      for (var i = 0; i < n * n; i++) L[i] = rnd()
      for (var y = 0; y < NT; y++) {
        var fy = y * n / NT, iy = fy | 0, ty = smooth(fy - iy), y1 = ((iy + 1) % n) * n
        iy *= n
        for (var x = 0; x < NT; x++) {
          var fx = x * n / NT, ix = fx | 0, tx = smooth(fx - ix), x1 = (ix + 1) % n
          var a = L[iy + ix], b = L[iy + x1], c = L[y1 + ix], d = L[y1 + x1]
          NOISE[y * NT + x] += o[1] * (a + (b - a) * tx + (c - a + (d - c - b + a) * tx) * ty)
        }
      }
    })
    var mn = 1, mx = 0
    for (var j = 0; j < NOISE.length; j++) { if (NOISE[j] < mn) mn = NOISE[j]; if (NOISE[j] > mx) mx = NOISE[j] }
    for (var k = 0; k < NOISE.length; k++) NOISE[k] = (NOISE[k] - mn) / (mx - mn)
  })()
  function nz(x, y) {
    var xi = Math.floor(x), yi = Math.floor(y), tx = x - xi, ty = y - yi
    var x0 = xi & 127, x1 = (xi + 1) & 127, y0 = (yi & 127) * NT, y1 = ((yi + 1) & 127) * NT
    var a = NOISE[y0 + x0], b = NOISE[y0 + x1], c = NOISE[y1 + x0], d = NOISE[y1 + x1]
    return a + (b - a) * tx + (c - a + (d - c - b + a) * tx) * ty
  }

  /* The heat of the fire at every cell of a W x H grid (0..1), into f. `bed` is the row the fire
     burns from (one number, or one per column, -1 for none; cells below it burn as hot as the bed);
     `shape` (optional, per column) how strong the fire is there; `reach` how many rows a full flame
     climbs; `fh` how tall one tongue of the pattern is, in rows (fixed for a fire, so that it climbs
     at a steady speed while its heat rises and falls); `t` the fire's clock in seconds;
     `lean` how far the draught pushes the flames sideways per row; `hot` how bright it burns;
     `coals` a glow left in the bed as it dies. */
  var env = new Float32Array(0), hotX = env
  function blaze(f, W, H, bed, shape, reach, fh, t, lean, hot, coals) {
    if (env.length < W) { env = new Float32Array(W); hotX = new Float32Array(W) }
    var R = Math.max(1, reach)
    var sX = 16 / 15 // texels per cell across: a big tongue is about 15 cells wide...
    var sY = 16 / fh // ...and `fh` rows tall
    var climb = t * 9 // texels the pattern has climbed: about half a tongue-height a second, a calm burn
    var A = Math.min(1, reach / 6) // how much the noise shapes the fire
    for (var x = 0; x < W; x++) {
      var sh = shape ? shape[x] : 1
      env[x] = R * (0.62 + 0.76 * nz(x * sX * 0.28 + 900, t * 2)) * sh
      hotX[x] = hot * (0.6 + 0.4 * sh) // a weaker part of the fire also burns less white
    }
    var lit = reach > 0.5 && hot > 0.01
    for (var y = 0; y < H; y++) {
      var row = y * W
      for (var x2 = 0; x2 < W; x2++) {
        var bd = typeof bed === 'number' ? bed : bed[x2]
        var hb = bd - y, ya = H - y // the pattern is laid on the window, the falloff on the bed
        var h = 0
        if (bd >= 0) {
          if (hb < 0) hb = 0
          var p = hb / Math.max(0.5, env[x2])
          if (lit && p < 1.7) {
            // the draught: a slow curl that grows with height, plus the reader's wind
            var sway = (nz(x2 * sX * 0.4 + 300, ya * sY * 0.6 - climb * 0.5) - 0.5) * R * 0.5 * p + lean * hb
            var xx = (x2 + sway) * sX, yy = ya * sY - climb
            var n = nz(xx, yy) * 0.62 + nz(xx * 2.1 + 61, yy * 2.6 - climb * 1.2 + 37) * 0.38
            // a steady body low down, breaking into tongues and loose wisps higher up
            h = ((1 - p) + (n - 0.5) * A * (0.55 + 1.1 * p)) * hotX[x2]
          }
          if (coals > 0 && hb < 2) {
            var c = coals * (0.2 + 0.32 * nz(x2 * 1.7 + 40, t * 4 + hb * 9))
            if (c > h) h = c
          }
        }
        f[row + x2] = h
      }
    }
  }

  /* ---- the room ------------------------------------------------------------------------------------ */
  var pic = new Image()
  pic.onload = function () {
    try { init() } catch (e) { root.classList.remove('motion') /* the still room and the plain layout stay */ }
  }
  pic.onerror = function () { root.classList.remove('motion') }
  pic.src = canvas.getAttribute('data-src')

  var IW, IH, base, mask, fb, colBottom, mantel, floorY, roomFire, roomShape, roomBed
  function readPicture() {
    IW = pic.naturalWidth
    IH = pic.naturalHeight
    var c = document.createElement('canvas')
    c.width = IW
    c.height = IH
    var cx = c.getContext('2d')
    cx.drawImage(pic, 0, 0)
    base = cx.getImageData(0, 0, IW, IH).data // throws on a file:// page: the still stays
    mask = new Uint8Array(IW * IH)
    var x0 = IW, y0 = IH, x1 = -1, y1 = -1
    for (var y = 0; y < IH; y++) {
      for (var x = 0; x < IW; x++) {
        var o = (y * IW + x) * 4
        if (base[o] === 0 && base[o + 1] === 0 && base[o + 2] === 0) {
          mask[y * IW + x] = 1
          if (x < x0) x0 = x
          if (x > x1) x1 = x
          if (y < y0) y0 = y
          if (y > y1) y1 = y
        }
      }
    }
    if (x1 < 0) throw new Error('no firebox')
    fb = { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 }
    colBottom = new Int16Array(fb.w)
    for (var cxx = 0; cxx < fb.w; cxx++) {
      colBottom[cxx] = -1
      for (var cy = fb.h - 1; cy >= 0; cy--) if (mask[(fb.y + cy) * IW + fb.x + cxx]) { colBottom[cxx] = cy; break }
    }
    var m = (canvas.getAttribute('data-mantel') || '').split(',').map(Number)
    mantel = m.length === 3 && m[1] > m[0] ? { x0: m[0], x1: m[1], y: m[2] } : { x0: fb.x - fb.w * 0.5, x1: fb.x + fb.w * 1.5, y: fb.y - fb.h * 0.3 }
    floorY = Number(canvas.getAttribute('data-floor')) || fb.y + fb.h + 6
    roomFire = new Float32Array(fb.w * fb.h)
    // the logs burn hottest in the middle of the hearth
    // the bed the fire burns from: the firebox floor, evened out so the fire has no steps in it
    roomBed = new Float32Array(fb.w)
    for (var bx = 0; bx < fb.w; bx++) {
      var sum = 0, n = 0
      for (var bk = -4; bk <= 4; bk++) { var cb = colBottom[clamp(bx + bk, 0, fb.w - 1)]; if (cb >= 0) { sum += cb; n++ } }
      roomBed[bx] = colBottom[bx] < 0 ? -1 : sum / n
    }
    roomShape = new Float32Array(fb.w)
    for (var sx = 0; sx < fb.w; sx++) { var u = Math.abs(sx + 0.5 - fb.w / 2) / (fb.w / 2); roomShape[sx] = 0.2 + 0.8 * Math.max(0, 1 - u * u * 1.3) }
  }

  // the fire in the firebox: the same fire, a size to fit the hearth
  function stepRoomFire(heat, coals, t) {
    var low = 1 - Math.min(1, heat / 0.35) // embers glow in the bed as the fire dies
    blaze(roomFire, fb.w, fb.h, roomBed, roomShape, fb.h * 0.56 * Math.min(1.25, heat), fb.h * 0.6, t, wind * 0.6, Math.min(1, heat * 1.4), coals * Math.min(1, low * 2))
  }

  /* ---- sizes --------------------------------------------------------------------------------------- */
  var vw, vh, dpr, S, W, H, ox, oy, img, buf, Zmax
  var C, gw, gh, gf, gimg, gbuf
  function layout() {
    vw = window.innerWidth
    vh = window.innerHeight
    dpr = Math.min(2, window.devicePixelRatio || 1)
    canvas.width = Math.round(vw * dpr)
    canvas.height = Math.round(vh * dpr)
    canvas.style.width = vw + 'px'
    canvas.style.height = vh + 'px'
    out.imageSmoothingEnabled = false
    // the room: the mantel stays below the top part of the window, where the words are
    var sky = vw < 700 ? 0.5 : 0.44
    S = Math.max(1, Math.min(((1 - sky) * vh) / (IH - mantel.y + 4), vw / ((mantel.x1 - mantel.x0) * 1.35)))
    W = Math.ceil(vw / S)
    H = Math.ceil(vh / S)
    world.width = W
    world.height = H
    img = wctx.createImageData(W, H)
    fall = null
    buf = img.data
    ox = Math.round(W / 2 - (fb.x + fb.w / 2))
    oy = H - IH
    // how far the camera flies in: until the firebox more than fills the window
    Zmax = Math.max((1.2 * W) / fb.w, (1.2 * H) / fb.h)
    // the flames: big square pixels across the whole window
    C = Math.max(5, Math.round(vw / 210))
    gw = Math.ceil(vw / C)
    gh = Math.ceil(vh / C)
    flame.width = gw
    flame.height = gh
    gf = new Float32Array(gw * gh)
    flamesWarm = false
    gimg = fctx.createImageData(gw, gh)
    gbuf = gimg.data
    if (typeof layoutMasks === 'function' && tmp) layoutMasks()
    words = null
  }

  /* ---- the flames ---------------------------------------------------------------------------------- */
  var tick = 0, ftick = 0
  // the window's fire: the same fire as the hearth's, burning up from the bottom edge of the window
  var fReach = 0
  function stepFlames(heat, t) {
    fReach = gh * 0.42 * heat
    blaze(gf, gw, gh, gh - 1, null, fReach, clamp(gh * 0.5, 30, 60), t, wind * 0.6, Math.min(1, 0.55 + heat * 0.5), 0)
  }

  /* Sparks: each moves by its velocity times k (k = 1 is one step of about 90 ms), so they glide at
     the same speed however often they are moved. */
  var embers = []
  function stepEmbers(heat, burstX, k) {
    k = k || 1
    if (burstX != null) {
      for (var b = 0; b < 40; b++) embers.push({ x: burstX + (Math.random() - 0.5) * 10, y: gh - 4 - Math.random() * 8, vx: (Math.random() - 0.5) * 1.6, vy: -(1 + Math.random() * 2.4), life: 40 + Math.random() * 90, ph: Math.random() * 6 })
    }
    // they leave from the tips of the flames
    if (heat > 0.15 && Math.random() < heat * 0.9 * k) {
      embers.push({ x: Math.random() * gw, y: gh - 1 - fReach * (0.35 + Math.random() * 0.6), vx: (Math.random() - 0.5) * 0.4, vy: -(0.45 + Math.random() * 0.9), life: 60 + Math.random() * 140, ph: Math.random() * 6 })
    }
    for (var i = embers.length - 1; i >= 0; i--) {
      var e = embers[i]
      e.ph += 0.35 * k
      e.x += (e.vx + Math.sin(e.ph) * 0.3 + wind * 2) * k
      e.y += e.vy * k
      e.vx *= Math.pow(0.97, k)
      if ((e.life -= k) <= 0 || e.y < -2) embers.splice(i, 1)
    }
    if (embers.length > 220) embers.splice(0, embers.length - 220)
  }

  var GLOW = new Uint32Array(4)
  var SPARK = [pack(255, 236, 196), pack(252, 208, 142), pack(240, 108, 42), pack(156, 38, 10)]
  function drawFlames(heat) {
    var f = gf, d = new Uint32Array(gbuf.buffer)
    var reachGlow = gh * (0.25 + heat * 0.35)
    for (var y = 0; y < gh; y++) {
      // the glow on the dark above the fire, in four dithered steps
      var glow = heat * Math.exp(-(gh - 1 - y) / reachGlow)
      for (var gx = 0; gx < 4; gx++) {
        var q2 = Math.floor(glow * 4 + DITH[(y & 3) * 4 + gx]) / 4
        GLOW[gx] = pack((14 + q2 * 44) | 0, (13 + q2 * 9) | 0, (13 + q2 * 2) | 0)
      }
      var row = y * gw
      for (var x = 0; x < gw; x++) {
        var bnd = band(f[row + x], x, y)
        d[row + x] = bnd ? PAL32[bnd] : GLOW[x & 3]
      }
    }
    for (var k = 0; k < embers.length; k++) {
      var e = embers[k]
      var ex = Math.round(e.x), ey = Math.round(e.y)
      if (ex < 0 || ey < 0 || ex >= gw || ey >= gh) continue
      d[ey * gw + ex] = SPARK[e.life > 90 ? 0 : e.life > 50 ? 1 : e.life > 22 ? 2 : 3]
    }
    fctx.putImageData(gimg, 0, 0)
  }

  /* ---- drawing the room ---------------------------------------------------------------------------- */
  var roomSparks = []
  // how the fire's light falls off across the room, worked out once per window size
  var fall = null
  function makeFall() {
    var R = IH * 0.4
    var R2 = 2 * R * R
    var lx = ox + fb.x + fb.w / 2, ly = oy + fb.y + fb.h * 0.72
    fall = new Float32Array(W * H)
    for (var y = 0; y < H; y++) {
      var dy = y - ly
      for (var x = 0; x < W; x++) { var dx = x - lx; fall[y * W + x] = Math.exp(-(dx * dx + dy * dy * 1.25) / R2) }
    }
  }
  function drawRoom(I, amb) {
    if (!fall || fall.length !== W * H) makeFall()
    for (var y = 0; y < H; y++) {
      var iy = y - oy
      for (var x = 0; x < W; x++) {
        var ix = x - ox
        var o = (y * W + x) * 4
        var th = DITH[(y & 3) * 4 + (x & 3)]
        var L = I * fall[y * W + x]
        var qL = Math.floor(L * 5 + th) / 5
        var r, g, b
        if (ix < 0 || iy < 0 || ix >= IW || iy >= IH) {
          r = 14 + qL * 16; g = 13 + qL * 6; b = 13
        } else {
          var pi = iy * IW + ix
          if (mask[pi]) continue // the firebox: paintFirebox() draws it
          else {
            var po = pi * 4
            r = base[po] * (amb + qL * 2.3)
            g = base[po + 1] * (amb + qL * 1.55)
            b = base[po + 2] * (amb * 1.04 + qL * 0.9)
            var e = Math.min(ix, IW - 1 - ix, iy)
            if (e < 30) { var k = (e / 30) * (e / 30); r = 14 + (r - 14) * k; g = 13 + (g - 13) * k; b = 13 + (b - 13) * k }
          }
        }
        buf[o] = r; buf[o + 1] = g; buf[o + 2] = b; buf[o + 3] = 255
      }
    }
    paintFirebox(I, false)
    wctx.putImageData(img, 0, 0)
    drawRoomSparks()
  }

  /* The firebox alone, so its fire can move more often than the whole room is relit. `I` is the
     fire's light; `put` sends just the firebox to the picture. */
  var roomI = 1
  var EMBER32 = [pack(10, 6, 5), pack(40, 12, 6), pack(74, 23, 8)]
  function paintFirebox(I, put) {
    roomI = I
    var d = new Uint32Array(buf.buffer)
    for (var y = 0; y < fb.h; y++) {
      var wy = oy + fb.y + y
      if (wy < 0 || wy >= H) continue
      for (var x = 0; x < fb.w; x++) {
        var wx = ox + fb.x + x
        if (wx < 0 || wx >= W || !mask[(fb.y + y) * IW + fb.x + x]) continue
        var bnd = band(roomFire[y * fb.w + x], x, y)
        if (bnd) d[wy * W + wx] = PAL32[bnd]
        else {
          // the back of the firebox, lit by the fire
          var th = DITH[(y & 3) * 4 + (x & 3)]
          var reach = I * (1 - (y / fb.h) * 0.6) * (1 - Math.abs(x / fb.w - 0.5))
          d[wy * W + wx] = EMBER32[reach > th * 0.8 + 0.2 ? 2 : reach > th * 0.5 ? 1 : 0]
        }
      }
    }
    if (put) {
      wctx.putImageData(img, 0, 0, ox + fb.x, oy + fb.y, fb.w, fb.h)
      drawRoomSparks()
    }
  }

  function drawRoomSparks() {
    for (var s2 = 0; s2 < roomSparks.length; s2++) {
      var sp = roomSparks[s2]
      var sx = Math.round(ox + sp.x), sy = Math.round(oy + sp.y)
      if (sx < 0 || sy < 0 || sx >= W || sy >= H) continue
      wctx.fillStyle = sp.life > 60 ? '#ffd9a3' : sp.life > 25 ? '#f5a64a' : '#b0300c'
      wctx.fillRect(sx, sy, 1, 1)
    }
  }

  function stepRoomSparks(heat, burst) {
    var n = burst || (heat > 0.2 && Math.random() < heat * 0.75 ? 1 : 0)
    for (var i = 0; i < n; i++) {
      roomSparks.push({ x: fb.x + fb.w / 2 + (Math.random() - 0.5) * fb.w * 0.55, y: fb.y + fb.h * (0.35 + Math.random() * 0.3), vx: (Math.random() - 0.5) * (burst ? 1.6 : 0.5), vy: -(0.9 + Math.random() * (burst ? 2.4 : 1.3)), life: 40 + Math.random() * 120 })
    }
    for (var j = roomSparks.length - 1; j >= 0; j--) {
      var sp = roomSparks[j]
      sp.x += sp.vx + (Math.random() - 0.5) * 0.7
      sp.y += sp.vy
      sp.vx *= 0.97
      if (--sp.life <= 0) roomSparks.splice(j, 1)
    }
    if (roomSparks.length > 160) roomSparks.splice(0, roomSparks.length - 160)
  }

  /* ---- where we are --------------------------------------------------------------------------------- */
  var Z = 0, Zs = 0 // 0 = the room, 1 = inside the fire (Zs eases towards Z)
  var zoneHeat = 0.6, surge = 0, lastZone = null
  var dark = 0, darkS = 0, lastNight = -1, lastPull = -1
  var tp = 0, tpS = 0, tourPast = false
  var kp = 0, kpS = 0, keptOn = false
  var seat = 0, seatS = 0
  var started = 0, igniting = true
  var stoke = 0, wind = 0, windWant = 0
  var dirty = true
  var lastTrail = 0, ptrX = -1, ptrY = -1, ptrA = 0

  function read() {
    var h = window.innerHeight
    var zin = 0, zout = 0
    if (intro) {
      var r = intro.getBoundingClientRect()
      zin = clamp(-r.top / Math.max(1, r.height - h), 0, 1)
      intro.style.setProperty('--z', zin.toFixed(4))
    }
    if (keptEl) {
      var kr = keptEl.getBoundingClientRect()
      kp = clamp(-kr.top / Math.max(1, kr.height - h), 0, 1)
      keptOn = kr.top < h && kr.bottom > 0
      keptEl.style.setProperty('--kp', kp.toFixed(4))
    }
    if (demoEl) {
      var dr = demoEl.getBoundingClientRect()
      demoNear = dr.top < h && dr.bottom > 0
    }
    if (tour) {
      var tr = tour.getBoundingClientRect()
      tp = clamp(-tr.top / Math.max(1, tr.height - h), 0, 1)
      tourPast = tr.bottom <= h + 1
      tour.style.setProperty('--tp', tp.toFixed(4))
    }
    // inside the fire from the end of the intro until the tour dissolves back into the room
    Z = tourPast || tp > 0.8 ? 0 : zin
    var line = h * 0.55
    for (var i = 0; i < zones.length; i++) {
      var zr = zones[i].getBoundingClientRect()
      if (zr.top <= line && zr.bottom > line) {
        zoneHeat = parseFloat(zones[i].getAttribute('data-heat'))
        if (lastZone !== zones[i]) { lastZone = zones[i]; surge = 1 }
        break
      }
    }
    // the outro: a seat by the fire is lit for the reader
    if (outro) {
      var orr = outro.getBoundingClientRect()
      seat = orr.bottom > 0 ? clamp((h * 0.85 - orr.top) / (h * 0.6), 0, 1) : 0
    }
    // the end: as the footer comes up, the fire burns down and goes out
    if (night) {
      var nr = night.getBoundingClientRect()
      dark = clamp((h * 0.8 - nr.top) / (h * 1.15), 0, 1)
    }
    // things that rise out of the fire as they come into view (--rise: 0 below the window, 1 settled)
    for (var ri = 0; ri < risers.length; ri++) {
      var rr = risers[ri].getBoundingClientRect()
      risers[ri].style.setProperty('--rise', smooth(clamp((h - rr.top) / (h * 0.75), 0, 1)).toFixed(3))
    }
    // the fuse along the top: how far through the evening the reader is
    if (fuse) {
      var max = document.documentElement.scrollHeight - h
      fuse.style.transform = 'scaleX(' + (max > 0 ? clamp(window.scrollY / max, 0, 1) : 0).toFixed(4) + ')'
    }
    if (window.scrollY > 40) igniting = false
    dirty = true
  }

  /* ---- the camera: fly in on the firebox at a steady rate (zoom grows geometrically) ------------------ */
  var cam = { cx: 0, cy: 0, sw: 1, sh: 1 }
  function camera() {
    var zc = smooth(ramp(Zs, 0, 0.95))
    var zoom = Math.pow(Zmax, zc)
    var fxRoom = ox + fb.x + fb.w / 2
    var fyRoom = lerp(oy + (mantel.y + floorY) / 2, oy + fb.y + fb.h * 0.6, smooth(ramp(Zs, 0, 0.4)))
    cam.sw = W / zoom
    cam.sh = H / zoom
    cam.cx = clamp(fxRoom - cam.sw / 2, 0, W - cam.sw)
    cam.cy = clamp(fyRoom - cam.sh / 2, 0, H - cam.sh)
  }
  // a picture point to window pixels, through the camera
  function toScreenX(x) { return (ox + x - cam.cx) * (vw / cam.sw) }
  function toScreenY(y) { return (oy + y - cam.cy) * (vh / cam.sh) }

  /* ---- composing the window: the room, the flames, the other rooms, the cabin ------------------------ */
  var tmp = document.createElement('canvas'), tctx = tmp.getContext('2d')
  var mk = document.createElement('canvas'), mctx = mk.getContext('2d')
  var edge = document.createElement('canvas'), ectx = edge.getContext('2d')
  var CELL = 8, mw = 0, mh = 0, mImg = null, eImg = null, noise = null

  function layoutMasks() {
    tmp.width = canvas.width
    tmp.height = canvas.height
    CELL = Math.max(9, Math.round(vw / 140))
    mw = Math.ceil(vw / CELL)
    mh = Math.ceil(vh / CELL)
    mk.width = edge.width = mw
    mk.height = edge.height = mh
    mImg = mctx.createImageData(mw, mh)
    eImg = ectx.createImageData(mw, mh)
    noise = new Float32Array(mw * mh)
    for (var i = 0; i < noise.length; i++) { var v = Math.sin(i * 12.9898 + 78.233) * 43758.5453; noise[i] = v - Math.floor(v) }
  }

  /* A pixel dissolve: which cells of the window show the incoming layer at progress t (0..1).
     'burn' reveals from the bottom up with a ragged ember edge, as if the fire burned the picture
     away; 'glow' spreads out from the fireplace (at cell gx, gy) in a ring, as if its light filled the room. */
  function makeMask(t, mode, gx, gy) {
    var m = mImg.data, e = eImg.data
    var far = 1
    if (mode === 'glow') far = Math.max(Math.hypot(gx, gy), Math.hypot(mw - gx, gy), Math.hypot(gx, mh - gy), Math.hypot(mw - gx, mh - gy))
    for (var y = 0; y < mh; y++) {
      for (var x = 0; x < mw; x++) {
        var i = y * mw + x
        var b = (BAYER[(y & 3) * 4 + (x & 3)] + 0.5) / 16
        var v = mode === 'burn' ? 0.66 * (1 - y / Math.max(1, mh - 1)) + 0.2 * b + 0.14 * noise[i]
          : 0.9 * Math.hypot(x - gx, (y - gy) * 1.15) / far + 0.06 * b + 0.04 * noise[i]
        var o = i * 4
        var on = v < t * 1.02
        m[o] = m[o + 1] = m[o + 2] = 255
        m[o + 3] = on ? 255 : 0
        var band = mode === 'glow' ? 0.04 : 0.07
        var ed = !on && v < t * 1.02 + band && t > 0 && t < 1
        if (ed) {
          var hot = 1 - (v - t * 1.02) / band
          e[o] = 255; e[o + 1] = hot > 0.6 ? 217 : hot > 0.3 ? 166 : 106; e[o + 2] = hot > 0.6 ? 163 : hot > 0.3 ? 74 : 46
          e[o + 3] = 255
        } else e[o + 3] = 0
      }
    }
    mctx.putImageData(mImg, 0, 0)
    ectx.putImageData(eImg, 0, 0)
  }

  // draw a layer through the current mask, onto the window
  function throughMask(draw, withEdge) {
    tctx.setTransform(1, 0, 0, 1, 0, 0)
    tctx.globalCompositeOperation = 'source-over'
    tctx.clearRect(0, 0, tmp.width, tmp.height)
    draw(tctx)
    tctx.globalCompositeOperation = 'destination-in'
    tctx.imageSmoothingEnabled = false
    tctx.drawImage(mk, 0, 0, mw, mh, 0, 0, mw * CELL * dpr, mh * CELL * dpr)
    tctx.globalCompositeOperation = 'source-over'
    out.drawImage(tmp, 0, 0)
    if (withEdge) {
      out.imageSmoothingEnabled = false
      out.drawImage(edge, 0, 0, mw, mh, 0, 0, mw * CELL * dpr, mh * CELL * dpr)
    }
  }

  function drawRoomTo(ctx) { ctx.imageSmoothingEnabled = false; ctx.drawImage(world, cam.cx, cam.cy, cam.sw, cam.sh, 0, 0, canvas.width, canvas.height) }
  function drawFlamesTo(ctx, a) { ctx.imageSmoothingEnabled = false; ctx.globalAlpha = a; ctx.drawImage(flame, 0, 0, gw, gh, 0, 0, gw * C * dpr, gh * C * dpr); ctx.globalAlpha = 1 }

  // the mantel and the bookcase stand side by side along one wall; `pan` slides from one to the other
  function drawWallTo(ctx, pan, blur) {
    var cw = canvas.width, ch = canvas.height
    var s = Math.max(cw / 480, ch / 268)
    var dw = 480 * s, dh = 268 * s, dx = (cw - dw) / 2, dy = (ch - dh) / 2
    ctx.imageSmoothingEnabled = false
    ctx.fillStyle = '#0e0d0d'
    ctx.fillRect(0, 0, cw, ch)
    // a whip pan: at speed the wall smears sideways (a few faint copies trailing the move)
    var taps = blur > 0.02 ? 6 : 1
    for (var k = 0; k < taps; k++) {
      var off = taps > 1 ? (k / (taps - 1) - 0.5) * blur * cw * 0.16 : 0
      ctx.globalAlpha = taps > 1 ? (k === 0 ? 1 : 1 / (k + 1)) : 1
      if (artTrophies.complete && pan < 1) ctx.drawImage(artTrophies, dx - pan * cw + off, dy, dw, dh)
      if (artShelf.complete && pan > 0) ctx.drawImage(artShelf, dx + (1 - pan) * cw + off, dy, dw, dh)
    }
    ctx.globalAlpha = 1
    // where the two pictures meet, a soft shadow (a corner of the wall), so the pan reads as one wall
    if (pan > 0 && pan < 1) {
      var seam = (1 - pan) * cw, band = cw * 0.09
      var g = ctx.createLinearGradient(seam - band, 0, seam + band, 0)
      g.addColorStop(0, 'rgba(14,13,13,0)')
      g.addColorStop(0.5, 'rgba(10,9,9,0.85)')
      g.addColorStop(1, 'rgba(14,13,13,0)')
      ctx.fillStyle = g
      ctx.fillRect(seam - band, 0, band * 2, ch)
    }
  }

  var cabinSky = '#0a0c12', cabinSnow = '#0a0c12'

  function makeCabinCut() {
    if (cabinCut || !artVillage.complete || !artVillage.naturalWidth) return
    cabinCut = document.createElement('canvas')
    cabinCut.width = PW
    cabinCut.height = PH
    var c = cabinCut.getContext('2d')
    c.drawImage(artVillage, 0, 0, PW, PH)
    // the Christmas bulbs painted along the roofs, found by colour, so they can twinkle
    var all = c.getImageData(0, 0, PW, PH).data
    bulbs = []
    for (var by = 0; by < PH * 0.8; by++) {
      for (var bx = 0; bx < PW; bx++) {
        var o = (by * PW + bx) * 4, r = all[o], g = all[o + 1], b = all[o + 2]
        var red = r > 170 && g < 90 && b < 90, grn = g > 150 && r < 120 && b < 130 && g > b + 30
        var blu = b > 180 && r < 120 && g < 170 && b > g + 30
        if (red || grn || blu) bulbs.push(bx, by, r, g, b, ((bx >> 2) * 7 + (by >> 2) * 13) % 17)
      }
    }
    c.clearRect(WIN.x, WIN.y, WIN.w, WIN.h)
    // the colours at the picture's top and bottom edges, to carry the sky and the snow past them
    var avg = function (y) {
      var d = c.getImageData(0, y, PW, 1).data, r = 0, g = 0, b = 0
      for (var i = 0; i < d.length; i += 4) { r += d[i]; g += d[i + 1]; b += d[i + 2] }
      return 'rgb(' + Math.round(r / PW) + ',' + Math.round(g / PW) + ',' + Math.round(b / PW) + ')'
    }
    cabinSky = avg(0)
    cabinSnow = avg(PH - 1)
  }

  /* The end: the camera pulls back out of the room, through the cabin's window, into the snow.
     At k = 0 the window exactly fills the window's width and the room inside it looks as it did;
     at k = 1 the whole cabin is in view and the room is a small lit window. */
  /* Snow over the cabin at the end: square flakes in picture pixels, falling and drifting with the
     reader's mouse (the same wind that bends the fire). */
  var snow = [], snowDt = 0, snowAcc = 0
  function drawSnow(a, s) {
    if (a <= 0.01) return
    var cw = canvas.width, ch = canvas.height
    var want = Math.round((cw * ch) / (dpr * dpr * 7000))
    while (snow.length < want) snow.push({ x: Math.random(), y: Math.random(), v: 0.04 + Math.random() * 0.07, z: Math.random(), p: Math.random() * 6.28 })
    var px = Math.max(2, Math.round(s * 0.9))
    out.fillStyle = '#e8eef7'
    for (var i = 0; i < snow.length; i++) {
      var f = snow[i]
      f.y += f.v * (0.5 + f.z) * snowDt
      f.p += snowDt * (0.8 + f.z)
      f.x += (Math.sin(f.p) * 0.004 + wind * 0.05 * (0.5 + f.z)) * snowDt * 6
      if (f.y > 1.02) { f.y = -0.02; f.x = Math.random() }
      if (f.x < -0.02) f.x += 1.04
      if (f.x > 1.02) f.x -= 1.04
      var size = f.z > 0.8 ? Math.round(px * 1.5) : px
      out.globalAlpha = a * (0.35 + f.z * 0.6)
      out.fillRect(Math.round(f.x * cw / px) * px, Math.round(f.y * ch / px) * px, size, size)
    }
    out.globalAlpha = 1
  }

  /* The village's Christmas lights twinkle: each painted bulb (found by colour in makeCabinCut)
     brightens and dims on its own beat once the village is in view. */
  var bulbs = null
  function drawLights(on, x0, y0, s) {
    if (on <= 0.01 || !bulbs || !bulbs.length) return
    var t = performance.now() / 1000, cw = canvas.width, ch = canvas.height, px = Math.max(1, Math.ceil(s))
    out.globalCompositeOperation = 'lighter'
    for (var i = 0; i < bulbs.length; i += 6) {
      var x = x0 + bulbs[i] * s, y = y0 + bulbs[i + 1] * s
      if (x < -px || y < -px || x > cw || y > ch) continue
      var tw = Math.sin(t * 2.2 + bulbs[i + 5] * 0.9)
      if (tw < 0.2) continue
      out.globalAlpha = on * (tw - 0.2) * 0.9
      out.fillStyle = 'rgb(' + bulbs[i + 2] + ',' + bulbs[i + 3] + ',' + bulbs[i + 4] + ')'
      out.fillRect(x - px * 0.5, y - px * 0.5, px * 2, px * 2)
    }
    out.globalAlpha = 1
    out.globalCompositeOperation = 'source-over'
  }

  function drawCabin(k) {
    makeCabinCut()
    if (!cabinCut) return false
    var cw = canvas.width, ch = canvas.height
    // the last frame: the whole village fills the window (on a phone, its middle, around our house)
    var s1 = Math.max(cw / PW, ch / PH)
    var fx1 = clamp(cw / 2 - (WIN.x + WIN.w / 2) * s1, cw - PW * s1, 0)
    var fy1 = (ch - PH * s1) / 2
    // at the start the window's glass covers the whole screen, so the room is seen exactly as before
    var s0 = Math.max(cw / WIN.w, ch / WIN.h) * 1.06
    var s = Math.exp(lerp(Math.log(s0), Math.log(s1), k))
    var q = (s0 - s) / (s0 - s1) // how far along the move, in screen terms
    var wx1 = fx1 + (WIN.x + WIN.w / 2) * s1
    var wy1 = fy1 + (WIN.y + WIN.h / 2) * s1
    var wcx = lerp(cw / 2, wx1, q), wcy = lerp(ch / 2, wy1, q)
    var x0 = wcx - (WIN.x + WIN.w / 2) * s, y0 = wcy - (WIN.y + WIN.h / 2) * s
    out.imageSmoothingEnabled = false
    out.fillStyle = cabinSky
    out.fillRect(0, 0, cw, ch)
    out.fillStyle = cabinSnow
    out.fillRect(0, y0 + PH * s - 2, cw, ch)
    // the room, through the glass: the very view the reader had, shrinking with the cabin as the camera
    // backs away (so nothing jumps), seen only through the glass
    var gx = x0 + WIN.x * s, gy = y0 + WIN.y * s, gwid = WIN.w * s, ght = WIN.h * s
    var f = s / s0
    out.fillStyle = '#100c0a'
    out.fillRect(gx, gy, gwid, ght)
    out.save()
    out.beginPath()
    out.rect(gx, gy, gwid, ght)
    out.clip()
    // just big enough to fill the part of the glass that is on screen (1 at the start: no jump)
    var vx0 = Math.max(gx, 0), vx1 = Math.min(gx + gwid, cw), vy0 = Math.max(gy, 0), vy1 = Math.min(gy + ght, ch)
    var z = Math.max(1, Math.max(Math.abs(vx0 - wcx), Math.abs(vx1 - wcx)) / (cw * f / 2), Math.max(Math.abs(vy0 - wcy), Math.abs(vy1 - wcy)) / (ch * f / 2))
    var rwid = cw * f * z, rhgt = ch * f * z
    out.drawImage(world, cam.cx, cam.cy, cam.sw, cam.sh, wcx - rwid / 2, wcy - rhgt / 2, rwid, rhgt)
    out.restore()
    // only the part of the picture that is on screen (it is enormous at the start of the move)
    var sx0 = Math.max(0, -x0 / s), sy0 = Math.max(0, -y0 / s)
    var sx1 = Math.min(PW, (cw - x0) / s), sy1 = Math.min(PH, (ch - y0) / s)
    if (sx1 > sx0 && sy1 > sy0) {
      // right against the glass the picture is magnified so much that its pixels would be huge blocks;
      // there it is drawn soft, like a lens focused on the room beyond, and sharpens into pixel art as
      // the camera backs away
      var soft = clamp((s / (s1 || 1) - 6) / 10, 0, 1)
      var dx = x0 + sx0 * s, dy = y0 + sy0 * s, dw = (sx1 - sx0) * s, dh = (sy1 - sy0) * s
      if (soft < 1) out.drawImage(cabinCut, sx0, sy0, sx1 - sx0, sy1 - sy0, dx, dy, dw, dh)
      if (soft > 0) {
        out.imageSmoothingEnabled = true
        out.imageSmoothingQuality = 'high'
        out.globalAlpha = soft
        out.drawImage(cabinCut, sx0, sy0, sx1 - sx0, sy1 - sy0, dx, dy, dw, dh)
        out.globalAlpha = 1
        out.imageSmoothingEnabled = false
      }
    }
    // the window glows out into the night, and lays a little warm light on the snow below it
    var wg = smooth(ramp(k, 0.35, 0.8)) * (0.85 + 0.15 * flick)
    if (wg > 0.01) {
      var wx = gx + gwid / 2, wy = gy + ght / 2, wr = Math.max(gwid, ght) * 1.6
      out.globalCompositeOperation = 'lighter'
      var hg = out.createRadialGradient(wx, wy, ght * 0.3, wx, wy, wr)
      hg.addColorStop(0, 'rgba(255,170,90,' + (0.16 * wg).toFixed(3) + ')')
      hg.addColorStop(1, 'rgba(255,140,60,0)')
      out.fillStyle = hg
      out.fillRect(wx - wr, wy - wr, wr * 2, wr * 2)
      var sy = gy + ght + 9 * s, sr = gwid * 1.6
      var sg = out.createRadialGradient(wx, sy, 0, wx, sy, sr)
      sg.addColorStop(0, 'rgba(255,175,100,' + (0.18 * wg).toFixed(3) + ')')
      sg.addColorStop(1, 'rgba(255,150,70,0)')
      out.fillStyle = sg
      out.save()
      out.translate(wx, sy)
      out.scale(1, 0.32)
      out.translate(-wx, -sy)
      out.fillRect(wx - sr, sy - sr, sr * 2, sr * 2)
      out.restore()
      out.globalCompositeOperation = 'source-over'
    }
    drawLights(smooth(ramp(k, 0.4, 0.9)), x0, y0, s)
    drawSnow(smooth(ramp(k, 0.25, 0.8)), Math.min(s, s1 * 2.5))
    // the window's cross bars, coming into focus as you leave
    var bars = smooth(ramp(k, 0.12, 0.45))
    if (bars > 0) {
      out.globalAlpha = bars
      out.fillStyle = '#2b1d14'
      out.fillRect(gx + 7 * s, gy, 1.5 * s, ght)
      out.fillRect(gx, gy + 11.5 * s, gwid, 1.5 * s)
      out.globalAlpha = 1
    }
    return true
  }

  /* Unlocks on the mantel: as the reader scrolls through the trophy scene, the four achievements in
     the row light up one at a time (CSS, from --tp) and each sets off a little burst of gold sparks
     from a trophy on the mantel (points in the picture's 480 x 268 pixels). */
  var CUPS = [[112, 156], [245, 142], [322, 154], [377, 148]]
  var UNLOCK_AT = [0.2, 0.25, 0.3, 0.35]
  var fired = [false, false, false, false], gold = []
  function unlocks(pan) {
    var cw = canvas.width, ch = canvas.height
    var s = Math.max(cw / 480, ch / 268), dx = (cw - 480 * s) / 2 - pan * cw, dy = (ch - 268 * s) / 2
    for (var i = 0; i < 4; i++) {
      if (tpS < UNLOCK_AT[i] - 0.02) fired[i] = false
      else if (!fired[i] && tpS >= UNLOCK_AT[i] && tpS < UNLOCK_AT[i] + 0.06) {
        fired[i] = true
        var x = dx + CUPS[i][0] * s, y = dy + CUPS[i][1] * s
        for (var n = 0; n < 34; n++) {
          var a = Math.random() * Math.PI * 2, v = (0.4 + Math.random()) * s * 22
          gold.push({ x: x, y: y, vx: Math.cos(a) * v, vy: Math.sin(a) * v - s * 18, life: 0.6 + Math.random() * 0.7, age: 0 })
        }
      }
    }
    var px = Math.max(2, Math.round(s * 1.2))
    for (var j = 0; j < gold.length; j++) {
      var g = gold[j], k = 1 - g.age / g.life
      out.fillStyle = k > 0.66 ? '#fff4d6' : k > 0.33 ? '#ffd166' : '#f59e0b'
      out.globalAlpha = Math.min(1, k * 1.6)
      out.fillRect(Math.round(g.x / px) * px, Math.round(g.y / px) * px, px, px)
    }
    out.globalAlpha = 1
  }
  function stepGold(dt) {
    var s = Math.max(canvas.width / 480, canvas.height / 268)
    for (var j = gold.length - 1; j >= 0; j--) {
      var g = gold[j]
      g.age += dt
      if (g.age >= g.life) { gold.splice(j, 1); continue }
      g.vy += s * 60 * dt
      g.vx *= 1 - dt * 1.5
      g.x += g.vx * dt
      g.y += g.vy * dt
    }
  }

  /* "Pull up a chair.": a warm pool of light on the rug, a place left free by the fire for the reader.
     Drawn as dithered pixels so it sits in the picture rather than over it. */
  var SEAT = { x: 0.5, y: 0 }
  function drawSeat(a) {
    if (a <= 0.01) return
    var cx = toScreenX(fb.x + fb.w * SEAT.x - 6) * dpr, cy = toScreenY(Math.min(IH - 7, floorY + 31)) * dpr
    var sx = vw / cam.sw * dpr // screen pixels per picture pixel
    var rx = 24 * sx, ry = 6.5 * sx
    var p = Math.max(2, Math.round(sx))
    var pulse = 0.85 + 0.15 * flick
    out.globalCompositeOperation = 'lighter'
    for (var y = -ry; y <= ry; y += p) {
      for (var x = -rx; x <= rx; x += p) {
        var d = (x * x) / (rx * rx) + (y * y) / (ry * ry)
        if (d > 1) continue
        var v = (1 - d) * a * pulse
        var bx = Math.round((cx + x) / p) & 3, by = Math.round((cy + y) / p) & 3
        var b = (BAYER[by * 4 + bx] + 0.5) / 16
        var lvl = v > b * 0.9 + 0.35 ? 3 : v > b * 0.9 + 0.12 ? 2 : v > b * 0.6 ? 1 : 0
        if (!lvl) continue
        out.fillStyle = lvl === 3 ? 'rgba(255,180,100,0.55)' : lvl === 2 ? 'rgba(242,120,50,0.38)' : 'rgba(200,80,30,0.22)'
        out.fillRect(Math.round((cx + x) / p) * p, Math.round((cy + y) / p) * p, p, p)
      }
    }
    out.globalCompositeOperation = 'source-over'
  }

  /* In the room, the mouse carries a small warm light: it brightens what it passes over. */
  function drawCandle(a) {
    if (ptrX < 0 || a <= 0.01) return
    ptrA = lerp(ptrA, 1, 0.08)
    var x = ptrX * dpr, y = ptrY * dpr, r = Math.min(canvas.width, canvas.height) * 0.22
    var g = out.createRadialGradient(x, y, 0, x, y, r)
    var k = a * ptrA * (0.9 + 0.1 * flick)
    g.addColorStop(0, 'rgba(255,170,90,' + (0.2 * k).toFixed(3) + ')')
    g.addColorStop(0.5, 'rgba(242,106,46,' + (0.07 * k).toFixed(3) + ')')
    g.addColorStop(1, 'rgba(242,106,46,0)')
    out.globalCompositeOperation = 'lighter'
    out.fillStyle = g
    out.fillRect(x - r, y - r, r * 2, r * 2)
    out.globalCompositeOperation = 'source-over'
  }

  /* Flying in: the room outside the hearth falls into shadow, so the eye goes into the fire and the
     guests' hats and shoulders passing the camera don't fill the corners. */
  function drawFocus(a) {
    if (a <= 0.01) return
    var cx = toScreenX(fb.x + fb.w / 2) * dpr, cy = toScreenY(fb.y + fb.h * 0.62) * dpr
    var r0 = Math.min((toScreenX(fb.x + fb.w) - toScreenX(fb.x)) * dpr * 0.5, Math.min(canvas.width, canvas.height) * 0.3)
    var r1 = Math.max(r0 * 1.6, Math.max(canvas.width, canvas.height) * 0.5)
    var g = out.createRadialGradient(cx, cy, r0, cx, cy, r1)
    g.addColorStop(0, 'rgba(8,6,5,0)')
    g.addColorStop(0.35, 'rgba(8,6,5,' + (0.7 * a).toFixed(3) + ')')
    g.addColorStop(1, 'rgba(8,6,5,' + (0.96 * a).toFixed(3) + ')')
    out.fillStyle = g
    out.fillRect(0, 0, canvas.width, canvas.height)
    // and the floor in front of the hearth, where the guests sit, goes dark first
    var by = toScreenY(fb.y + fb.h) * dpr
    if (by < canvas.height) {
      var lg = out.createLinearGradient(0, by - 4 * dpr, 0, by + canvas.height * 0.14)
      lg.addColorStop(0, 'rgba(8,6,5,0)')
      lg.addColorStop(1, 'rgba(8,6,5,' + (0.94 * a).toFixed(3) + ')')
      out.fillStyle = lg
      out.fillRect(0, by - 4 * dpr, canvas.width, canvas.height - by + 4 * dpr)
    }
  }

  /* "In from the cold": at first the window's edges are frosted, in pixel crystals; they melt back
     to the corners as the fire catches (and never come back). */
  var frost = 1
  function drawFrost(f) {
    if (f <= 0.01) return
    var half = Math.min(mw, mh) * 0.5
    for (var y = 0; y < mh; y++) {
      for (var x = 0; x < mw; x++) {
        var i = y * mw + x
        var d = Math.min(x, mw - 1 - x, y, mh - 1 - y) / half
        // corners frost deeper than the middle of an edge
        var cx = Math.min(x, mw - 1 - x) / half, cy = Math.min(y, mh - 1 - y) / half
        var v = d + 0.22 * noise[i] + 0.12 * Math.min(cx, cy) - 0.08 * (1 - Math.max(cx, cy))
        var reach = f * (mw < 70 ? 0.3 : 0.42)
        if (v > reach) continue
        var edge = (reach - v) / 0.08
        var b = (BAYER[(y & 3) * 4 + (x & 3)] + 0.5) / 16
        if (edge < 1 && edge < b) continue
        var w = noise[(i * 7) % noise.length]
        out.fillStyle = w > 0.8 ? 'rgba(236,244,255,0.85)' : w > 0.45 ? 'rgba(190,212,236,0.7)' : 'rgba(140,168,204,0.55)'
        out.fillRect(x * CELL * dpr, y * CELL * dpr, CELL * dpr, CELL * dpr)
      }
    }
  }

  function compose(fa) {
    var inTour = tpS > 0.0005 && !tourPast
    if (inTour) {
      var t1 = smooth(ramp(tpS, 0.02, 0.2))
      var panLin = ramp(tpS, 0.455, 0.565)
      var pan = smooth(panLin)
      var blur = Math.pow(Math.sin(Math.PI * panLin), 1.5)
      var t3 = smooth(ramp(tpS, 0.82, 0.98))
      if (t1 < 1 || fa > 0) drawFlamesTo(out, 1)
      if (t1 > 0) {
        if (t1 >= 1) drawWallTo(out, pan, blur)
        else { makeMask(t1, 'burn'); throughMask(function (c) { drawWallTo(c, pan, 0) }, true) }
        unlocks(pan)
      }
      if (t3 > 0) {
        if (t3 >= 1) drawRoomTo(out)
        else {
          // the room returns from its fire outwards: the bookcase wall is lit away from the hearth
          makeMask(t3, 'glow', toScreenX(fb.x + fb.w / 2) / CELL, toScreenY(fb.y + fb.h * 0.7) / CELL)
          throughMask(drawRoomTo, true)
        }
      }
      return
    }
    // one continuous pull-back, from inside the room to the whole village
    var k = ramp(darkS, 0, 0.9)
    k = k * k * (3 - 2 * k) * 0.5 + k * 0.5
    var pull = Math.round(k * 1000) / 1000
    if (pull !== lastPull) { lastPull = pull; root.style.setProperty('--pull', String(pull)) }
    if (k > 0.001 && fa < 0.01 && drawCabin(k)) return
    if (fa < 1) drawRoomTo(out)
    if (frost > 0.01 && Zs < 0.2) drawFrost(frost)
    if (fa < 1 && Zs < 0.35 && !keptOn) drawCandle(1 - smooth(ramp(Zs, 0.05, 0.35)))
    if (fa < 1 && Zs > 0.15) drawFocus(smooth(ramp(Zs, 0.15, 0.7)) * (1 - fa))
    if (fa < 1 && seatS > 0.01) drawSeat(seatS * (1 - smooth(ramp(darkS, 0, 0.3))))
    if (fa > 0) drawFlamesTo(out, fa)
    if (keptOn && fa > 0.5) drawKept(kpS)
  }

  /* "Every save, kept.": the window goes dark except inside the letters, where the fire shows through.
     Then the camera flies into one stroke of a letter until the fire fills the window again.
     The words are set once into their own canvas; `aim` is a point deep inside a stroke, near the
     middle, to fly into. */
  var words = null, aim = null, glow = null
  function setWords() {
    words = document.createElement('canvas')
    var c = words.getContext('2d')
    var narrow = vw < 720
    var lines = narrow ? ['Every save,', 'kept.'] : ['Every save, kept.']
    var size = 200
    c.font = '600 ' + size + 'px Fraunces, Georgia, serif'
    var wMax = Math.max.apply(null, lines.map(function (l) { return c.measureText(l).width }))
    var lh = size * 1.02
    var fit = Math.min((vw * 0.88) / wMax, (vh * (narrow ? 0.4 : 0.3)) / (lh * lines.length))
    var px = size * fit * dpr
    words.width = Math.ceil(wMax * fit * dpr + px * 0.2)
    words.height = Math.ceil(lh * fit * dpr * lines.length + px * 0.3)
    c.font = '600 ' + px + 'px Fraunces, Georgia, serif'
    c.textAlign = 'center'
    c.textBaseline = 'alphabetic'
    c.fillStyle = '#fff'
    lines.forEach(function (l, i) { c.fillText(l, words.width / 2, px * 0.95 + i * lh * fit * dpr) })
    // the point closest to the middle that sits well inside a stroke
    var d = c.getImageData(0, 0, words.width, words.height).data, W2 = words.width, H2 = words.height
    var r = Math.max(2, Math.round(px * 0.035)), best = null, bestD = 1e9
    var inside = function (x, y) { return x >= 0 && y >= 0 && x < W2 && y < H2 && d[(y * W2 + x) * 4 + 3] > 200 }
    for (var y = r; y < H2 - r; y += 2) {
      for (var x = r; x < W2 - r; x += 2) {
        if (!inside(x, y) || !inside(x - r, y) || !inside(x + r, y) || !inside(x, y - r) || !inside(x, y + r)) continue
        var dd = Math.hypot(x - W2 / 2, (y - H2 * 0.45) * 2)
        if (dd < bestD) { bestD = dd; best = { x: x, y: y } }
      }
    }
    aim = best || { x: W2 / 2, y: H2 / 2 }
    // an ember glow for inside the letters, so the words read even where the flames are low
    glow = document.createElement('canvas')
    glow.width = W2
    glow.height = H2
    var g = glow.getContext('2d')
    g.drawImage(words, 0, 0)
    g.globalCompositeOperation = 'source-in'
    var gr = g.createLinearGradient(0, 0, 0, H2)
    gr.addColorStop(0, '#f59e0b')
    gr.addColorStop(1, '#9a3412')
    g.fillStyle = gr
    g.fillRect(0, 0, W2, H2)
    // the line under the words sits just below them
    if (keptEl) keptEl.style.setProperty('--kb', Math.round(vh * 0.47 + H2 / dpr / 2 + 8) + 'px')
  }

  function drawKept(k) {
    if (!words) setWords()
    var cw = canvas.width, ch = canvas.height
    var dim = smooth(ramp(k, 0.02, 0.2)) * (1 - smooth(ramp(k, 0.86, 1)))
    if (dim <= 0.001) return
    var fly = smooth(ramp(k, 0.5, 0.96))
    var s = Math.exp(Math.log(60) * fly * fly) // slow at first, then fast through the letter
    var ty = ch * 0.47
    var ax = lerp(words.width / 2, aim.x, smooth(ramp(fly, 0, 0.35)))
    var ay = lerp(words.height / 2, aim.y, smooth(ramp(fly, 0, 0.35)))
    tctx.setTransform(1, 0, 0, 1, 0, 0)
    tctx.globalCompositeOperation = 'source-over'
    tctx.clearRect(0, 0, cw, ch)
    tctx.fillStyle = 'rgb(14,13,13)'
    tctx.fillRect(0, 0, cw, ch)
    tctx.globalCompositeOperation = 'destination-out'
    tctx.imageSmoothingEnabled = true
    tctx.setTransform(s, 0, 0, s, cw / 2 - ax * s, ty - ay * s)
    tctx.drawImage(words, 0, 0)
    tctx.setTransform(1, 0, 0, 1, 0, 0)
    tctx.globalCompositeOperation = 'source-over'
    out.globalAlpha = dim
    out.drawImage(tmp, 0, 0)
    // warm the letters from inside while they are still words (not once the camera is through them)
    var warm = dim * 0.42 * (1 - smooth(ramp(fly, 0.2, 0.7)))
    if (warm > 0.01) {
      out.globalAlpha = warm
      out.globalCompositeOperation = 'screen'
      out.imageSmoothingEnabled = true
      out.setTransform(s, 0, 0, s, cw / 2 - ax * s, ty - ay * s)
      out.drawImage(glow, 0, 0)
      out.setTransform(1, 0, 0, 1, 0, 0)
      out.globalCompositeOperation = 'source-over'
    }
    out.globalAlpha = 1
  }

  /* ---- the loop ------------------------------------------------------------------------------------ */
  var STEP = 90, STEP_F = 40, accF = 0, fireT = 0, flamesWarm = false, raf = 0, last = 0, acc = 0 // the room is relit about 11 times a second
  var heatRoom = 0, heatFlames = 0, flick = 1
  var stats = { fps: 0, ms: 0, Z: 0 }
  var frames = 0, draws = 0, ms = 0, since = 0
  window.__fire = stats

  function frame(ts) {
    raf = requestAnimationFrame(frame)
    var dt = Math.min(0.1, (ts - last) / 1000 || 0.016)
    last = ts
    frames++

    var moving = Math.abs(Z - Zs) > 0.0005 || Math.abs(kp - kpS) > 0.0005 || Math.abs(tp - tpS) > 0.0005 || Math.abs(dark - darkS) > 0.0005
    tpS = lerp(tpS, tp, 1 - Math.exp(-dt * 10))
    kpS = lerp(kpS, kp, 1 - Math.exp(-dt * 10))
    seatS = lerp(seatS, seat, 1 - Math.exp(-dt * 3))
    if (Math.abs(seat - seatS) > 0.002) dirty = true
    Zs = lerp(Zs, Z, 1 - Math.exp(-dt * 9))
    var tIgn = (ts - started) / 1000
    var ign = igniting ? smooth(ramp(tIgn, 0.3, 2.2)) : 1
    // the frost melts as the fire catches, or at once if the reader is already scrolling
    var fNow = igniting ? 1 - smooth(ramp(tIgn, 0.5, 3.4)) : 0
    if (fNow < frost) { frost = Math.max(0, lerp(frost, fNow, igniting ? 1 : 1 - Math.exp(-dt * 4))); if (frost < 0.01) frost = 0; dirty = true }
    var fa = smooth(ramp(Zs, 0.72, 0.96)) // how much of the window is the flames layer
    darkS = lerp(darkS, dark, 1 - Math.exp(-dt * 4))
    var out1 = 1 - smooth(ramp(darkS, 0.55, 1))
    // outside: the cabin fades in as the fire dies, eased so there is no hard step
    var nightV = Math.round(ramp(darkS, 0.45, 1) * 1000) / 1000
    if (nightV !== lastNight) { lastNight = nightV; root.style.setProperty('--night', String(nightV)) }
    heatRoom = lerp(heatRoom, ign * (1 + 0.3 * Zs) * out1, 1 - Math.exp(-dt * 2))
    surge = Math.max(0, surge - dt * 0.8)
    stoke = Math.max(0, stoke - dt * 0.7)
    heatFlames = lerp(heatFlames, zoneHeat + 0.3 * surge, 1 - Math.exp(-dt * (zoneHeat > heatFlames ? 2.2 : 1.4)))
    wind = lerp(wind, windWant, 1 - Math.exp(-dt * 3))

    stats.heat = fa > 0.5 ? heatFlames : heatRoom
    stats.kp = kpS
    stats.out = out1
    if (gold.length) { stepGold(dt); dirty = true }
    // the snow keeps falling while the cabin is in view, redrawn about 30 times a second (it needs no
    // more, and the cabin frame is the costliest one to draw)
    snowDt = 0
    if (darkS > 0.05 && (tourPast || Zs < 0.01 && tpS < 0.001)) {
      snowAcc += dt
      if (snowAcc >= 0.033) { snowDt = snowAcc; snowAcc = 0; dirty = true }
    }
    camera()

    acc += dt * 1000
    var stepped = false
    if (acc >= STEP) {
      acc %= STEP
      tick++
      flick = lerp(flick, 0.86 + Math.random() * 0.14, 0.35)
      // the demo window catches the firelight
      if (demoNear) demoEl.style.setProperty('--fl', (Math.min(1.3, heatFlames) * (flick - 0.8) * 5).toFixed(2))
      if (fa < 1) stepRoomSparks(heatRoom, 0)
      stepped = true
    }
    // both fires move on one clock, sampled about 25 times a second: the flames are a field that
    // depends only on that clock, so each sample is a small, even step on from the last
    fireT += dt
    var fired = false
    accF += dt * 1000
    if (accF >= STEP_F) {
      accF %= STEP_F
      ftick++
      if (fa < 1) {
        stepRoomFire(Math.min(1.35, heatRoom + stoke * 0.45), 1 - smooth(ramp(darkS, 0.7, 1)), fireT)
        fired = true
      }
      if (fa > 0) {
        var hf = Math.min(1.3, heatFlames + stoke * 0.4)
        // behind "Every save, kept." the flames climb higher, so they lick up through the letters
        stepFlames(hf + (keptOn ? 0.4 * smooth(ramp(kpS, 0, 0.15)) : 0), fireT)
        stepEmbers(hf, null, STEP_F / 90)
        fired = true
      }
    }

    if (stepped || moving || dirty || fired) {
      var t0 = performance.now()
      if (fa < 1 && !(stepped || moving || dirty)) paintFirebox(roomI, true) // only the fire moved
      else if (fa < 1) {
        drawRoom(Math.min(1.5, heatRoom * flick + stoke * 0.4), (0.3 + 0.32 * ign) * (1 - 0.55 * smooth(ramp(darkS, 0.55, 1))))
      }
      if (fa > 0) drawFlames(Math.min(1.3, heatFlames + stoke * 0.4))
      compose(fa)
      ms += performance.now() - t0
      draws++
      dirty = false
      if (!root.classList.contains('live')) root.classList.add('live')
    }

    if (ts - since > 2000) {
      var secs = (ts - since) / 1000
      stats.fps = Math.round((frames / secs) * 10) / 10
      stats.ms = draws ? Math.round((ms / draws) * 100) / 100 : 0
      stats.Z = Math.round(Zs * 1000) / 1000
      frames = draws = 0
      ms = 0
      since = ts
    }
  }

  function start() {
    if (raf || document.hidden) return
    last = since = performance.now()
    raf = requestAnimationFrame(frame)
  }
  function stop() {
    cancelAnimationFrame(raf)
    raf = 0
  }

  /* ---- the reader's hands --------------------------------------------------------------------------- */
  function interactive(el) { return el && el.closest && el.closest('a, button, input, summary, dt, dd, p, h1, h2, img') }

  function init() {
    readPicture()
    layout()
    started = performance.now()
    read()
    Zs = Z
    if (window.scrollY > 40) igniting = false
    window.addEventListener('scroll', read, { passive: true })
    window.addEventListener('fireplace:heat', function () { surge = 1; read() })
    // a save brought back: a wave of sparks runs along the fire from left to right
    window.addEventListener('fireplace:relight', function () {
      stoke = 1
      for (var w = 0; w < 9; w++) (function (w) { setTimeout(function () { stepEmbers(1.2, (w + 0.5) / 9 * gw); dirty = true }, w * 70) })(w)
    })
    // reaching for a download stokes the fire
    ;[].forEach.call(document.querySelectorAll('.btn-fire'), function (b) {
      var up = function () { stoke = Math.max(stoke, 0.9); surge = Math.max(surge, 0.6) }
      b.addEventListener('pointerenter', up)
      b.addEventListener('focus', up)
    })
    window.addEventListener('resize', function () { layout(); read() }, { passive: true })
    window.addEventListener('pointermove', function (e) {
      if (e.pointerType === 'mouse') windWant = ((e.clientX / vw) - 0.5) * 0.3
      if (e.pointerType === 'mouse') { ptrX = e.clientX; ptrY = e.clientY; dirty = true }
      // inside the fire, the pointer leaves a trail of sparks that drift up
      if (e.pointerType === 'mouse' && Zs > 0.72 && embers.length < 200 && e.timeStamp - lastTrail > 35) {
        lastTrail = e.timeStamp
        for (var t = 0; t < 2; t++) embers.push({ x: e.clientX / C + (Math.random() - 0.5) * 2, y: e.clientY / C + (Math.random() - 0.5) * 2, vx: (Math.random() - 0.5) * 0.8, vy: -(0.6 + Math.random() * 1.2), life: 25 + Math.random() * 40 })
        dirty = true
      }
    }, { passive: true })
    window.addEventListener('click', function (e) {
      if (interactive(e.target)) return
      stoke = 1
      if (Zs > 0.72) stepEmbers(1, e.clientX / C)
      else stepRoomSparks(1, 46)
    })
    document.addEventListener('visibilitychange', function () { document.hidden ? stop() : start() })
    if (reduce.addEventListener) {
      reduce.addEventListener('change', function () {
        if (!reduce.matches) return
        stop()
        root.classList.remove('live')
      })
    }
    // the cut-out words are set in Fraunces; set them again once it has loaded
    if (document.fonts && document.fonts.load) document.fonts.load('600 200px Fraunces').then(function () { words = null; dirty = true })
    // answers and footer columns rise in one after another as they come into view
    var rev = [].slice.call(document.querySelectorAll('.faq > div, .foot-grid > div'))
    rev.forEach(function (el, i) { el.style.setProperty('--i', String(i % 4)); el.classList.add('rv') })
    if ('IntersectionObserver' in window) {
      var rio = new IntersectionObserver(function (es) {
        es.forEach(function (e) { if (e.isIntersecting) { e.target.classList.add('in'); rio.unobserve(e.target) } })
      }, { rootMargin: '0px 0px -12% 0px' })
      rev.forEach(function (el) { rio.observe(el) })
    } else rev.forEach(function (el) { el.classList.add('in') })
    stats.world = world
    stats.origin = function () { return { ox: ox, oy: oy, IW: IW, IH: IH } }
    start()
  }
})()
