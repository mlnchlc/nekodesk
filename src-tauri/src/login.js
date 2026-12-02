// Runs before neko's scripts. When neko finds it is not logged in (its /api/whoami answers 401)
// and the app holds a saved login for this server, it logs in with neko's own /api/login and
// reloads, so that neko picks up the new session. The app hands out the login only to the
// current server's origin.
;(() => {
  const invoke = window.__TAURI_INTERNALS__?.invoke
  const native = window.fetch
  if (!invoke || !native || window !== window.top) return

  // at most one automatic attempt a minute, so that a wrong password cannot loop
  const KEY = 'nekodesk_login'
  const WAIT = 60_000
  let tried = false

  const whoami = (input) => {
    const raw = typeof input === 'string' || input instanceof URL ? String(input) : input?.url
    if (!raw) return null
    const url = new URL(raw, location.href)
    return url.origin === location.origin && url.pathname.endsWith('/api/whoami') ? url : null
  }

  async function login(check) {
    if (tried) return
    tried = true
    if (Date.now() - (Number(sessionStorage.getItem(KEY)) || 0) < WAIT) return
    const saved = await invoke('saved_login').catch(() => null)
    if (!saved) return
    sessionStorage.setItem(KEY, String(Date.now()))
    const url = new URL(check.pathname.replace(/\/whoami$/, '/login'), check)
    const res = await native(url, {
      method: 'POST',
      credentials: 'include',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ username: saved.username, password: saved.password }),
    }).catch(() => null)
    if (!res?.ok) return
    // servers that use cookies have set one; the others send a token that neko keeps here
    const { token } = await res.json().catch(() => ({}))
    if (token) localStorage.setItem('neko_session', token)
    location.reload()
  }

  window.fetch = function (input) {
    const answer = native.apply(this, arguments)
    try {
      const check = whoami(input)
      if (check) answer.then((res) => res.status === 401 && login(check), () => {})
    } catch {}
    return answer
  }
})()
