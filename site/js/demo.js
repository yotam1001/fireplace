/* Fireplace — the demo.
   A working miniature of the app, in the page: a library of real games, a game page with Play,
   a live session timer, a backup when the game closes, a save that breaks, and a restore.
   Nothing is launched or uploaded. The fire behind the page answers what happens here: this file
   sets data-heat on the section and tells scene.js with a 'fireplace:heat' event. */
(function () {
  'use strict'

  var section = document.getElementById('try')
  var view = section && section.querySelector('[data-view]')
  if (!view) return

  var recentBox = section.querySelector('[data-recent]')
  var search = section.querySelector('[data-search]')
  var live = section.querySelector('[data-live]')
  var breakBtn = section.querySelector('[data-break]')
  var guide = {}
  ;[].forEach.call(section.querySelectorAll('[data-guide]'), function (li) { guide[li.getAttribute('data-guide')] = li })

  /* ---- the library (real games; hours and backups are made up for the demo) ------------------- */
  var NOW = Date.now()
  var H = 3600000
  function g(slug, name, folder, hours, lastH, files, fav) {
    return {
      slug: slug, name: name, folder: folder, hours: hours, last: NOW - lastH * H, fav: !!fav,
      sessions: [
        { at: NOW - lastH * H - 95 * 60000, mins: 95 },
        { at: NOW - (lastH + 26) * H, mins: 142 },
        { at: NOW - (lastH + 50) * H, mins: 38 },
        { at: NOW - (lastH + 120) * H, mins: 211 }
      ],
      backups: [
        { at: NOW - lastH * H, kind: 'After playing', files: files },
        { at: NOW - (lastH + 26) * H, kind: 'After playing', files: files - 1 },
        { at: NOW - (lastH + 120) * H, kind: 'Manual', files: files - 2 }
      ]
    }
  }
  var games = [
    g('baldurs-gate-3', 'Baldur’s Gate 3', '%LOCALAPPDATA%\\Larian Studios\\Baldur’s Gate 3\\PlayerProfiles', 87, 2, 26, true),
    g('elden-ring', 'ELDEN RING', '%APPDATA%\\EldenRing', 212, 20, 4, true),
    g('sekiro', 'Sekiro: Shadows Die Twice', '%APPDATA%\\Sekiro', 64, 70, 3),
    g('stardew-valley', 'Stardew Valley', '%APPDATA%\\StardewValley\\Saves', 141, 3, 12, true),
    g('it-takes-two', 'It Takes Two', '%LOCALAPPDATA%\\ItTakesTwo', 18, 190, 6),
    g('split-fiction', 'Split Fiction', '%LOCALAPPDATA%\\SplitFiction', 15, 44, 6),
    g('metal-hellsinger', 'Metal: Hellsinger', '%LOCALAPPDATA%\\MetalHellsinger', 9, 400, 5),
    g('peak', 'PEAK', '%USERPROFILE%\\AppData\\LocalLow\\PEAK', 27, 8, 3),
    g('subnautica-2', 'Subnautica 2', '%USERPROFILE%\\AppData\\LocalLow\\Subnautica2', 33, 30, 18),
    g('little-nightmares-3', 'Little Nightmares III', '%LOCALAPPDATA%\\LittleNightmaresIII', 7, 260, 4),
    g('another-crabs-treasure', 'Another Crab’s Treasure', '%LOCALAPPDATA%\\AnotherCrabsTreasure', 22, 560, 5),
    g('repo', 'R.E.P.O.', '%USERPROFILE%\\AppData\\LocalLow\\REPO', 41, 12, 2, true),
    g('borderlands-2', 'Borderlands 2', '%USERPROFILE%\\Documents\\My Games\\Borderlands 2', 118, 900, 9)
  ]

  /* Baldur's Gate 3's real achievement list (js/achievements.js); which are unlocked is made up. */
  var ACH = window.FIREPLACE_ACHIEVEMENTS || []
  var ACH_TOTAL = 54
  ACH.forEach(function (a) { a.on = a.pct >= 45 })
  var pending = ACH.filter(function (a) { return !a.on && !a.hidden }).sort(function (a, b) { return b.pct - a.pct })[0] || null
  var unlockTimer = 0
  var toastBox = null

  var state = { view: 'library', game: null, running: null, backing: false, broken: null, query: '' }
  var done = {}
  var timer = 0

  /* ---- the fire --------------------------------------------------------------------------------- */
  var restTimer = 0
  function heat(v, rest) {
    clearTimeout(restTimer)
    section.setAttribute('data-heat', String(v))
    window.dispatchEvent(new CustomEvent('fireplace:heat'))
    if (rest) restTimer = setTimeout(function () { heat(rest) }, 3200)
  }

  /* ---- the guide -------------------------------------------------------------------------------- */
  var ORDER = ['open', 'play', 'stop', 'break', 'restore']
  function step(name) {
    if (done[name]) return
    done[name] = true
    paintGuide()
  }
  function paintGuide() {
    var current = null
    ORDER.forEach(function (n) {
      var li = guide[n]
      if (!li) return
      li.classList.toggle('done', !!done[n])
      li.classList.remove('now')
      if (!done[n] && !current) current = n
    })
    if (current && guide[current]) guide[current].classList.add('now')
    if (breakBtn) breakBtn.disabled = !(done.stop && !state.broken && state.game && !state.running && !state.backing)
    section.classList.toggle('all-done', !current)
  }

  /* ---- helpers ---------------------------------------------------------------------------------- */
  function el(tag, cls, text) {
    var e = document.createElement(tag)
    if (cls) e.className = cls
    if (text != null) e.textContent = text
    return e
  }
  function say(text) { if (live) { live.textContent = ''; live.textContent = text } }
  function when(t) {
    var d = new Date(t)
    var mins = Math.round((Date.now() - t) / 60000)
    var time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    if (mins < 1) return 'Just now'
    if (mins < 60) return mins + ' min ago'
    var today = new Date(); today.setHours(0, 0, 0, 0)
    if (t >= today.getTime()) return 'Today, ' + time
    if (t >= today.getTime() - 86400000) return 'Yesterday, ' + time
    return d.toLocaleDateString([], { day: 'numeric', month: 'short' }) + ', ' + time
  }
  function hours(h) { return h < 1 ? Math.round(h * 60) + ' min' : (Math.round(h * 10) / 10).toString().replace(/\.0$/, '') + ' h' }
  function clock(ms) {
    var s = Math.floor(ms / 1000)
    return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0')
  }

  /* ---- the sidebar ------------------------------------------------------------------------------ */
  function paintSide() {
    recentBox.textContent = ''
    games.slice().sort(function (a, b) { return b.last - a.last }).slice(0, 5).forEach(function (gm) {
      var b = el('button', 'side-game' + (state.game === gm ? ' on' : ''))
      b.type = 'button'
      var img = el('img')
      img.src = 'img/games/' + gm.slug + '-cover.webp'
      img.alt = ''
      img.width = 20
      img.height = 30
      b.appendChild(img)
      b.appendChild(el('span', null, gm.name))
      if (state.running && state.running.game === gm) b.appendChild(el('i', 'side-run', clock(Date.now() - state.running.at)))
      b.addEventListener('click', function () { openGame(gm) })
      recentBox.appendChild(b)
    })
    var lib = section.querySelector('[data-nav="library"]')
    lib.classList.toggle('on', state.view === 'library')
  }

  /* ---- the library ------------------------------------------------------------------------------ */
  function paintLibrary() {
    view.textContent = ''
    var head = el('div', 'lib-head')
    head.appendChild(el('h3', 'lib-title', 'Library'))
    var shown = games.filter(function (gm) { return gm.name.toLowerCase().indexOf(state.query) >= 0 })
    head.appendChild(el('span', 'lib-count', shown.length + (shown.length === 1 ? ' game' : ' games')))
    view.appendChild(head)
    var grid = el('div', 'lib-grid')
    shown.forEach(function (gm) {
      var card = el('button', 'card')
      card.type = 'button'
      var img = el('img')
      img.src = 'img/games/' + gm.slug + '-cover.webp'
      img.alt = ''
      img.width = 320
      img.height = 480
      img.loading = 'lazy'
      card.appendChild(img)
      if (gm.fav) card.appendChild(el('span', 'card-star', '★'))
      if (state.running && state.running.game === gm) card.appendChild(el('span', 'card-run', 'Running'))
      var meta = el('span', 'card-meta')
      meta.appendChild(el('span', 'card-name', gm.name))
      meta.appendChild(el('span', 'card-sub', hours(gm.hours) + ' played'))
      card.appendChild(meta)
      card.addEventListener('click', function () { openGame(gm) })
      grid.appendChild(card)
    })
    if (!shown.length) grid.appendChild(el('p', 'lib-none', 'No game called that.'))
    view.appendChild(grid)
  }

  /* ---- a game ----------------------------------------------------------------------------------- */
  function paintGame() {
    var gm = state.game
    view.textContent = ''
    var hero = el('div', 'gm-hero')
    hero.style.backgroundImage = 'url(img/games/' + gm.slug + '-hero.webp)'
    var back = el('button', 'gm-back', '‹ Library')
    back.type = 'button'
    back.addEventListener('click', showLibrary)
    hero.appendChild(back)
    var logo = el('img', 'gm-logo')
    logo.src = 'img/games/' + gm.slug + '-logo.webp'
    logo.alt = gm.name
    hero.appendChild(logo)
    view.appendChild(hero)

    var bar = el('div', 'gm-bar')
    var running = state.running && state.running.game === gm
    var other = state.running && !running
    if (running) {
      var run = el('span', 'gm-running')
      run.appendChild(el('span', 'pulse'))
      run.appendChild(el('span', null, 'Running · '))
      run.appendChild(el('b', null, clock(Date.now() - state.running.at)))
      bar.appendChild(run)
      var stop = el('button', 'gm-btn', 'Quit game')
      stop.type = 'button'
      stop.addEventListener('click', stopGame)
      bar.appendChild(stop)
    } else {
      var play = el('button', 'gm-play', state.backing ? 'Backing up…' : 'Play')
      play.type = 'button'
      play.disabled = state.backing || other || state.broken === gm
      if (other) play.title = 'Another game is running'
      play.addEventListener('click', function () { startGame(gm) })
      bar.appendChild(play)
    }
    var stats = el('dl', 'gm-stats')
    ;[['Played', hours(gm.hours + (running ? (Date.now() - state.running.at) / H : 0))], ['Last played', running ? 'Now' : when(gm.last)], ['Backups', String(gm.backups.length)]].forEach(function (p) {
      var d = el('div')
      d.appendChild(el('dt', null, p[0]))
      d.appendChild(el('dd', null, p[1]))
      stats.appendChild(d)
    })
    bar.appendChild(stats)
    view.appendChild(bar)

    if (state.broken === gm) {
      var warn = el('div', 'gm-warn')
      warn.appendChild(el('b', null, 'The save won’t load.'))
      warn.appendChild(el('span', null, ' Pick a backup below to roll back.'))
      view.appendChild(warn)
    }
    if (state.notice) {
      view.appendChild(el('div', 'gm-ok', state.notice))
    }

    var box = el('div', 'gm-backups')
    var h = el('div', 'gm-backups-head')
    h.appendChild(el('h4', null, 'Backups'))
    h.appendChild(el('span', 'gm-path', 'Google Drive › GameSaves › ' + gm.name))
    box.appendChild(h)
    var list = el('ul')
    gm.backups.forEach(function (b, i) {
      var li = el('li', b.fresh ? 'fresh' : '')
      var info = el('span', 'bk-info')
      var top = el('span', 'bk-when', when(b.at))
      if (i === 0) top.appendChild(el('i', 'bk-tag', 'Latest'))
      info.appendChild(top)
      info.appendChild(el('span', 'bk-sub', b.kind + ' · ' + b.files + (b.files === 1 ? ' file' : ' files')))
      li.appendChild(info)
      var r = el('button', 'gm-btn bk-restore', 'Restore')
      r.type = 'button'
      r.disabled = running || state.backing
      r.setAttribute('aria-label', 'Restore the backup from ' + when(b.at))
      r.addEventListener('click', function () { askRestore(gm, b) })
      li.appendChild(r)
      list.appendChild(li)
    })
    box.appendChild(list)
    var folder = el('p', 'gm-folder')
    folder.appendChild(el('span', null, 'Save folder '))
    folder.appendChild(el('code', null, gm.folder))
    box.appendChild(folder)

    var cols = el('div', 'gm-cols')
    if (gm.slug === 'baldurs-gate-3' && ACH.length) cols.appendChild(achievementsBox())
    cols.appendChild(historyBox(gm, running))
    view.insertBefore(cols, null)
    view.insertBefore(box, cols)
  }

  function achievementsBox() {
    var boxA = el('div', 'gm-panel gm-ach')
    var unlocked = ACH.filter(function (a) { return a.on }).length + 14 // the 42 without cached icons: 14 of them unlocked
    var head = el('div', 'gm-backups-head')
    head.appendChild(el('h4', null, 'Achievements'))
    head.appendChild(el('span', 'gm-path', unlocked + ' of ' + ACH_TOTAL + ' unlocked'))
    boxA.appendChild(head)
    var bar = el('div', 'ach-bar')
    var fill = el('i')
    fill.style.width = Math.round((unlocked / ACH_TOTAL) * 100) + '%'
    bar.appendChild(fill)
    boxA.appendChild(bar)
    var grid = el('ul', 'ach-grid')
    ACH.slice().sort(function (a, b) { return (b.on - a.on) || (b.pct - a.pct) }).forEach(function (a) {
      var li = el('li', a.on ? 'on' : '')
      if (a.fresh) li.className += ' fresh'
      var img = el('img')
      img.src = 'img/ach/' + a.n + '.webp'
      img.width = 64
      img.height = 64
      img.alt = ''
      li.appendChild(img)
      var tip = el('span', 'ach-tip')
      tip.appendChild(el('b', null, a.hidden && !a.on ? 'Hidden achievement' : a.name))
      tip.appendChild(el('span', null, (a.hidden && !a.on ? 'Keep playing to find out.' : a.desc) + ' ' + a.pct + '% of players.'))
      li.appendChild(tip)
      li.tabIndex = 0
      li.setAttribute('aria-label', (a.on ? 'Unlocked: ' : 'Locked: ') + (a.hidden && !a.on ? 'hidden achievement' : a.name))
      grid.appendChild(li)
    })
    boxA.appendChild(grid)
    boxA.appendChild(el('p', 'gm-note', 'From the game’s unlock files. New ones appear as you play.'))
    return boxA
  }

  function historyBox(gm, running) {
    var boxH = el('div', 'gm-panel gm-hist')
    var head = el('div', 'gm-backups-head')
    head.appendChild(el('h4', null, 'Play history'))
    head.appendChild(el('span', 'gm-path', gm.sessions.length + ' sessions'))
    boxH.appendChild(head)
    var max = Math.max.apply(null, gm.sessions.map(function (x) { return x.mins }).concat([60]))
    var chart = el('div', 'hist-chart')
    gm.sessions.slice(0, 8).reverse().forEach(function (x) {
      var b = el('i', x.fresh ? 'fresh' : '')
      b.style.height = Math.max(6, Math.round((x.mins / max) * 100)) + '%'
      b.title = when(x.at) + ': ' + length(x.mins)
      chart.appendChild(b)
    })
    if (running) chart.appendChild(el('i', 'now'))
    boxH.appendChild(chart)
    var list = el('ul', 'hist-list')
    gm.sessions.slice(0, 4).forEach(function (x) {
      var li = el('li', x.fresh ? 'fresh' : '')
      li.appendChild(el('span', null, when(x.at)))
      li.appendChild(el('b', null, length(x.mins)))
      list.appendChild(li)
    })
    boxH.appendChild(list)
    return boxH
  }
  function length(m) { return m < 1 ? '<1 min' : m < 60 ? Math.round(m) + ' min' : Math.floor(m / 60) + ' h ' + Math.round(m % 60) + ' min' }

  function toast(a) {
    if (toastBox && toastBox.parentNode) toastBox.parentNode.removeChild(toastBox)
    toastBox = el('div', 'toast')
    var img = el('img')
    img.src = 'img/ach/' + a.n + '.webp'
    img.alt = ''
    img.width = 44
    img.height = 44
    toastBox.appendChild(img)
    var t = el('span')
    t.appendChild(el('small', null, 'Achievement unlocked'))
    t.appendChild(el('b', null, a.name))
    toastBox.appendChild(t)
    section.querySelector('.demo').appendChild(toastBox)
    var mine = toastBox
    setTimeout(function () { mine.classList.add('out') }, 4600)
    setTimeout(function () { if (mine.parentNode) mine.parentNode.removeChild(mine) }, 5200)
  }

  function paint() {
    if (state.view === 'game' && state.game) paintGame()
    else paintLibrary()
    paintSide()
    paintGuide()
    section.classList.toggle('cold', !!state.broken)
  }

  /* ---- what you can do -------------------------------------------------------------------------- */
  function showLibrary() {
    state.view = 'library'
    state.notice = null
    paint()
  }
  function openGame(gm) {
    if (state.game !== gm) state.notice = null
    state.view = 'game'
    state.game = gm
    paint()
    view.scrollTop = 0
    step('open')
  }
  function startGame(gm) {
    state.running = { game: gm, at: Date.now() }
    state.notice = null
    gm.last = Date.now()
    clearInterval(timer)
    timer = setInterval(function () { if (state.view === 'game') paintGame(); paintSide() }, 1000)
    heat(0.9)
    say(gm.name + ' is running.')
    clearTimeout(unlockTimer)
    if (gm.slug === 'baldurs-gate-3' && pending && !pending.on) {
      unlockTimer = setTimeout(function () {
        if (!state.running || state.running.game !== gm) return
        pending.on = true
        pending.fresh = true
        toast(pending)
        say('Achievement unlocked: ' + pending.name)
        heat(1.1, 0.9)
        if (state.view === 'game') paintGame()
      }, 3500)
    }
    paint()
    step('play')
  }
  function stopGame() {
    var gm = state.running.game
    var spent = Date.now() - state.running.at
    clearInterval(timer)
    gm.hours += spent / H
    gm.last = Date.now()
    gm.sessions.forEach(function (x) { x.fresh = false })
    gm.sessions.unshift({ at: Date.now() - spent, mins: spent / 60000, fresh: true })
    clearTimeout(unlockTimer)
    state.running = null
    state.backing = true
    heat(0.75)
    say(gm.name + ' closed. Backing up its saves.')
    paint()
    setTimeout(function () {
      state.backing = false
      gm.backups.forEach(function (b) { b.fresh = false })
      gm.backups.unshift({ at: Date.now(), kind: 'After playing', files: gm.backups[0].files, fresh: true })
      if (gm.backups.length > 10) gm.backups.pop()
      state.notice = 'Backed up after playing (' + clock(spent) + '). Saved to Google Drive.'
      heat(0.95, 0.6)
      say('Backed up.')
      paint()
      step('stop')
    }, 1400)
  }
  function breakSave() {
    var gm = state.game
    if (!gm) return
    state.broken = gm
    state.notice = null
    heat(0.04)
    say('The save is broken. Restore a backup.')
    paint()
    step('break')
  }

  var dialog = null
  function askRestore(gm, b) {
    closeDialog()
    dialog = el('div', 'dlg-wrap')
    var d = el('div', 'dlg')
    d.setAttribute('role', 'dialog')
    d.setAttribute('aria-modal', 'true')
    d.setAttribute('aria-label', 'Restore this backup?')
    d.appendChild(el('h4', null, 'Restore this backup?'))
    d.appendChild(el('p', null, 'The save goes back to ' + when(b.at).toLowerCase() + '. Your current saves are backed up first, so you can undo it.'))
    var row = el('div', 'dlg-row')
    var cancel = el('button', 'gm-btn', 'Cancel')
    cancel.type = 'button'
    cancel.addEventListener('click', closeDialog)
    var ok = el('button', 'gm-play', 'Restore')
    ok.type = 'button'
    ok.addEventListener('click', function () { doRestore(gm, b) })
    row.appendChild(cancel)
    row.appendChild(ok)
    d.appendChild(row)
    dialog.appendChild(d)
    dialog.addEventListener('click', function (e) { if (e.target === dialog) closeDialog() })
    dialog.addEventListener('keydown', function (e) { if (e.key === 'Escape') closeDialog() })
    section.querySelector('.demo').appendChild(dialog)
    ok.focus()
  }
  function closeDialog() {
    if (dialog && dialog.parentNode) dialog.parentNode.removeChild(dialog)
    dialog = null
  }
  function doRestore(gm, b) {
    closeDialog()
    gm.backups.forEach(function (x) { x.fresh = false })
    gm.backups.unshift({ at: Date.now(), kind: 'Before restore', files: b.files, fresh: true })
    var wasBroken = state.broken === gm
    state.broken = null
    state.notice = (wasBroken ? 'Your save is back. ' : 'Restored. ') + 'The old one is kept as “Before restore”.'
    heat(1.15, 0.6)
    // the fire relights from end to end
    if (wasBroken) window.dispatchEvent(new CustomEvent('fireplace:relight'))
    say('Restored.')
    paint()
    if (wasBroken) step('restore')
  }

  /* ---- wiring ----------------------------------------------------------------------------------- */
  section.querySelector('[data-nav="library"]').addEventListener('click', showLibrary)
  if (search) {
    search.tabIndex = 0
    search.addEventListener('input', function () {
      state.query = search.value.trim().toLowerCase()
      state.view = 'library'
      paint()
    })
  }
  if (breakBtn) breakBtn.addEventListener('click', breakSave)
  // the trophy row in the achievements scene, from the same real list
  var row = document.querySelector('[data-trophies]')
  if (row) ACH.slice().sort(function (a, b) { return a.pct - b.pct }).slice(0, 4).forEach(function (a) {
    var li = el('li')
    var img = el('img')
    img.src = 'img/ach/' + a.n + '.webp'
    img.width = 64
    img.height = 64
    img.alt = ''
    img.loading = 'lazy'
    li.appendChild(img)
    var t = el('span')
    t.appendChild(el('b', null, a.name))
    t.appendChild(el('small', null, a.pct + '% of players'))
    li.appendChild(t)
    row.appendChild(li)
  })

  section.classList.add('demo-on')
  // built when it comes near the window, not while the page is loading
  if ('IntersectionObserver' in window) {
    var io = new IntersectionObserver(function (entries) {
      if (!entries.some(function (e) { return e.isIntersecting })) return
      io.disconnect()
      paint()
    }, { rootMargin: '150% 0px' })
    io.observe(section)
  } else {
    paint()
  }
})()
