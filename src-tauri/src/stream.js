// Runs before neko's scripts, like clipboard.js. It finds neko's websocket and peer connection as
// they are created, without changing how they work, in order to:
//  - stop the video, never the audio, while the window is out of sight
//  - show stream statistics
//  - reload the page when neko has given up reconnecting
//  - take control again after a login if you had it before, and nobody else has it now
//  - tell the app the remote screen sizes, for its Resolution menu, and set one when picked there
//  - drive the remote browser for the app's Browser menu: keys, opening links, copying its address
//    back, and links dragged onto the window
//  - mute and picture in picture
//  - tell the app the colour at the top of the page, which its title bar takes on
// The app turns the first two on with __nekodesk.set(); until then they do nothing. Of what the
// socket carries, only the session, control, screen and clipboard messages are read. Nothing is
// sent to the remote desktop unless we have control: asking for it would notify whoever has it.
;(() => {
  const PAUSE_AFTER = 10_000
  const LOST_AFTER = 90_000
  const RELOAD_MIN = 30_000
  const RELOAD_MAX = 300_000
  const RELOAD_KEY = 'nekodesk_reload'
  const CONTROL_KEY = 'nekodesk_control'

  const settings = { pause: false, stats: false }
  let socket = null
  let peer = null
  const peers = new Set() // not yet closed

  // the constructors stay themselves (instanceof, constants, subclasses); we only see new instances
  const watch = (name, seen) => {
    const Native = window[name]
    if (!Native) return
    const proxy = new Proxy(Native, {
      construct(target, args, newTarget) {
        const made = Reflect.construct(target, args, newTarget === proxy ? target : newTarget)
        try {
          seen(made, args)
        } catch {}
        return made
      },
    })
    window[name] = proxy
  }

  const isOpen = () => socket?.readyState === 1
  const isNeko = (url) => {
    const u = new URL(url, location.href)
    return u.host === location.host && u.pathname.endsWith('/api/ws')
  }

  watch('WebSocket', (ws, [url]) => {
    if (!isNeko(url)) return
    socket = ws
    ended = false
    // neko closes with 1000 only on purpose: disconnect, log out, kicked
    const close = ws.close
    ws.close = function (code) {
      if (code === 1000 && socket === ws) ended = true
      return close.apply(ws, arguments)
    }
    ws.addEventListener('open', () => {
      if (socket !== ws) return
      lived = true
      lostAt = 0
      updatePause()
      // a new session: whether it may see the list, and who has control, is said again
      screen.current = screen.sizes = null
      setHost(false)
    })
    ws.addEventListener('close', () => socket === ws && setHost(false))
    ws.addEventListener('close', () => {
      if (socket === ws && !ended) lostAt ||= Date.now()
    })
    ws.addEventListener('message', (e) => socket === ws && onMessage(e.data))
  })

  watch('RTCPeerConnection', (pc) => {
    peers.add(pc)
    pc.addEventListener('track', (e) => {
      if (e.track.kind === 'video') peer = pc
    })
    pc.addEventListener('connectionstatechange', () => {
      if (pc.connectionState === 'closed') peers.delete(pc)
      if (pc.connectionState !== 'connected') return
      // the server starts every new peer with the video on
      paused = false
      updatePause()
    })
  })

  // ---- video pause

  let paused = false // as far as the server knows
  let pauseTimer = 0
  let resumeTimers = []

  const inPip = () =>
    !!document.pictureInPictureElement ||
    [...document.querySelectorAll('video')].some((v) => v.webkitPresentationMode === 'picture-in-picture')

  const sendVideo = (disabled) => {
    if (!isOpen()) return false
    socket.send(JSON.stringify({ event: 'signal/video', payload: { disabled } }))
    return true
  }

  function updatePause() {
    const hide = settings.pause && document.hidden && !inPip()
    if (hide) {
      resumeTimers.forEach(clearTimeout)
      resumeTimers = []
      if (paused || pauseTimer) return
      pauseTimer = setTimeout(() => {
        pauseTimer = 0
        if (settings.pause && document.hidden && !inPip()) paused = sendVideo(true)
      }, PAUSE_AFTER)
      return
    }
    clearTimeout(pauseTimer)
    pauseTimer = 0
    // with no open socket it stays paused, and the next socket or peer gets here again
    if (!paused || !sendVideo(false)) return
    paused = false
    // said again in case the first was lost with a dying socket; the server ignores repeats
    resumeTimers = [1000, 3000].map((ms) => setTimeout(() => sendVideo(false), ms))
  }

  document.addEventListener('visibilitychange', updatePause)
  for (const ev of ['enterpictureinpicture', 'leavepictureinpicture', 'webkitpresentationmodechanged'])
    document.addEventListener(ev, updatePause, true)

  // ---- control

  let me = null // our session id

  const store = (key, value) => {
    try {
      value === null ? localStorage.removeItem(key) : localStorage.setItem(key, value)
    } catch {}
  }
  const hadControl = () => {
    try {
      return localStorage.getItem(CONTROL_KEY) === '1'
    } catch {
      return false
    }
  }

  function onMessage(data) {
    // most messages are neither, and are not parsed
    if (typeof data !== 'string' || !/"(system\/(init|admin)|control\/host|screen\/updated|clipboard\/updated)"/.test(data))
      return
    let msg
    try {
      msg = JSON.parse(data)
    } catch {
      return
    }
    const p = msg.payload ?? {}
    if (msg.event === 'system/init') {
      me = p.session_id ?? null
      setScreen(p.screen_size, screen.sizes)
      setHost(!!(me && p.control_host?.has_host && p.control_host.host_id === me))
      // only when nobody has control: asking while someone has it would notify them
      if (me && hadControl() && !p.control_host?.has_host && isOpen())
        socket.send(JSON.stringify({ event: 'control/request' }))
    } else if (msg.event === 'control/host' && me) {
      // got it: remember; let it go ourselves: forget. Taken by someone else: still wanted next time.
      if (p.has_host && p.host_id === me) store(CONTROL_KEY, '1')
      else if (!p.has_host && p.id === me) store(CONTROL_KEY, null)
      setHost(!!(p.has_host && p.host_id === me))
    } else if (msg.event === 'system/admin') {
      // sent to admins only
      setScreen(screen.current, Array.isArray(p.screen_sizes_list) ? p.screen_sizes_list : null)
    } else if (msg.event === 'screen/updated') {
      setScreen(p, screen.sizes)
    } else if (msg.event === 'clipboard/updated') {
      copied(p.text)
    }
  }

  // ---- resolution

  const invoke = window.__TAURI_INTERNALS__?.invoke
  const screen = { current: null, sizes: null }
  let reported = ''
  let reportTimer = 0

  const size = (s) =>
    s && typeof s === 'object' ? { width: s.width | 0, height: s.height | 0, rate: s.rate | 0 } : null

  function setScreen(current, sizes) {
    screen.current = size(current)
    screen.sizes = sizes && sizes.map(size).filter(Boolean)
    reportScreen()
  }

  // the space the picture gets: neko's video area, or the whole window
  function area() {
    const box = document.querySelector('.video-container') ?? document.querySelector('video')?.parentElement
    const r = box?.getBoundingClientRect()
    return r && r.width > 0 && r.height > 0
      ? { width: r.width, height: r.height }
      : { width: window.innerWidth, height: window.innerHeight }
  }

  // later, so that a burst of messages or resizes makes one report
  function reportScreen() {
    clearTimeout(reportTimer)
    reportTimer = setTimeout(() => {
      if (!invoke || !(me || screen.current)) return
      const report = { ...screen, area: area(), host, muted: isMuted(), top: topColor() }
      const json = JSON.stringify(report)
      if (json === reported) return
      reported = json
      invoke('page_state', { report }).catch(() => {})
    }, 250)
  }

  window.addEventListener('resize', reportScreen)
  document.addEventListener('fullscreenchange', reportScreen)

  // ---- title bar colour

  const TOP_EVERY = 2000
  // smaller changes are compression noise, not a new colour
  const TOP_NOISE = 6

  let lastTop = null
  let canvas = null

  // "rgb(1, 2, 3)", "rgba(1, 2, 3, 0.5)" or "color(srgb 0.1 0.2 0.3 / 0.5)"; null if mostly see-through
  function parseColor(text) {
    let m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:\s*[,/]\s*([\d.]+%?))?\s*\)$/.exec(text ?? '')
    let scale = 1
    if (!m) {
      m = /^color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+%?))?\s*\)$/.exec(text ?? '')
      scale = 255
    }
    if (!m) return null
    const alpha = m[4] === undefined ? 1 : m[4].endsWith('%') ? parseFloat(m[4]) / 100 : parseFloat(m[4])
    if (!(alpha >= 0.5)) return null
    return [m[1], m[2], m[3]].map((v) => Math.min(255, Math.max(0, Math.round(parseFloat(v) * scale))))
  }

  function backgroundAt(x, y) {
    for (let el = document.elementFromPoint(x, y); el; el = el.parentElement) {
      const color = parseColor(getComputedStyle(el).backgroundColor)
      if (color) return color
    }
    for (const el of [document.body, document.documentElement]) {
      const color = el && parseColor(getComputedStyle(el).backgroundColor)
      if (color) return color
    }
    return null
  }

  // the most common colour, so that a window button or a tab does not tint it
  function commonColor(data) {
    const buckets = new Map()
    for (let i = 0; i + 3 < data.length; i += 4) {
      const key = ((data[i] >> 3) << 10) | ((data[i + 1] >> 3) << 5) | (data[i + 2] >> 3)
      const b = buckets.get(key) ?? { n: 0, r: 0, g: 0, b: 0 }
      b.n++
      b.r += data[i]
      b.g += data[i + 1]
      b.b += data[i + 2]
      buckets.set(key, b)
    }
    let best = null
    for (const b of buckets.values()) if (!best || b.n > best.n) best = b
    return best && [best.r, best.g, best.b].map((v) => Math.round(v / best.n))
  }

  function topOfVideo(video) {
    canvas ??= document.createElement('canvas')
    canvas.width = 32
    canvas.height = 2
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    const rows = Math.max(1, Math.round(video.videoHeight / 540))
    ctx.drawImage(video, 0, 0, video.videoWidth, rows, 0, 0, 32, 2)
    return commonColor(ctx.getImageData(0, 0, 32, 2).data)
  }

  // whether the remote picture itself, not a bar or a letterbox, reaches the top of the page
  function pictureAtTop(video, x) {
    const r = video.getBoundingClientRect()
    if (!(video.videoWidth > 0 && r.width > 0 && r.top <= 2 && r.left <= x && x <= r.right)) return false
    let top = r.top
    if (!['fill', 'cover'].includes(getComputedStyle(video).objectFit)) {
      const scale = Math.min(r.width / video.videoWidth, r.height / video.videoHeight)
      top += (r.height - video.videoHeight * scale) / 2
    }
    if (top > 2) return false
    // nothing of neko's own above it, such as a menu bar: what is at the top is the picture, or
    // an overlay in the same box
    const hit = document.elementFromPoint(x, 1)
    const box = video.parentElement
    return !hit || hit === video || !!box?.contains?.(hit) || !!hit.contains?.(video)
  }

  function topColor() {
    let color = null
    try {
      const x = window.innerWidth / 2
      const videos = [...document.querySelectorAll('video')]
      const size = (v) => {
        const r = v.getBoundingClientRect()
        return r.width * r.height
      }
      const video = videos.sort((a, b) => size(b) - size(a))[0]
      color = video && pictureAtTop(video, x) ? topOfVideo(video) : backgroundAt(x, 1)
    } catch {
      // a canvas WebKit will not let us read, for one
      color = null
    }
    const near = color && lastTop && color.every((v, i) => Math.abs(v - lastTop[i]) <= TOP_NOISE)
    if (!near) lastTop = color
    return lastTop
  }

  setInterval(() => socket && !document.hidden && reportScreen(), TOP_EVERY)

  // ---- remote browser

  const OPEN_STEP = 150
  const NEW_TAB_WAIT = 300
  const KEEP_LINK = 60_000
  const COPY_WAIT = 2000
  const MAX_LINK = 8192

  const XK = { ctrl: 0xffe3, shift: 0xffe1, alt: 0xffe9, left: 0xff51, right: 0xff53, tab: 0xff09, enter: 0xff0d, esc: 0xff1b, f5: 0xffc2 }
  // letters and digits are their own keysyms
  const ch = (c) => c.charCodeAt(0)
  const ACTIONS = {
    back: [XK.alt, XK.left],
    forward: [XK.alt, XK.right],
    reload: [XK.f5],
    'new-tab': [XK.ctrl, ch('t')],
    'close-tab': [XK.ctrl, ch('w')],
    'reopen-tab': [XK.ctrl, XK.shift, ch('t')],
    'next-tab': [XK.ctrl, XK.tab],
    'previous-tab': [XK.ctrl, XK.shift, XK.tab],
    find: [XK.ctrl, ch('f')],
    'zoom-in': [XK.ctrl, ch('=')],
    'zoom-out': [XK.ctrl, ch('-')],
    'zoom-reset': [XK.ctrl, ch('0')],
  }

  let host = false // we have control
  let waiting = [] // links to open once we have control: { url, newTab, until }
  let busyUntil = 0 // links already being typed, which the next one waits for
  let copyWait = 0 // timer while waiting for the remote address

  function setHost(on) {
    if (host === on) return
    host = on
    reportScreen()
    if (!host) return
    const links = waiting.filter((link) => Date.now() < link.until)
    waiting = []
    for (const link of links) go(link.url, link.newTab)
  }

  const send = (event, payload) => {
    if (!isOpen()) return false
    socket.send(JSON.stringify(payload === undefined ? { event } : { event, payload }))
    return true
  }

  // pressed in order, let go in reverse, like a person would
  function keys(list) {
    if (!host || !isOpen()) return false
    for (const keysym of list) send('control/keydown', { keysym })
    for (const keysym of [...list].reverse()) send('control/keyup', { keysym })
    return true
  }

  const needControl = () => {
    if (host && isOpen()) return true
    notice('Take control in neko first')
    return false
  }

  const webAddress = (text) => {
    if (typeof text !== 'string') return null
    text = text.trim()
    if (!text || text.length > MAX_LINK) return null
    if (!/^[a-z][a-z0-9+.-]*:/i.test(text) && /^[^\s/]+\.[^\s]+$/.test(text)) text = 'https://' + text
    try {
      const u = new URL(text)
      return /^https?:$/.test(u.protocol) && u.hostname && !u.username && !u.password ? u.href : null
    } catch {
      return null
    }
  }

  // the address bar, the link through the remote clipboard, Enter; after any link before it
  function go(url, newTab) {
    const steps = []
    let at = Math.max(0, busyUntil - Date.now())
    if (newTab) {
      steps.push([at, () => keys([XK.ctrl, ch('t')])])
      at += NEW_TAB_WAIT
    }
    steps.push([at, () => keys([XK.ctrl, ch('l')])])
    steps.push([(at += OPEN_STEP), () => host && send('control/paste', { text: url })])
    steps.push([(at += OPEN_STEP), () => keys([XK.enter])])
    for (const [ms, step] of steps) setTimeout(step, ms)
    busyUntil = Date.now() + at + OPEN_STEP
  }

  function open(text, newTab = true) {
    const url = webAddress(text)
    if (!url) {
      notice('That is not a web address')
      return false
    }
    if (host && isOpen()) {
      go(url, newTab)
      return true
    }
    waiting = [...waiting.slice(-9), { url, newTab, until: Date.now() + KEEP_LINK }]
    notice('Take control in neko to open the link')
    return false
  }

  // Ctrl+L, Ctrl+C, Esc; neko sends the remote clipboard back to whoever has control
  function openOnMac() {
    if (!needControl()) return false
    clearTimeout(copyWait)
    copyWait = setTimeout(() => {
      copyWait = 0
      notice('Could not read the remote address')
    }, COPY_WAIT)
    keys([XK.ctrl, ch('l')])
    setTimeout(() => keys([XK.ctrl, ch('c')]), OPEN_STEP)
    setTimeout(() => keys([XK.esc]), 2 * OPEN_STEP)
    return true
  }

  function copied(text) {
    if (!copyWait) return
    clearTimeout(copyWait)
    copyWait = 0
    const url = webAddress(text)
    // the app hands new windows to the default browser
    if (url) window.open(url, '_blank')
    else notice('The remote page has no web address')
  }

  // links dragged from other apps; files stay with neko
  const linkDrag = (e) => {
    const types = [...(e.dataTransfer?.types ?? [])]
    return !!socket && types.includes('text/uri-list') && !types.includes('Files')
  }
  document.addEventListener(
    'dragover',
    (e) => {
      if (!linkDrag(e)) return
      e.preventDefault()
      e.stopPropagation()
      e.dataTransfer.dropEffect = 'copy'
    },
    true,
  )
  document.addEventListener(
    'drop',
    (e) => {
      if (!linkDrag(e)) return
      e.preventDefault()
      e.stopPropagation()
      const lines = e.dataTransfer.getData('text/uri-list').split(/\r?\n/)
      open(lines.find((l) => l && !l.startsWith('#')), true)
    },
    true,
  )

  // ---- in-page notices and the address box

  const panel = (extra) => {
    const el = document.createElement('div')
    Object.assign(
      el.style,
      {
        position: 'fixed',
        left: '50%',
        transform: 'translateX(-50%)',
        zIndex: '2147483647',
        padding: '8px 12px',
        borderRadius: '8px',
        background: 'rgba(0, 0, 0, 0.8)',
        color: '#fff',
        font: '13px/1.4 -apple-system, system-ui, sans-serif',
      },
      extra,
    )
    ;(document.fullscreenElement ?? document.body)?.append(el)
    return el
  }

  let noticeEl = null
  let noticeTimer = 0
  function notice(text) {
    noticeEl?.remove()
    clearTimeout(noticeTimer)
    noticeEl = panel({ bottom: '24px', pointerEvents: 'none' })
    noticeEl.textContent = text
    noticeTimer = setTimeout(() => {
      noticeEl?.remove()
      noticeEl = null
    }, 3000)
  }

  let addressEl = null
  async function address() {
    if (addressEl) return addressEl.querySelector('input')?.focus()
    const box = (addressEl = panel({ top: '20%', width: 'min(560px, 80vw)', padding: '10px' }))
    const input = document.createElement('input')
    input.type = 'url'
    input.placeholder = 'Address to open in a new remote tab'
    Object.assign(input.style, {
      width: '100%',
      boxSizing: 'border-box',
      padding: '8px 10px',
      border: '0',
      borderRadius: '6px',
      font: '15px -apple-system, system-ui, sans-serif',
    })
    box.append(input)
    const close = () => {
      box.remove()
      if (addressEl === box) addressEl = null
    }
    // keys typed here are not for the remote desktop
    for (const ev of ['keydown', 'keyup', 'keypress', 'paste', 'copy', 'cut'])
      box.addEventListener(ev, (e) => e.stopPropagation())
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') close()
      if (e.key !== 'Enter') return
      if (webAddress(input.value)) close()
      open(input.value, true)
    })
    input.addEventListener('blur', () => setTimeout(close, 0))
    input.focus()
    try {
      const text = await navigator.clipboard.readText()
      if (!input.value && webAddress(text)) {
        input.value = text.trim()
        input.select()
      }
    } catch {}
  }

  // ---- sound and picture in picture

  const media = () => [...document.querySelectorAll('video, audio')]
  const isMuted = () => {
    const all = media()
    return all.length > 0 && all.every((m) => m.muted)
  }
  // also when neko's own volume control is used
  document.addEventListener('volumechange', reportScreen, true)

  function pip() {
    const video = media().find((m) => m.tagName === 'VIDEO')
    try {
      if (video?.webkitSupportsPresentationMode?.('picture-in-picture')) {
        const on = video.webkitPresentationMode === 'picture-in-picture'
        video.webkitSetPresentationMode(on ? 'inline' : 'picture-in-picture')
        return true
      }
    } catch {}
    notice("Use neko's picture-in-picture button")
    return false
  }

  // ---- recovery

  let lived = false // this page has been connected
  let ended = false // the connection was closed on purpose
  let lostAt = 0
  let checking = false

  const lastReload = () => {
    try {
      return JSON.parse(sessionStorage.getItem(RELOAD_KEY)) ?? {}
    } catch {
      return {}
    }
  }

  async function recover() {
    const lost = () => lived && !ended && lostAt && !isOpen() && Date.now() - lostAt >= LOST_AFTER
    if (checking || !lost()) return
    const { at = 0, wait = 0 } = lastReload()
    const since = Date.now() - at
    if (since < wait) return
    checking = true
    try {
      // not while the server is down: the reload would end on an error page
      const res = await fetch(location.href, { cache: 'no-store', signal: AbortSignal.timeout(5000) })
      if (!res.ok || !lost()) return
      const next = since > 2 * RELOAD_MAX ? RELOAD_MIN : Math.min(Math.max(wait * 2, RELOAD_MIN), RELOAD_MAX)
      sessionStorage.setItem(RELOAD_KEY, JSON.stringify({ at: Date.now(), wait: next }))
      location.reload()
    } catch {
    } finally {
      checking = false
    }
  }

  setInterval(recover, 15_000)
  window.addEventListener('online', recover)
  document.addEventListener('visibilitychange', () => document.hidden || recover())

  // ---- statistics

  let box = null
  let statsTimer = 0
  let before = null

  async function readStats() {
    if (!peer || peer.connectionState === 'closed') return 'No stream'
    const all = new Map()
    ;(await peer.getStats()).forEach((s) => all.set(s.id, s))
    const list = [...all.values()]
    const v = list.find((s) => s.type === 'inbound-rtp' && s.kind === 'video')
    if (!v) return 'No video'
    const pair = list.find((s) => s.type === 'candidate-pair' && s.nominated && s.state === 'succeeded')
    const b = before?.id === v.id ? before : null
    before = v

    const num = (x, unit, digits = 0) => (Number.isFinite(x) ? x.toFixed(digits) + unit : '–')
    const per = (a, n) => (b && v[n] > b[n] ? ((v[a] - b[a]) / (v[n] - b[n])) * 1000 : NaN)
    const secs = b ? (v.timestamp - b.timestamp) / 1000 : NaN
    const decoder = v.decoderImplementation ?? (v.powerEfficientDecoder === true ? 'hardware' : undefined)
    return [
      ['Codec', all.get(v.codecId)?.mimeType?.replace('video/', '') ?? '–'],
      ['Decoder', decoder ?? '–'],
      ['Size', v.frameWidth ? `${v.frameWidth}×${v.frameHeight}` : '–'],
      ['Frames/s', num(b ? (v.framesDecoded - b.framesDecoded) / secs : NaN, '')],
      ['Bitrate', num(b ? ((v.bytesReceived - b.bytesReceived) * 8) / secs / 1e6 : NaN, ' Mbit/s', 1)],
      ['Round trip', num(pair?.currentRoundTripTime * 1000, ' ms')],
      ['Jitter buffer', num(per('jitterBufferDelay', 'jitterBufferEmittedCount'), ' ms')],
      ['Decode', num(per('totalDecodeTime', 'framesDecoded'), ' ms', 1)],
      ['Dropped', num(v.framesDropped, '')],
      ['Freezes', num(v.freezeCount, '')],
      ['Lost packets', num(v.packetsLost, '')],
    ]
      .map(([k, x]) => k.padEnd(14) + x)
      .join('\n')
  }

  async function drawStats() {
    const text = await readStats().catch(() => 'Statistics unavailable')
    if (!box) return
    box.textContent = text
    // only what is inside the fullscreen element shows in fullscreen
    const parent = document.fullscreenElement ?? document.body
    if (parent && box.parentNode !== parent) parent.append(box)
  }

  function updateStats() {
    clearInterval(statsTimer)
    box?.remove()
    box = before = null
    if (!settings.stats) return
    box = document.createElement('pre')
    Object.assign(box.style, {
      position: 'fixed',
      top: '8px',
      left: '8px',
      zIndex: '2147483647',
      margin: '0',
      padding: '8px 10px',
      borderRadius: '6px',
      background: 'rgba(0, 0, 0, 0.75)',
      color: '#fff',
      font: '12px/1.45 ui-monospace, Menlo, monospace',
      pointerEvents: 'none',
    })
    statsTimer = setInterval(drawStats, 1000)
    drawStats()
  }

  Object.defineProperty(window, '__nekodesk', {
    value: Object.freeze({
      set({ pause, stats }) {
        settings.pause = !!pause
        updatePause()
        if (settings.stats === !!stats) return
        settings.stats = !!stats
        updateStats()
      },
      action(name) {
        return Object.hasOwn(ACTIONS, name) && needControl() && keys(ACTIONS[name])
      },
      open,
      address,
      openOnMac,
      mute(on) {
        for (const m of media()) m.muted = !!on
        reportScreen()
        return isMuted()
      },
      pip,
      screen(width, height, rate) {
        if (!isOpen()) return false
        socket.send(JSON.stringify({ event: 'screen/set', payload: { width, height, rate } }))
        return true
      },
      // The app is quitting: close cleanly, so that the server stops streaming and frees control
      // at once, instead of waiting a few seconds for a client that might come back.
      quit() {
        for (const pc of peers) {
          try {
            pc.close()
          } catch {}
        }
        peers.clear()
        if (socket && socket.readyState < 2) {
          ended = true
          try {
            socket.close(1000, 'quit')
          } catch {}
        }
        return true
      },
    }),
  })
})()
