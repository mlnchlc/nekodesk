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
//  - files: drop them from the Mac onto the remote screen, and list, save and upload the remote
//    browser's downloads through neko's file transfer
//  - tell the app who is in the room, and when something happens there that is worth a notification
// The app turns pausing, statistics and saving new downloads on with __nekodesk.set(); until then
// they do nothing. Of what the socket carries, only the session, control, screen, clipboard, chat and
// file messages are read. Nothing is sent to the remote desktop unless we have control: asking for
// it would notify whoever has it. Only Take Control in the app's Room menu asks.
;(() => {
  const PAUSE_AFTER = 10_000
  const LOST_AFTER = 90_000
  const RELOAD_MIN = 30_000
  const RELOAD_MAX = 300_000
  const RELOAD_KEY = 'nekodesk_reload'
  // after sleep or a network change
  const TICK = 5000
  const SLEPT = 20_000
  const QUICK_FOR = 120_000
  const QUICK_LOST = 5000
  const CONTROL_KEY = 'nekodesk_control'

  const settings = { pause: false, stats: false, fetch: false }
  let socket = null
  let socketUrl = null // neko's websocket address, which its API sits next to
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
    socketUrl = new URL(url, location.href)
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
      resetRoom()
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

  const WANTED =
    /"(system\/(init|admin)|control\/(host|request)|screen\/updated|clipboard\/updated|session\/(created|deleted|profile|state)|chat\/message|filetransfer\/update)"/

  function onMessage(data) {
    // most messages are neither, and are not parsed
    if (typeof data !== 'string' || !WANTED.test(data)) return
    let msg
    try {
      msg = JSON.parse(data)
    } catch {
      return
    }
    const p = msg.payload ?? {}
    if (msg.event === 'system/init') {
      me = p.session_id ?? null
      initRoom(p)
      setScreen(p.screen_size, screen.sizes)
      setHost(!!(me && p.control_host?.has_host && p.control_host.host_id === me))
      // only when nobody has control: asking while someone has it would notify them
      if (me && hadControl() && !p.control_host?.has_host && isOpen())
        socket.send(JSON.stringify({ event: 'control/request' }))
    } else if (msg.event === 'control/host') {
      hostChanged(p.has_host ? p.host_id : null)
      if (!me) return
      // got it: remember; let it go ourselves: forget. Taken by someone else: still wanted next time.
      if (p.has_host && p.host_id === me) store(CONTROL_KEY, '1')
      else if (!p.has_host && p.id === me) store(CONTROL_KEY, null)
      setHost(!!(p.has_host && p.host_id === me))
    } else if (msg.event === 'control/request') {
      // sent only to whoever has control
      if (host && p.id !== me) event('control-request', nameOf(p.id))
    } else if (msg.event.startsWith('session/')) {
      sessionChanged(msg.event, p)
    } else if (msg.event === 'chat/message') {
      if (p.id !== me && typeof p.content?.text === 'string') event('chat', nameOf(p.id), p.content.text)
    } else if (msg.event === 'filetransfer/update') {
      setFiles(p)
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
      const report = {
        ...screen,
        area: area(),
        host,
        muted: isMuted(),
        top: topColor(),
        top_note: topNote,
        people: peopleList(),
        files: filesReport(),
      }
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

  // everything at a point, top first; or else the top one and its parents
  function stackAt(x, y) {
    const all = document.elementsFromPoint?.(x, y)
    if (all?.length) return all
    const list = []
    for (let el = document.elementFromPoint(x, y); el; el = el.parentElement) list.push(el)
    return list
  }

  function backgroundAt(x, y) {
    for (const el of stackAt(x, y)) {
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

  // where in the page the remote picture is, without the letterbox around it
  function pictureRect(video) {
    const r = video.getBoundingClientRect()
    const { videoWidth: w, videoHeight: h } = video
    if (!(w > 0 && h > 0 && r.width > 0 && r.height > 0)) return null
    const fit = getComputedStyle(video).objectFit
    if (fit === 'fill') return { left: r.left, top: r.top, width: r.width, height: r.height }
    const scale = (fit === 'cover' ? Math.max : Math.min)(r.width / w, r.height / h)
    const width = w * scale
    const height = h * scale
    return { left: r.left + (r.width - width) / 2, top: r.top + (r.height - height) / 2, width, height }
  }

  // the largest video: the remote screen
  function mainVideo() {
    const size = (v) => {
      const r = v.getBoundingClientRect()
      return r.width * r.height
    }
    return [...document.querySelectorAll('video')].sort((a, b) => size(b) - size(a))[0] ?? null
  }

  const describe = (el) =>
    el ? (el.tagName ?? '?').toLowerCase() + (el.id ? '#' + el.id : '') + (typeof el.className === 'string' && el.className ? '.' + el.className.trim().split(/\s+/).join('.') : '') : 'nothing'
  const fmt = (r) => `${Math.round(r.left)},${Math.round(r.top)} ${Math.round(r.width)}×${Math.round(r.height)}`

  // whether the remote picture itself, not a bar or a letterbox, reaches the top of the page:
  // '' if it does, else why not
  function pictureAtTop(video, x) {
    const r = video.getBoundingClientRect()
    if (!(r.top <= 2 && r.left <= x && x <= r.right)) return `the video is at ${fmt(r)}, not at the top`
    const picture = pictureRect(video)
    if (!picture) return `the video has no picture yet (${video.videoWidth}×${video.videoHeight})`
    if (picture.top > 2) return `the picture starts ${Math.round(picture.top)} px down, letterboxed`
    // nothing of neko's own that can be seen lies over it, such as a menu bar; neko's see-through
    // layers for the mouse and keyboard do not count
    for (const el of stackAt(x, 1)) {
      if (el === video || el.contains?.(video)) return ''
      const bg = getComputedStyle(el).backgroundColor
      if (parseColor(bg)) return `${describe(el)} (${bg}) covers the picture`
    }
    return ''
  }

  let topNote = '' // how the colour was found, for the app's log

  function topColor() {
    let color = null
    const notes = []
    try {
      const x = window.innerWidth / 2
      const video = mainVideo()
      const why = video ? pictureAtTop(video, x) : 'there is no video'
      if (!why) {
        try {
          color = topOfVideo(video)
          // not the colour itself, which changes a little with every frame
          notes.push(color ? 'read the picture' : 'the picture gave nothing')
        } catch (e) {
          // a picture WebKit will not let us read: what is around it is the next best
          notes.push(`picture unreadable (${e?.name}: ${e?.message})`)
        }
      } else notes.push(why)
      if (!color) {
        color = backgroundAt(x, 1)
        const stack = stackAt(x, 1).slice(0, 4).map(describe).join(' > ')
        notes.push(`page background ${color ? `rgb(${color})` : 'see-through'} [${stack}]`)
      }
    } catch (e) {
      color = null
      notes.push(`failed (${e?.name}: ${e?.message})`)
    }
    topNote = notes.join('; ').slice(0, 500)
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
  // ms 0: until the next notice
  function notice(text, ms = 3000) {
    noticeEl?.remove()
    clearTimeout(noticeTimer)
    noticeEl = panel({ bottom: '24px', pointerEvents: 'none' })
    noticeEl.textContent = text
    if (!ms) return
    noticeTimer = setTimeout(() => {
      noticeEl?.remove()
      noticeEl = null
    }, ms)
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

  // ---- the room: who is here, and news for the app's notifications

  const people = new Map() // session id → { name, admin, connected, watching }
  let hostId = null
  let roomKnown = false // after system/init: from then on, comings and goings are news

  function resetRoom() {
    people.clear()
    hostId = null
    roomKnown = false
    files = lastFiles = null
  }

  const personFrom = (s, old = {}) => ({
    name: typeof s?.profile?.name === 'string' ? s.profile.name : old.name ?? '',
    admin: typeof s?.profile?.is_admin === 'boolean' ? s.profile.is_admin : !!old.admin,
    connected: typeof s?.state?.is_connected === 'boolean' ? s.state.is_connected : !!old.connected,
    watching: typeof s?.state?.is_watching === 'boolean' ? s.state.is_watching : !!old.watching,
  })

  const nameOf = (id) => people.get(id)?.name || 'Someone'

  function initRoom(p) {
    people.clear()
    for (const [id, s] of Object.entries(p.sessions ?? {})) if (s && typeof s === 'object') people.set(id, personFrom(s))
    hostId = p.control_host?.has_host ? p.control_host.host_id ?? null : null
    roomKnown = true
    // the file list may come first; what we may do with it depends on whether we are an admin
    if (lastFiles) setFiles(lastFiles)
  }

  // someone came or went, if it is someone else and news
  function arrived(id, before, after) {
    if (!roomKnown || id === me || before === after) return
    event(after ? 'joined' : 'left', nameOf(id))
  }

  function sessionChanged(name, p) {
    const id = p.id
    if (typeof id !== 'string') return
    const old = people.get(id)
    if (name === 'session/deleted') {
      if (old) arrived(id, old.connected, false)
      people.delete(id)
    } else if (name === 'session/created') {
      people.set(id, personFrom(p, old))
      arrived(id, !!old?.connected, people.get(id).connected)
    } else if (name === 'session/profile') {
      // the profile's fields, next to the id
      people.set(id, personFrom({ profile: p }, old))
    } else if (name === 'session/state') {
      people.set(id, personFrom({ state: p }, old))
      arrived(id, !!old?.connected, people.get(id).connected)
    } else return
    reportScreen()
  }

  function hostChanged(id) {
    const before = hostId
    hostId = id ?? null
    if (before && before === me && hostId && hostId !== me) event('control-taken', nameOf(hostId))
    reportScreen()
  }

  // connected people for the Room menu: us, whoever has control, then by name
  function peopleList() {
    const rank = (p) => (p.me ? 0 : p.host ? 1 : 2)
    return [...people.entries()]
      .filter(([id, p]) => p.connected || id === me)
      .map(([id, p]) => ({ name: p.name.slice(0, 200), me: id === me, host: id === hostId, watching: p.watching }))
      .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name))
      .slice(0, 30)
  }

  function event(kind, name, text = '') {
    invoke?.('page_event', { event: { kind, name: String(name).slice(0, 200), text: String(text).slice(0, 1000) } }).catch(
      () => {},
    )
  }

  function control(take) {
    if (!isOpen()) return false
    return take ? !host && send('control/request') : host && send('control/release')
  }

  // ---- files

  const PARTIAL = /\.(crdownload|part|download|tmp)$/i
  const SEEN_KEY = 'nekodesk_files'
  const MAX_FILES = 50
  const FETCH_STEP = 1000

  // neko's API address for `path`, next to its websocket, with the login token if the socket has one
  function api(path, params = {}) {
    if (!socketUrl) return null
    const u = new URL(socketUrl.href)
    u.protocol = u.protocol === 'wss:' ? 'https:' : u.protocol === 'ws:' ? 'http:' : u.protocol
    u.pathname = u.pathname.replace(/\/ws$/, '/' + path)
    const token = u.searchParams.get('token')
    u.search = u.hash = ''
    if (token) u.searchParams.set('token', token)
    for (const [k, v] of Object.entries(params)) u.searchParams.set(k, v)
    return u.href
  }

  let files = null // { download, upload, list } while the server shares its downloads with us
  let lastFiles = null // neko's last message about them
  let recent = [] // names that appeared while this page was open, newest first
  let fetchQueue = []
  let fetchTimer = 0

  const loadSeen = () => {
    try {
      const names = JSON.parse(sessionStorage.getItem(SEEN_KEY))
      return Array.isArray(names) ? new Set(names) : null
    } catch {
      return null
    }
  }
  const saveSeen = (names) => {
    try {
      sessionStorage.setItem(SEEN_KEY, JSON.stringify(names))
    } catch {}
  }

  function setFiles(p) {
    lastFiles = p
    if (!p || !p.enabled) {
      files = null
      return reportScreen()
    }
    const admin = !!people.get(me)?.admin
    const list = (Array.isArray(p.files) ? p.files : [])
      .filter((f) => f?.type === 'file' && typeof f.name === 'string' && f.name && !PARTIAL.test(f.name))
      .map((f) => ({ name: f.name, size: Math.max(0, Math.floor(+f.size || 0)) }))
    const names = list.map((f) => f.name)
    files = { download: !!(p.user_download || admin), upload: !!(p.user_upload || admin), list }
    recent = recent.filter((n) => names.includes(n))
    // the first list this tab sees is what was there already
    const seen = loadSeen()
    saveSeen(names)
    if (seen) for (const name of names.filter((n) => !seen.has(n))) newFile(name)
    reportScreen()
  }

  function newFile(name) {
    recent = [name, ...recent.filter((n) => n !== name)]
    if (!files?.download) return
    if (settings.fetch) {
      fetchQueue.push(name)
      if (!fetchTimer) fetchNext()
      return
    }
    notice(`${name} is ready in the remote Downloads`)
    event('remote-file', name)
  }

  function fetchNext() {
    const name = fetchQueue.shift()
    fetchTimer = name === undefined ? 0 : setTimeout(fetchNext, FETCH_STEP)
    if (name !== undefined) fetchFile(name)
  }

  // newest first, then as neko lists them
  function filesReport() {
    if (!files) return null
    const rank = (f) => {
      const i = recent.indexOf(f.name)
      return i < 0 ? recent.length : i
    }
    const list = [...files.list].sort((a, b) => rank(a) - rank(b)).slice(0, MAX_FILES)
    return { download: files.download, upload: files.upload, list }
  }

  // a download link in the page: the app saves it in the Mac's Downloads folder
  function fetchFile(name) {
    const href = files?.download && typeof name === 'string' && api('filetransfer', { filename: name })
    if (!href) {
      notice('This server does not let you save its downloads')
      return false
    }
    const a = document.createElement('a')
    a.href = href
    a.download = name
    a.style.display = 'none'
    document.body?.append(a)
    a.click()
    a.remove()
    return true
  }

  const count = (n) => (n === 1 ? '1 file' : `${n} files`)

  // the HTTP status, or 0 when there was no answer
  async function postFiles(path, list, fields = {}) {
    const url = api(path)
    if (!url) return 0
    const form = new FormData()
    for (const [k, v] of Object.entries(fields)) form.append(k, String(v))
    for (const file of list) form.append('files', file, file.name)
    try {
      return (await fetch(url, { method: 'POST', body: form, credentials: 'same-origin' })).status
    } catch {
      return 0
    }
  }

  function uploadFiles() {
    if (!files?.upload) {
      notice('This server does not take uploads')
      return false
    }
    const input = document.createElement('input')
    input.type = 'file'
    input.multiple = true
    input.addEventListener('change', async () => {
      const list = [...input.files]
      if (!list.length) return
      notice(`Uploading ${count(list.length)} to the remote Downloads…`, 0)
      const status = await postFiles('filetransfer', list)
      notice(
        status >= 200 && status < 300
          ? `Uploaded ${count(list.length)} to the remote Downloads`
          : status === 403
            ? 'This server does not let you upload'
            : 'Could not upload the files',
      )
    })
    input.click()
    return true
  }

  // a point in the page, in remote screen pixels; null outside the picture
  function remotePoint(x, y) {
    const video = mainVideo()
    const picture = video && pictureRect(video)
    if (!picture) return null
    const fx = (x - picture.left) / picture.width
    const fy = (y - picture.top) / picture.height
    if (!(fx >= 0 && fx <= 1 && fy >= 0 && fy <= 1)) return null
    const width = screen.current?.width || video.videoWidth
    const height = screen.current?.height || video.videoHeight
    return { x: Math.min(width - 1, Math.floor(fx * width)), y: Math.min(height - 1, Math.floor(fy * height)) }
  }

  // files from the Mac dropped on the remote screen land there, as if dropped on the remote
  // desktop; anywhere else in neko's page they are left to neko
  const fileDrag = (e) =>
    !!socket && [...(e.dataTransfer?.types ?? [])].includes('Files') && !!remotePoint(e.clientX, e.clientY)

  document.addEventListener(
    'dragover',
    (e) => {
      if (!fileDrag(e)) return
      e.preventDefault()
      e.stopPropagation()
      e.dataTransfer.dropEffect = 'copy'
    },
    true,
  )
  document.addEventListener(
    'drop',
    (e) => {
      if (!fileDrag(e)) return
      e.preventDefault()
      e.stopPropagation()
      dropFiles([...e.dataTransfer.files], remotePoint(e.clientX, e.clientY))
    },
    true,
  )

  async function dropFiles(list, at) {
    if (!list.length || !at) return false
    if (!host) {
      notice('Take control to drop files on the remote screen')
      return false
    }
    notice(`Dropping ${count(list.length)}…`, 0)
    const status = await postFiles('room/upload/drop', list, at)
    const ok = status >= 200 && status < 300
    notice(
      ok
        ? `Dropped ${count(list.length)} on the remote screen`
        : status === 403
          ? 'Only whoever has control can drop files'
          : status
            ? 'This server does not take dropped files'
            : 'Could not upload the files',
    )
    return ok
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
  let quickUntil = 0

  const lastReload = () => {
    try {
      return JSON.parse(sessionStorage.getItem(RELOAD_KEY)) ?? {}
    } catch {
      return {}
    }
  }

  // after the Mac sleeps or its network comes back, a lost connection is given up on sooner
  const quick = () => Date.now() < quickUntil

  async function recover() {
    const lost = () =>
      lived && !ended && lostAt && !isOpen() && Date.now() - lostAt >= (quick() ? QUICK_LOST : LOST_AFTER)
    if (checking || !lost()) return
    const { at = 0, wait = 0 } = lastReload()
    const since = Date.now() - at
    if (since < wait && !quick()) return
    checking = true
    try {
      // not while the server is down: the reload would end on an error page
      const res = await fetch(location.href, { cache: 'no-store', signal: AbortSignal.timeout(5000) })
      if (!res.ok || !lost()) return
      quickUntil = 0
      const next = since > 2 * RELOAD_MAX ? RELOAD_MIN : Math.min(Math.max(wait * 2, RELOAD_MIN), RELOAD_MAX)
      sessionStorage.setItem(RELOAD_KEY, JSON.stringify({ at: Date.now(), wait: next }))
      location.reload()
    } catch {
    } finally {
      checking = false
    }
  }

  function woke() {
    quickUntil = Date.now() + QUICK_FOR
    recover()
  }

  // timers stop while the Mac sleeps, so a long gap between ticks means it slept
  let tickAt = Date.now()
  setInterval(() => {
    const now = Date.now()
    const slept = now - tickAt > SLEPT
    tickAt = now
    if (slept) woke()
    else if (quick()) recover()
  }, TICK)

  setInterval(recover, 15_000)
  window.addEventListener('online', woke)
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
      set({ pause, stats, fetch }) {
        settings.pause = !!pause
        settings.fetch = !!fetch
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
      fetchFile,
      uploadFiles,
      control,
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
