const { invoke } = window.__TAURI__.core
const $ = (id) => document.getElementById(id)
const views = ['connecting', 'setup', 'unreachable']

const show = (view) => views.forEach((v) => ($(v).hidden = v !== view))
let target = ''

function setup(error = '') {
  show('setup')
  $('url').value = target
  $('error').textContent = error
  $('error').hidden = !error
  $('url').focus()
  $('url').select()
}

async function connect(url, force = false) {
  target = url
  show('connecting')
  try {
    await invoke('connect', { url, force })
  } catch (e) {
    if (e?.kind !== 'unreachable') return setup(e?.message ?? String(e))
    $('host').textContent = e.host
    show('unreachable')
    $('retry').focus()
  }
}

$('setup').addEventListener('submit', (e) => {
  e.preventDefault()
  connect($('url').value)
})
$('retry').addEventListener('click', () => connect(target))
$('force').addEventListener('click', () => connect(target, true))
$('change').addEventListener('click', () => setup())
$('forget').addEventListener('click', async () => {
  try {
    await invoke('forget_server')
  } catch (e) {
    return setup(String(e))
  }
  target = ''
  $('forget').hidden = true
  setup()
})

const saved = await invoke('get_server')
$('forget').hidden = !saved
target = saved ?? ''
if (saved && !new URLSearchParams(location.search).has('change')) connect(saved)
else setup()
