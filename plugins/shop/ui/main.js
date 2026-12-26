// The app's messages and the keys.
function setTheme(m) {
  document.documentElement.dataset.theme = m.theme || 'light'
  if (!m.tokens_css) return
  const style = byId('tokens') || Object.assign(document.createElement('style'), { id: 'tokens' })
  style.textContent = m.tokens_css
  document.head.prepend(style)
}
/** `…?screen=orders&step=buy` opens that screen with those conditions. */
function useRoute(route) {
  const q = typeof route === 'object' && route ? route : Object.fromEntries(new URLSearchParams(String(route || '').split('?')[1] || ''))
  const { screen, ...set } = q
  if (!screen || !SCREENS[screen]) return false
  open(screen, Object.keys(set).length && !SCREENS[screen].under ? set : undefined)
  return true
}
const typing = () => ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName) && document.activeElement.type !== 'checkbox'
function refreshQuietly() { if (UI.active && M.base && !typing() && !HOLD.compose && !BUSY.size) load() }

addEventListener('message', (e) => {
  if (e.source !== parent) return
  const m = e.data || {}
  if (m.kind === 'init') {
    lang = m.lang || 'en'
    messages = m.locale_messages || {}
    document.documentElement.lang = lang
    document.documentElement.dir = m.dir || 'ltr'
    document.title = t('name')
    setTheme(m)
    UI.active = m.active !== false
    byId('app').hidden = false
    // The app says `init` again when the language changes: the screens stay as they are.
    const route = JSON.stringify(m.route ?? null), again = UI.route === route
    UI.route = route
    if (again || !useRoute(m.route)) { draw(); load() }
  }
  if (m.kind === 'route') useRoute(m.route)
  if (m.kind === 'theme') setTheme(m)
  if (m.kind === 'result' || m.kind === 'confirm_result') settle(m)
  if (m.kind === 'files' && m.items?.length) SCREENS[UI.cur].files ? SCREENS[UI.cur].files(m.items) : toast(t('common.no_drop'), 'info')
  if (m.kind === 'tick') refreshQuietly()
  if (m.kind === 'active') { UI.active = m.active !== false; refreshQuietly() }
})
addEventListener('keydown', (e) => {
  if (HOLD.compose || e.isComposing) return
  if (e.key === 'F2') { e.preventDefault(); document.querySelector('main [data-search]')?.click() }
  if (e.key !== 'Escape') return
  if (UI.pops.length) closePop()
  else if (UI.fx) { UI.fx = false; draw() }
})
addEventListener('click', (e) => { if (UI.fx && e.target.isConnected && !e.target.closest('.fxbox')) { UI.fx = false; draw() } })
setInterval(refreshQuietly, 60000)
post({ kind: 'ready' })
