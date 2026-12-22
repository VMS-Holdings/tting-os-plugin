// The one screen: the tabs over the sections, the first tab, and the app's messages.
const app = (() => {
  const { t } = scope('shell')
  const S = { tab: 'todo', today: false, active: true, q: '', asking: '', asked: '' }
  const TABS = ['todo', 'now', 'voc', 'agents', 'why', 'act', 'doc', 'data']
  const SHOWS = { todo: ['cx'], now: ['board', 'alert', 'docs', 'cx'], voc: ['cx'], agents: ['cx'], why: ['board'], act: ['alert', 'assist', 'docs', 'cx'], doc: ['docs'], data: ['data', 'cx'] }
  const shows = (section) => S.today ? section === 'board' : SHOWS[S.tab].includes(section)

  // ---------- drawing ----------
  let composing = false, waitingDraw = false
  /** Redraws when `section` is on the screen. A half-typed Korean or Japanese syllable is never interrupted. */
  function render(section) {
    if (composing) { waitingDraw = true; return }
    if (section && !shows(section)) return
    draw()
  }
  document.addEventListener('compositionstart', () => { composing = true })
  document.addEventListener('compositionend', () => {
    composing = false
    setTimeout(() => { if (waitingDraw && !composing) { waitingDraw = false; draw() } })
  })

  function focusMark(root) {
    const el = document.activeElement
    if (!el || !root.contains(el) || el === root) return null
    const path = []
    for (let n = el; n !== root; n = n.parentElement) path.unshift([...n.parentElement.children].indexOf(n))
    return { k: el.dataset.k, path, tag: el.tagName, start: el.selectionStart, end: el.selectionEnd }
  }
  function focusBack(root, mark) {
    const el = (mark.k && root.querySelector(`[data-k="${CSS.escape(mark.k)}"]`)) || mark.path.reduce((n, i) => n?.children[i], root)
    if (el?.tagName !== mark.tag) return
    el.focus({ preventScroll: true })
    if (mark.start != null) try { el.setSelectionRange(mark.start, mark.end) } catch {}
  }
  function focus(k) { byId('app').querySelector(`[data-k="${k}"]`)?.focus() }

  function bar(v) {
    const label = (k) => k === 'act' && alerts.S.fresh.length ? [t('tab_act'), count(alerts.S.fresh.length)] : k === 'todo' && cx.replies() ? [t('tab_todo'), count(cx.replies())] : t('tab_' + k)
    return h('div', { class: 'bar' },
      h('div', { class: 'tabs', role: 'tablist' }, TABS.map((k) => h('button', { type: 'button', role: 'tab', class: 'tab' + (S.tab === k ? ' on' : ''), 'aria-selected': String(S.tab === k), onclick: () => open(k) }, label(k)))),
      v.actions?.some(Boolean) ? h('div', { class: 'r' }, v.actions) : null)
  }
  function top(v) {
    const left = v.lead ?? (v.subs ? seg(v.sub, v.subs, (k) => open(S.tab, k)) : null)
    if (!left && !v.tools) return null
    return h('div', { class: 'toolbar' }, h('div', { class: 'row grow' }, left), v.tools ? h('div', { class: 'row wrap end' }, v.tools) : null)
  }
  function draw() {
    const root = byId('app')
    const mark = focusMark(root)
    const scroll = window.scrollY
    if (S.today) root.replaceChildren(h('main', {}, board.viewToday()))
    else {
      const v = { todo: cx.viewInbox, now: viewNow, voc: cx.viewVoc, agents: cx.viewAgents, why: board.viewWhy, act: () => alerts.S.rules && alerts.S.ov ? alerts.viewRulesTab() : assist.view(), doc: docs.view, data: data.view }[S.tab]()
      root.replaceChildren(...[bar(v), h('main', {}, top(v), v.body), v.over].flat(Infinity).filter(Boolean))
    }
    if (mark) focusBack(root, mark)
    requestAnimationFrame(() => { board.drawCharts(); window.scrollTo(0, scroll) })
  }

  // ---------- moving between tabs ----------
  const FIRST = { agents: 'people', why: 'analysis', act: 'alerts', doc: 'ask', data: 'connect' }
  const at = { ...FIRST }
  function open(tab, sub) {
    const moved = S.tab !== tab
    S.tab = tab
    if (sub) at[tab] = sub
    if (tab === 'act') alerts.S.rules = false
    if (moved) window.scrollTo(0, 0)
    if (tab === 'now') { board.S.tab = 'board'; board.S.explain = null }
    if (tab === 'why') board.open(at.why)
    if (tab === 'agents') cx.openAgents(at.agents)
    if (tab === 'act') assist.open(at.act)
    if (tab === 'doc') docs.open(at.doc)
    if (tab === 'data') data.open(at.data)
    draw()
    if (moved || tab === 'agents' || tab === 'data') load()
  }
  /** Reads what the open tab shows. */
  async function load() {
    if (S.today) return board.loadToday()
    if (S.tab === 'todo') await cx.refreshInbox()
    if (S.tab === 'now') await Promise.all([board.refresh(), alerts.refresh(), docs.refresh(), cx.refreshNow()])
    if (S.tab === 'voc') await Promise.all([board.S.ov ? null : board.refresh(), cx.refreshVoc()])
    if (S.tab === 'agents') await Promise.all([board.S.ov ? null : board.refresh(), cx.refreshAgents()])
    if (S.tab === 'why') await board.refresh()
    if (S.tab === 'act') { await Promise.all([alerts.refresh(), docs.S.ov ? null : docs.refresh(), cx.refreshTasks()]); await assist.refresh() }
    if (S.tab === 'doc') await docs.refresh()
    if (S.tab === 'data') await Promise.all([data.refresh(), ['connect', 'template'].includes(at.data) ? cx.refreshData(at.data) : null])
  }

  // ---------- the first tab ----------
  const hasMetrics = () => !!board.S.ov?.metrics.length
  const hasDocs = () => !!docs.S.ov?.scopes.length
  async function ask(e) {
    e.preventDefault()
    const q = S.q.trim()
    if (!q || S.asking) return
    S.asking = q
    S.asked = ''
    board.S.ask = null
    draw()
    await Promise.all([hasMetrics() ? board.ask(q) : null, hasDocs() ? docs.ask(q) : null])
    S.asking = ''
    S.asked = q
    draw()
  }
  function viewAnswer() {
    const q = S.asking || S.asked
    if (!q) return null
    const metric = board.askView()
    const doc = !docs.S.asking && docs.S.answer?.question === q && docs.S.answer.found ? docs.answerBody(docs.S.answer) : null
    const failed = board.S.ask?.error
    return h('div', { class: 'card stack g12 mt12' },
      h('div', { class: 'between' }, h('span', { class: 'meta ellipsis' }, q), S.asking ? null : btn('ghost sm', t('close'), () => { S.asked = ''; S.q = ''; board.S.ask = null; draw() })),
      metric, doc,
      S.asking ? h('div', { class: 'row meta' }, dot('warn'), t('asking'))
        : metric || doc ? null
        : h('div', {}, h('div', { class: 'b' }, failed ? t('ask_failed') : t('ask_none')), h('div', { class: 'meta mt4' }, failed ? t('ask_failed_hint') : hasDocs() ? t('ask_none_hint') : t('ask_none_docs'))))
  }
  function viewToCheck() {
    const list = alerts.S.fresh
    if (!list.length) return null
    const show = (a, start) => { open('act', 'alerts'); assist.pick(a.id, start) }
    return [sec(t('to_check'), list.length, list.length > 4 ? btn('ghost sm', t('see_all'), () => open('act', 'alerts')) : null),
      h('div', { class: 'list' }, list.slice(0, 4).map((a) => h('div', { class: 'li' }, dot('danger', t('new_alert')),
        h('div', { class: 'grow' }, h('span', { class: 'b' }, a.title), ' ', h('span', { class: 'muted' }, alerts.watches(a.kind) ? a.text : a.summary[0] ?? '')),
        h('span', { class: 'meta num', style: 'flex:none' }, when(a.at, a.timezone)),
        alerts.watches(a.kind) ? btn('outline sm', t('see_actions'), () => show(a, true)) : btn('outline sm', t('see'), () => show(a, false)))))]
  }
  function viewNow() {
    if (!board.S.ov) return { body: loading() }
    if (board.S.edit) return { actions: board.boardActions(), body: board.viewBoard() }
    const canAsk = hasMetrics() || hasDocs()
    return {
      actions: board.boardActions(),
      lead: canAsk ? h('form', { class: 'row grow', onsubmit: ask }, input(S.q, (v) => { S.q = v }, { class: 'askbox', 'data-k': 'ask', placeholder: hasDocs() ? t('ask_both') : t('ask_metrics'), 'aria-label': t('ask_both') })) : null,
      tools: hasMetrics() || cx.S.ov?.tickets ? board.periodBar(() => { board.loadBoard(); cx.refreshNow() }) : null,
      body: [viewAnswer(), viewToCheck(), cx.viewNowTop(), hasMetrics() ? board.viewBoard() : board.noMetrics()],
      over: board.S.explain ? board.viewExplain() : null,
    }
  }

  // ---------- the app's messages ----------
  function setTheme(m) {
    document.documentElement.dataset.theme = m.theme || 'light'
    if (!m.tokens_css) return
    const style = byId('tokens') || Object.assign(document.createElement('style'), { id: 'tokens' })
    style.textContent = m.tokens_css
    document.head.append(style)
  }
  /** `alert:<id>` opens that alert; a tab's name opens the tab. */
  function useRoute(route) {
    const tab = String((typeof route === 'object' ? route?.tab : new URLSearchParams(String(route || '').split('?')[1] || '').get('tab')) || '')
    if (tab.startsWith('alert:')) { open('act', 'alerts'); assist.pick(tab.slice(6)); return true }
    if (TABS.includes(tab)) { open(tab); return true }
    return false
  }
  function takeFiles(items) {
    const table = (f) => /\.(csv|tsv|xlsx|xlsm|xls|ods)$/i.test(f.name)
    if (S.tab === 'data' || (S.tab !== 'doc' && table(items[0]))) {
      if (S.tab !== 'data') open('data', 'sources')
      data.useFile(items[0])
    } else docs.useFiles(items)
  }
  const typing = () => ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName)
  const sections = () => ({ todo: [cx], now: [board, docs, cx], voc: [cx], agents: [cx], why: [board], act: [alerts, assist, cx], doc: [docs], data: [data, cx] })[S.tab]
  const held = () => composing || typing() || cx.editing() || board.editing() || assist.editing() || docs.editing() || alerts.S.edit || data.S.drawer || data.S.adding || data.S.objEdit || data.S.mDraft && S.tab === 'data' || S.asking
  function refreshQuietly() { if (S.active && !held()) load() }

  window.addEventListener('message', (e) => {
    const m = e.data || {}
    if (m.kind === 'init') {
      lang = m.lang || 'en'
      messages = m.locale_messages || {}
      document.documentElement.lang = lang
      document.documentElement.dir = m.dir || 'ltr'
      document.title = raw('name')
      setTheme(m)
      S.today = !!m.view
      S.active = m.active !== false
      document.body.classList.toggle('today', S.today)
      byId('app').hidden = false
      if (S.today || !useRoute(m.route)) { draw(); load() }
    }
    if (m.kind === 'route') useRoute(m.route)
    if (m.kind === 'theme') { setTheme(m); requestAnimationFrame(board.redrawAll) }
    if (m.kind === 'result' || m.kind === 'confirm_result') settle(m)
    if (m.kind === 'files' && m.items?.length) takeFiles(m.items)
    if (m.kind === 'tick') refreshQuietly()
    if (m.kind === 'active') { S.active = m.active !== false; refreshQuietly() }
  })
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !composing && !S.today) for (const s of sections()) s.escape?.() })
  setInterval(() => {
    if (!S.active || composing || typing()) return
    if (S.tab === 'data' && data.busy()) data.refresh()
    if (S.tab === 'doc' && docs.busy()) docs.refresh()
  }, 2500)
  setInterval(refreshQuietly, 60000)

  return { render, open, shows, focus, tab: () => S.tab }
})()
post({ kind: 'ready' })
