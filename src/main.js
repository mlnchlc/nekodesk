const { invoke } = window.__TAURI__.core
const $ = (id) => document.getElementById(id)
const views = ['connecting', 'servers', 'edit', 'unreachable']
const show = (view) => views.forEach((v) => ($(v).hidden = v !== view))
const message = (e) => e?.message ?? String(e)
const hostOf = (url) => new URL(url).host
const RETRY_EVERY = 10_000
const STATUS_EVERY = 15_000

let list = { servers: [], current: null }
let editing = null // the server being edited; null when adding
let target = null // the address being opened
let retryTimer = 0

const refresh = async () => (list = await invoke('list_servers'))

function setError(id, text = '') {
  $(id).textContent = text
  $(id).hidden = !text
}

function showServers(error = '') {
  const ul = $('list')
  ul.replaceChildren()
  for (const s of list.servers) {
    const li = document.createElement('li')
    const info = document.createElement('div')
    const title = document.createElement('strong')
    title.textContent = s.label
    const sub = document.createElement('span')
    const login = s.username ? ` · ${s.username}${s.has_password ? ', password in Keychain' : ''}` : ''
    sub.textContent = s.url.replace(/^https?:\/\//, '') + login
    const reach = document.createElement('span')
    reach.className = 'reach'
    reach.dataset.url = s.url
    reach.textContent = 'Not reachable'
    reach.hidden = s.reachable !== false
    info.append(title, sub, reach)
    const open = document.createElement('button')
    open.type = 'button'
    open.textContent = 'Open'
    open.className = s.url === list.current ? 'primary' : ''
    open.addEventListener('click', () => connect(s.url))
    const edit = document.createElement('button')
    edit.type = 'button'
    edit.textContent = 'Edit'
    edit.addEventListener('click', () => showEdit(s))
    li.append(info, open, edit)
    ul.append(li)
  }
  setError('list-error', error)
  show('servers')
  ul.querySelector('button.primary, button')?.focus()
}

function showEdit(server = null, error = '') {
  editing = server
  $('edit-title').textContent = server ? `Edit ${server.label}` : 'Add a server'
  $('url').value = server?.url ?? ''
  $('name').value = server?.name ?? ''
  $('username').value = server?.username ?? ''
  $('password').value = ''
  $('password').placeholder = server?.has_password ? 'Saved; type to replace' : ''
  $('forget').checked = false
  $('forget-row').hidden = !server?.has_password
  $('cancel').hidden = !list.servers.length
  $('remove').hidden = !server
  $('remove').textContent = 'Remove'
  setError('error', error)
  show('edit')
  $('url').focus()
}

async function connect(url, force = false) {
  target = url
  show('connecting')
  try {
    await invoke('connect', { url, force })
  } catch (e) {
    if (e?.kind === 'unreachable') return unreachable(e.host)
    showServers(message(e))
  }
}

function unreachable(host) {
  $('host').textContent = host
  show('unreachable')
  $('retry').focus()
  clearInterval(retryTimer)
  retryTimer = setInterval(retryQuietly, RETRY_EVERY)
}

// in the background: the window moves on once the server answers
async function retryQuietly() {
  if ($('unreachable').hidden) return clearInterval(retryTimer)
  try {
    await invoke('connect', { url: target, force: false })
  } catch (e) {
    if (e?.kind !== 'unreachable') clearInterval(retryTimer)
  }
}

window.addEventListener('online', () => $('unreachable').hidden || retryQuietly())

// what the app found when it last checked the servers
setInterval(async () => {
  if ($('servers').hidden) return
  try {
    await refresh()
  } catch {
    return
  }
  for (const el of document.querySelectorAll('.reach')) {
    el.hidden = list.servers.find((s) => s.url === el.dataset.url)?.reachable !== false
  }
}, STATUS_EVERY)

$('edit').addEventListener('submit', async (e) => {
  e.preventDefault()
  let url
  try {
    url = await invoke('save_server', {
      original: editing?.url ?? null,
      url: $('url').value,
      name: $('name').value,
      username: $('username').value,
      password: $('password').value || null,
      forgetPassword: $('forget').checked,
    })
  } catch (err) {
    return setError('error', message(err))
  }
  await refresh()
  connect(url)
})

$('cancel').addEventListener('click', () => showServers())
$('add').addEventListener('click', () => showEdit())
$('retry').addEventListener('click', () => connect(target))
$('force').addEventListener('click', () => connect(target, true))
$('all').addEventListener('click', async () => showServers(await refresh().then(() => '', message)))

// a second click confirms, so that one slip cannot remove a server and its saved password
$('remove').addEventListener('click', async () => {
  if ($('remove').textContent === 'Remove') return ($('remove').textContent = 'Click again to remove')
  try {
    await invoke('remove_server', { url: editing.url })
  } catch (e) {
    return setError('error', message(e))
  }
  await refresh()
  list.servers.length ? showServers() : showEdit()
})

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !$('edit').hidden && list.servers.length) showServers()
})

const query = new URLSearchParams(location.search)
await refresh()
const current = list.servers.find((s) => s.url === list.current)
if (query.has('add') || !list.servers.length) showEdit()
else if (query.has('change') || !current) showServers()
else if (query.has('unreachable')) {
  target = current.url
  unreachable(hostOf(current.url))
} else connect(current.url)
