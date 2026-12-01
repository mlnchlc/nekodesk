// Runs before the scripts of every page in the window. Pages without permission are refused by
// the app and get the browser's own clipboard.
;(() => {
  const invoke = window.__TAURI_INTERNALS__?.invoke
  if (!invoke) return

  const own = navigator.clipboard
  const read = own?.readText?.bind(own)
  const write = own?.writeText?.bind(own)
  const orElse = (fallback) => (err) => {
    if (fallback) return fallback()
    throw new DOMException(String(err), 'NotAllowedError')
  }

  // plain-http pages have no navigator.clipboard at all
  if (!own) Object.defineProperty(navigator, 'clipboard', { value: {}, configurable: true })
  const define = (name, value) =>
    Object.defineProperty(navigator.clipboard, name, { value, configurable: true, writable: true })

  define('readText', () => invoke('clipboard_read').catch(orElse(read)))
  define('writeText', (text) =>
    invoke('clipboard_write', { text: String(text) }).catch(orElse(write && (() => write(text)))),
  )
})()
