/* The fire's sound, made on the spot with Web Audio: a low rumble, a soft hiss and random crackles.
   Off until the reader turns it on (the button in the header); nothing is downloaded. It follows the
   fire: louder when the fire is high (window.__fire.heat from scene.js), silent once it has gone out. */
(function () {
  'use strict'
  var btn = document.querySelector('[data-sound]')
  var AC = window.AudioContext || window.webkitAudioContext
  if (!btn || !AC) return
  btn.hidden = false

  var ctx = null, master = null, rumble = null, hiss = null, on = false, timer = 0, follow = 0

  function noise(seconds, brown) {
    var n = Math.floor(ctx.sampleRate * seconds), b = ctx.createBuffer(1, n, ctx.sampleRate), d = b.getChannelData(0), last = 0
    for (var i = 0; i < n; i++) {
      var w = Math.random() * 2 - 1
      if (brown) { last = (last + 0.02 * w) / 1.02; d[i] = last * 3.5 } else d[i] = w
    }
    return b
  }

  function loop(buf, type, freq, q) {
    var src = ctx.createBufferSource()
    src.buffer = buf
    src.loop = true
    var f = ctx.createBiquadFilter()
    f.type = type
    f.frequency.value = freq
    if (q) f.Q.value = q
    var g = ctx.createGain()
    g.gain.value = 0
    src.connect(f).connect(g).connect(master)
    src.start()
    return g
  }

  var burst = null
  function crackle() {
    var h = heat()
    if (h > 0.02) {
      var t = ctx.currentTime
      var src = ctx.createBufferSource()
      src.buffer = burst
      var f = ctx.createBiquadFilter()
      f.type = 'bandpass'
      f.frequency.value = 900 + Math.random() * 4200
      f.Q.value = 0.7 + Math.random() * 2
      var g = ctx.createGain()
      var peak = (0.03 + Math.random() * Math.random() * 0.32) * Math.min(1.2, h)
      var len = 0.006 + Math.random() * Math.random() * 0.05
      g.gain.setValueAtTime(peak, t)
      g.gain.exponentialRampToValueAtTime(0.0001, t + len)
      var node = src.connect(f).connect(g)
      if (ctx.createStereoPanner) {
        var p = ctx.createStereoPanner()
        p.pan.value = Math.random() * 1.2 - 0.6
        node = node.connect(p)
      }
      node.connect(master)
      src.start(t, Math.random() * 0.4, len + 0.01)
      // now and then a crackle comes in a little cluster, like a pocket of sap
      if (Math.random() < 0.18) setTimeout(crackle, 20 + Math.random() * 60)
    }
    // about 4 to 10 crackles a second, more when the fire is high
    timer = setTimeout(crackle, -Math.log(1 - Math.random()) * 1000 / (3 + 7 * Math.min(1.2, h)))
  }

  function heat() {
    var f = window.__fire
    if (!f || typeof f.heat !== 'number') return 0.8
    return Math.max(0, f.heat) * (typeof f.out === 'number' ? f.out : 1)
  }

  // one-off sounds: a whoosh through the letters, a hiss as the fire goes out
  function sweep(from, to, len, vol) {
    var t = ctx.currentTime
    var src = ctx.createBufferSource()
    src.buffer = burst
    src.loop = true
    var f = ctx.createBiquadFilter()
    f.type = 'bandpass'
    f.Q.value = 1.4
    f.frequency.setValueAtTime(from, t)
    f.frequency.exponentialRampToValueAtTime(to, t + len)
    var g = ctx.createGain()
    g.gain.setValueAtTime(0.0001, t)
    g.gain.exponentialRampToValueAtTime(vol, t + len * 0.35)
    g.gain.exponentialRampToValueAtTime(0.0001, t + len)
    src.connect(f).connect(g).connect(master)
    src.start(t)
    src.stop(t + len + 0.05)
  }
  var flewThrough = false, wentOut = false
  function moments() {
    var f = window.__fire
    if (!f) return
    if (typeof f.kp === 'number') {
      if (!flewThrough && f.kp > 0.62 && f.kp < 0.9) { flewThrough = true; sweep(260, 3200, 0.9, 0.16) }
      if (f.kp < 0.4) flewThrough = false
    }
    if (typeof f.out === 'number') {
      if (!wentOut && f.out < 0.25) { wentOut = true; sweep(5200, 1400, 1.6, 0.05) }
      if (f.out > 0.6) wentOut = false
    }
  }

  // follow the fire's heat, smoothly
  function track() {
    moments()
    var h = Math.min(1.3, heat()), t = ctx.currentTime
    rumble.gain.setTargetAtTime(0.09 * h, t, 0.4)
    hiss.gain.setTargetAtTime(0.012 * h, t, 0.4)
  }

  function start() {
    if (!ctx) {
      ctx = new AC()
      master = ctx.createGain()
      master.gain.value = 0
      master.connect(ctx.destination)
      burst = noise(0.5, false)
      rumble = loop(noise(3, true), 'lowpass', 380)
      hiss = loop(noise(2, false), 'highpass', 4200)
    }
    ctx.resume()
    master.gain.setTargetAtTime(0.9, ctx.currentTime, 0.5)
    clearTimeout(timer)
    crackle()
    clearInterval(follow)
    follow = setInterval(track, 250)
    track()
  }

  function stop() {
    clearTimeout(timer)
    clearInterval(follow)
    if (!ctx) return
    master.gain.setTargetAtTime(0, ctx.currentTime, 0.25)
    setTimeout(function () { if (!on) ctx.suspend() }, 1200)
  }

  function set(v) {
    on = v
    btn.setAttribute('aria-pressed', String(on))
    btn.querySelector('[data-sound-label]').textContent = on ? 'Sound on' : 'Sound off'
    on ? start() : stop()
  }

  btn.addEventListener('click', function () { set(!on) })

  // once, when the reader is inside the fire: a small card offering the sound (never again after
  // they answer; remembered in this browser only)
  var asked = false
  try { asked = localStorage.getItem('fireplace-sound-asked') === '1' } catch (e) {}
  function remember() { try { localStorage.setItem('fireplace-sound-asked', '1') } catch (e) {} }
  if (!asked) {
    var card = null
    var offer = function () {
      if (card || on || window.scrollY < window.innerHeight * 1.6) return
      window.removeEventListener('scroll', offer)
      card = document.createElement('div')
      card.className = 'snd-card'
      card.setAttribute('role', 'region')
      card.setAttribute('aria-label', 'Sound')
      card.innerHTML = '<p><b>This fire has its own sound.</b><span class="snd-more"> A soft crackle, made in your browser.</span></p>' +
        '<div><button type="button" class="btn btn-small" data-yes>Turn it on</button><button type="button" class="snd-no" data-no>Not now</button></div>'
      document.body.appendChild(card)
      requestAnimationFrame(function () { card.classList.add('in') })
      var close = function () { remember(); card.classList.remove('in'); setTimeout(function () { card.remove() }, 400) }
      card.querySelector('[data-yes]').addEventListener('click', function () { set(true); close() })
      card.querySelector('[data-no]').addEventListener('click', close)
      // unanswered, it slips away by itself (and isn't offered again)
      var idle = setTimeout(function () { if (card.isConnected) close() }, 10000)
      card.addEventListener('pointerenter', function () { clearTimeout(idle) })
      card.addEventListener('focusin', function () { clearTimeout(idle) })
    }
    window.addEventListener('scroll', offer, { passive: true })
    btn.addEventListener('click', function () { remember(); if (card) card.remove(); window.removeEventListener('scroll', offer) })
  }
  document.addEventListener('visibilitychange', function () {
    if (!on || !ctx) return
    document.hidden ? ctx.suspend() : ctx.resume()
  })
})()
