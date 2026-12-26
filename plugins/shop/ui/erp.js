// The frame of a shop's management program: header, menus, open screens, and the parts screens are made of.
const SCREENS = {}
const MENU = [
  ['collect', [['collect', ['finds', 'sources']], ['add', ['new', 'bulk']]]],
  ['pool', [['goods', ['products', 'stock']], ['suppliers', ['suppliers']]]],
  ['sell', [['listings', ['listings']], ['orders', ['orders', 'buys']], ['ship', ['invoices', 'ways', 'rules']]]],
  ['buyers', [['buyers', ['buyers', 'same']]]],
  ['inquiries', [['inquiries', ['asks', 'inlets']]]],
  ['base', [['channels', ['channels']], ['price', ['fx', 'pricing']], ['manage', ['auto', 'keep']]]],
]
const UI = { cur: 'home', tabs: [], tree: null, shut: new Set(), pops: [], fx: false, quick: { k: 'no', q: '' }, since: '', active: true }
const ST = {}
const st = (id, make = () => ({})) => ST[id] ??= make()
const placeOf = (id) => { for (const [part, groups] of MENU) for (const [group, ids] of groups) if (ids.includes(id)) return { part, group } }
const nameOf = (id) => t('nav.' + id)
const badgeOf = (id) => M.counts?.[{ finds: 'finds', stock: 'stock', listings: 'listings', orders: 'orders', buys: 'buys', invoices: 'invoices', same: 'same', asks: 'asks' }[id]] ?? 0
const needs = () => [...new Set([...(SCREENS[UI.cur].needs ?? []), ...UI.pops.flatMap((p) => p.needs ?? [])])]
const favs = () => (Array.isArray(M.fav) ? M.fav : ['orders', 'buys', 'asks']).filter((id) => SCREENS[id])

function open(id, set) {
  UI.fx = false
  UI.pops = []
  if (id !== 'home' && !UI.tabs.includes(id)) UI.tabs.push(id)
  UI.cur = id
  if (set) SCREENS[id].preset?.(set)
  if (innerWidth <= 900) UI.tree = null
  draw()
  load()
}
function closeTab(id) {
  const i = UI.tabs.indexOf(id)
  UI.tabs.splice(i, 1)
  delete ST[id]
  if (UI.cur !== id) return draw()
  open(UI.tabs[i] ?? UI.tabs[i - 1] ?? 'home')
}
function popup(title, view, { w = 560, foot, needs: also, onclose } = {}) {
  UI.pops.push({ title, view, w, foot, needs: also, onclose })
  draw()
  const first = [...document.querySelectorAll('.popbody')].at(-1)?.querySelector('input:not([type=checkbox]):not([type=radio]):not([type=date]), select, textarea')
  first?.focus()
  if (also?.some((n) => !L[n])) load()
}
function closePop(tell = true) {
  const p = UI.pops.pop()
  draw()
  if (tell) p?.onclose?.()
}

// ---------- a screen of rows ----------
const RANGES = () => [['today', () => [M.today, M.today]], ['yesterday', () => [shift(-1), shift(-1)]], ['week', () => [shift(-6), M.today]], ['month', () => [monthStart(), M.today]], ['last_month', () => [monthStart(1), shift(-1, monthStart())]], ['months3', () => [shift(-91), M.today]]]
const dateText = (v) => { const n = v.replace(/\D/g, '').slice(0, 8); return [n.slice(0, 4), n.slice(4, 6), n.slice(6)].filter(Boolean).join('-') }
/** The calendar is a real date input laid over the picture: the frame may not call showPicker. */
function dateBox(value, set, label, go) {
  const put = (v) => { text.value = v; set(v.length === 10 ? v : '') }
  const text = input(value, (v) => put(dateText(v)), { class: 'date', inputmode: 'numeric', placeholder: t('grid.date_form'), 'aria-label': label, onkeydown: (e) => e.key === 'Enter' && go() })
  return h('span', { class: 'datebox' }, text, svg('calendar', 13), h('input', { type: 'date', value, tabindex: '-1', 'aria-label': t('grid.calendar', { name: label }), onchange: (e) => put(e.target.value) }))
}
const gridInit = (sp) => ({ day: sp.dates?.[0][0], from: '', to: '', fk: sp.find?.[0][0], q: '', step: '', ...sp.init })
function gridState(id, sp) {
  const s = st(id)
  if (!s.f) Object.assign(s, { f: { ...gridInit(sp), ...s.pre }, sel: new Set(), page: 1, size: s.size ?? 25, fold: s.fold ?? false, sort: sp.sorts?.[0][0], desc: sp.desc ?? true })
  s.a ??= { ...s.f }
  return s
}
/** Opens a screen from another one with these conditions and no others. */
const gridPreset = (id) => (set) => { const s = st(id); delete s.f; delete s.a; s.pre = set }
const flat = (v) => String(v ?? '').toLowerCase().replace(/\s/g, '')
function gridRows(sp, s) {
  const words = s.a.q ? s.a.q.split(',').map(flat).filter(Boolean) : []
  const read = sp.find?.find((x) => x[0] === s.a.fk)?.[2]
  return sp.rows.filter((r) => {
    if (sp.dates && (s.a.from || s.a.to)) { const d = String(r[s.a.day] ?? '').slice(0, 10); if (!d || (s.a.from && d < s.a.from) || (s.a.to && d > s.a.to)) return false }
    for (const c of [...(sp.picks ?? []), ...(sp.flags ?? [])]) if (s.a[c.k] && !c.test(r, s.a[c.k])) return false
    if (words.length && read) { const v = flat(read(r)); if (!words.some((w) => v.includes(w))) return false }
    return true
  })
}
/**
 * sp: rows · dates [[key, name]] · picks/flags {k, name, opts, test} · find [[key, name, read]] · steps {list, of, name} · sorts [[key, name, read]]
 * · tools(picked, clear) · right · sums(rows) · cols {h, cls, cell, apply} · tone(row) · init · none · empty · note · sheet [name, [[head, read]]]
 */
function grid(id, sp) {
  const s = gridState(id, sp)
  const set = (k) => (v) => { s.f[k] = v }
  const search = () => {
    s.a = { ...s.f, step: s.a.step }
    s.page = 1
    s.sel.clear()
    draw()
    sp.reach?.(s.a)
  }
  const base = gridRows(sp, s)
  let rows = sp.steps && s.a.step ? base.filter((r) => sp.steps.of(r) === s.a.step) : base
  const sort = sp.sorts?.find((x) => x[0] === s.sort)
  if (sort) rows = [...rows].sort((a, b) => { const x = sort[2](a) ?? '', y = sort[2](b) ?? ''; return (x < y ? -1 : x > y ? 1 : 0) * (s.desc ? -1 : 1) })
  const pages = Math.max(1, Math.ceil(rows.length / s.size))
  s.page = Math.min(s.page, pages)
  const page = rows.slice((s.page - 1) * s.size, s.page * s.size)
  const picked = rows.filter((r) => s.sel.has(r.id))
  const tools = sp.tools?.(picked, () => s.sel.clear())
  const pickable = !!tools
  const right = [sp.right, sp.sheet ? workBtn('export', [svg('download', 13), t('grid.excel')], () => saveRows(sp.sheet[0], sp.sheet[1], picked.length ? picked : rows), 'green') : null].flat().filter(Boolean)

  const cond = []
  if (sp.dates) cond.push([[t('grid.day'), [select(s.f.day, sp.dates, set('day'), { 'aria-label': t('grid.day_by') }),
    dateBox(s.f.from, set('from'), t('grid.from'), search), '~', dateBox(s.f.to, set('to'), t('grid.to'), search),
    h('span', { class: 'quick' }, RANGES().map(([n, f]) => btn(t('grid.range.' + n), () => { [s.f.from, s.f.to] = f(); search() })))]]])
  const sorts = sp.sorts && [t('grid.sort'), [select(s.sort, sp.sorts, (v) => { s.sort = v; draw() }, { 'aria-label': t('grid.sort_by') }),
    select(s.desc ? 'd' : 'a', [['d', t('grid.desc')], ['a', t('grid.asc')]], (v) => { s.desc = v === 'd'; draw() }, { 'aria-label': t('grid.direction') }),
    select(s.size, [10, 25, 50, 100].map((n) => [n, t('grid.lines', { n })]), (v) => { s.size = Number(v); s.page = 1; draw() }, { 'aria-label': t('grid.lines_by') })]]
  const picks = sp.picks && [t('grid.picks'), sp.picks.map((c) => select(s.f[c.k] ?? '', [['', c.name], ...c.opts], set(c.k), { 'aria-label': c.name }))]
  if (picks || sorts) cond.push([picks, sorts].filter(Boolean))
  if (sp.flags) cond.push(sp.flags.map((c) => [c.name, radios(`${id}-${c.k}`, s.f[c.k] ?? '', [['', t('grid.all')], ...c.opts], set(c.k), c.name)]))
  if (sp.find) cond.push([[t('grid.find'), [select(s.f.fk, sp.find, set('fk'), { 'aria-label': t('grid.find') }),
    input(s.f.q, set('q'), { class: 'q', 'data-k': id + '-q', 'aria-label': t('grid.word'), placeholder: t('grid.words'), onkeydown: (e) => e.key === 'Enter' && !e.isComposing && search() }),
    btn([svg('search', 13), t('grid.search')], search, 'accent', { 'data-search': true }),
    btn(t('grid.reset'), () => { s.f = gridInit(sp); s.a = { ...s.f }; s.sel.clear(); draw() })]]])
  const width = Math.max(1, ...cond.map((r) => r.length))
  s.cond = cond.length > 0

  return [
    cond.length && !s.fold ? condTable(cond, width) : null,
    sp.steps ? stepBar(sp.steps.name ?? t('grid.state'), [['', t('grid.all')], ...sp.steps.list], s.a.step, (v) => v ? base.filter((r) => sp.steps.of(r) === v).length : base.length, (v) => { s.a.step = v; s.page = 1; s.sel.clear(); draw() }) : null,
    tools || right.length ? h('div', { class: 'tools' }, h('div', { class: 'line' }, tools), h('div', { class: 'line end' }, right)) : null,
    sp.note ?? null,
    h('div', { class: 'sum' }, h('span', {}, t('grid.count') + ' ', h('b', {}, comma(rows.length))), picked.length ? h('span', {}, t('grid.picked') + ' ', h('b', {}, comma(picked.length))) : null,
      (sp.sums?.(picked.length ? picked : rows) ?? []).map(([k, v]) => h('span', {}, k, ' ', h('b', {}, v)))),
    h('div', { class: 'gridwrap', 'data-scroll': id }, h('table', { class: 'grid' },
      h('thead', {}, sp.cols.some((c) => c.apply) ? h('tr', { class: 'apply' }, h('td', { colspan: pickable ? 2 : 1 }, t('grid.apply')), sp.cols.map((c) => h('td', { class: c.cls ?? '' }, c.apply?.(picked) ?? null))) : null,
        h('tr', {}, h('th', { class: 'no' }, 'No.'), pickable ? h('th', { class: 'pickcell' }, h('input', { type: 'checkbox', 'aria-label': t('grid.pick_all'), checked: page.length > 0 && page.every((r) => s.sel.has(r.id)), onchange: (e) => { page.forEach((r) => e.target.checked ? s.sel.add(r.id) : s.sel.delete(r.id)); draw() } })) : null,
          sp.cols.map((c) => h('th', { class: c.cls ?? '', scope: 'col' }, [c.h].flat().map((x) => h('div', {}, x)))))),
      h('tbody', {}, page.length ? page.map((r, i) => h('tr', { class: [s.sel.has(r.id) && 'sel', sp.tone?.(r)].filter(Boolean).join(' ') }, h('td', { class: 'no' }, (s.page - 1) * s.size + i + 1),
        pickable ? h('td', { class: 'pickcell' }, h('input', { type: 'checkbox', 'aria-label': t('grid.pick_one', { n: i + 1 }), checked: s.sel.has(r.id), onchange: (e) => { e.target.checked ? s.sel.add(r.id) : s.sel.delete(r.id); draw() } })) : null,
        sp.cols.map((c) => h('td', { class: c.cls ?? '' }, c.cell(r)))))
        : h('tr', {}, h('td', { class: 'none', colspan: sp.cols.length + 2 }, sp.rows.length ? t('grid.none') : sp.empty ?? t('grid.none')))))),
    pages > 1 ? pager(s, pages) : null,
  ]
}
const condTable = (cond, width) => h('table', { class: 'cond' }, h('tbody', {}, cond.map((r) => h('tr', {}, r.map(([name, body], i) => [h('th', { scope: 'row' }, name), h('td', { colspan: i === r.length - 1 ? (width - r.length) * 2 + 1 : null }, h('div', { class: 'line' }, body))])))))
const stepBar = (label, list, now, count, go) => h('div', { class: 'steps', role: 'group', 'aria-label': label }, list.map(([v, name]) => h('button', { type: 'button', class: now === v ? 'on' : '', 'aria-pressed': String(now === v), onclick: () => go(v) }, name, h('b', {}, comma(count(v))))))
function pager(s, pages) {
  const first = Math.floor((s.page - 1) / 10) * 10 + 1
  const to = (n) => () => { s.page = n; draw() }
  return h('div', { class: 'pager' }, icoBtn('chevron-down', t('grid.prev'), to(s.page - 1), { disabled: s.page === 1, class: 'icon left' }),
    Array.from({ length: Math.min(10, pages - first + 1) }, (_, i) => first + i).map((n) => h('button', { type: 'button', class: s.page === n ? 'on' : '', 'aria-current': s.page === n ? 'page' : null, onclick: to(n) }, n)),
    icoBtn('chevron-down', t('grid.next'), to(s.page + 1), { disabled: s.page === pages, class: 'icon right' }))
}
/** Does nothing but say so when no row is picked. */
const need = (rows, go) => () => rows.length ? go(rows) : toast(t('grid.pick_first'), 'info')
const idsOf = (rows) => rows.map((r) => r.id)
async function saveRows(name, cols, rows) {
  if (!rows.length) return toast(t('grid.none'), 'info')
  keepFile(await act('export', () => call('base.export', { name, head: cols.map((c) => c[0]), rows: rows.map((r) => cols.map((c) => c[1](r) ?? '')) })))
}
async function keepFile(r) {
  try { for (const file of r?.files ?? [r?.file]) if (file) await saveFile(file) } catch (e) { toast(errorText(e), 'error') }
  return r
}

// ---------- a screen of fields ----------
/** rows: [[name, body, must]…], one or two in a row. */
const formTable = (rows, cls = '') => {
  const list = rows.filter(Boolean), width = Math.max(...list.map((r) => r.length))
  return h('table', { class: 'cond form ' + cls }, h('colgroup', {}, Array.from({ length: width }, () => [h('col', { class: 'name' }), h('col')])), h('tbody', {}, list.map((r) => h('tr', {}, r.map(([name, body, must], i) => [h('th', { scope: 'row' }, must ? h('i', { class: 'must', title: t('common.must') }, '*') : null, name), h('td', { colspan: i === r.length - 1 ? (width - r.length) * 2 + 1 : null }, h('div', { class: 'line' }, body))])))))
}
const section = (title, right, ...body) => h('section', { class: 'sect' }, h('div', { class: 'secthead' }, h('h2', {}, title), h('div', { class: 'line end' }, right)), body)
const hint = (...x) => h('div', { class: 'hint' }, x)
const infoTable = (rows) => h('table', { class: 'cond info' }, h('tbody', {}, rows.filter(Boolean).map((r) => h('tr', {}, r.filter(Boolean).map(([k, v]) => [h('th', { scope: 'row' }, k), h('td', {}, v)])))))
const plainTable = (heads, rows, cls = '', none = t('grid.none')) => h('div', { class: 'gridwrap' }, h('table', { class: 'grid ' + cls }, h('thead', {}, h('tr', {}, heads.map((x) => h('th', { scope: 'col' }, x)))), h('tbody', {}, rows.length ? rows.map((r) => h('tr', {}, r.map((c) => c instanceof Node && c.tagName === 'TD' ? c : h('td', {}, c)))) : h('tr', {}, h('td', { class: 'none', colspan: heads.length }, none)))))
const num = (...x) => h('td', { class: 'r' }, x)
const steps = (list) => h('ol', { class: 'howto' }, list.map((x) => h('li', {}, x)))

// ---------- the frame ----------
/** The foreign currency the shop buys in most, for the header. */
const firstCur = () => { const n = {}; M.suppliers.forEach((v) => { if (v.cur !== M.base) n[v.cur] = (n[v.cur] ?? 0) + 1 + v.using }); return Object.entries(n).sort((a, b) => b[1] - a[1])[0]?.[0] ?? Object.keys(M.fx.use).find((c) => M.fx.use[c]) }
/** How far today's rate is from the one before. */
function fxMove(c) {
  const [a, b] = [M.fx.days[0]?.rates[c], M.fx.days[1]?.rates[c]]
  if (a == null || b == null) return h('span', { class: 'move' }, '-')
  const d = (a - b) * per(c), n = a * per(c) >= 10 ? 2 : 4, size = Number(Math.abs(d).toFixed(n))
  const shown = new Intl.NumberFormat(lang, { minimumFractionDigits: n, maximumFractionDigits: n }).format(size)
  return h('span', { class: 'move ' + (!size ? '' : d > 0 ? 'up' : 'down') }, size ? `${d > 0 ? '▲' : '▼'} ${shown}` : shown)
}
function viewHead() {
  const by4 = ['no', 'name', 'track', 'goods'].map((k) => [k, t('quick.' + k)])
  const run = () => {
    const { k, q } = UI.quick
    if (!q.trim()) return toast(t('quick.empty'), 'info')
    k === 'goods' ? open('products', { fk: 'name', q }) : open('orders', { fk: k, q })
  }
  const first = firstCur()
  return h('header', { class: 'head' },
    icoBtn('menu', t('frame.menu'), () => { UI.tree = getComputedStyle(document.querySelector('.tree')).display === 'none'; draw() }),
    h('button', { type: 'button', class: 'logo', onclick: () => open('home') }, svg('store', 18), t('name')),
    h('div', { class: 'find', role: 'search' }, select(UI.quick.k, by4, (v) => { UI.quick.k = v }, { 'aria-label': t('quick.by') }),
      input(UI.quick.q, (v) => { UI.quick.q = v }, { 'data-k': 'quick', 'aria-label': t('quick.title'), placeholder: t('quick.title'), onkeydown: (e) => e.key === 'Enter' && !e.isComposing && run() }), icoBtn('search', t('quick.go'), run)),
    h('div', { class: 'headright' },
      h('div', { class: 'fxbox' }, h('button', { type: 'button', class: 'fxchip', 'aria-expanded': String(UI.fx), onclick: () => { UI.fx = !UI.fx; draw() } }, svg('arrow-left-right', 13), h('span', { class: 'fxname' }, t('fx.today')), h('b', {}, first ? rateText(first) : '-')),
        UI.fx ? h('div', { class: 'fxpop' }, h('div', { class: 'fxtop' }, h('b', {}, M.fx.day || t('fx.none')), h('span', {}, M.base)),
          Object.keys(M.fx.use).filter((c) => M.fx.use[c]).map((c) => h('div', { class: 'fxrow' }, h('span', {}, curName(c)), h('b', {}, rateText(c)), fxMove(c))), btn(nameOf('fx'), () => open('fx'), 'full')) : null),
      btn([svg('plus', 13), nameOf('new')], () => open('new'), 'onhead'), btn([svg('download', 13), t('orders.collect')], () => collectPop(), 'onhead'),
      icoBtn('settings', t('part.base'), () => open('channels'))))
}
const partOf = () => UI.cur === 'home' ? null : placeOf(SCREENS[UI.cur].under ?? UI.cur).part
let lastPart = 'sell'
const viewMenu = () => h('nav', { class: 'menu', 'aria-label': t('frame.main_menu') }, h('button', { type: 'button', class: UI.cur === 'home' ? 'on' : '', onclick: () => open('home') }, nameOf('home')),
  MENU.map(([part, groups]) => { const n = groups.flatMap((g) => g[1]).reduce((s, id) => s + badgeOf(id), 0); return h('button', { type: 'button', class: partOf() === part ? 'on' : '', onclick: () => open(groups[0][1][0]) }, t('part.' + part), n ? h('i', {}, comma(n)) : null) }))
function viewTree() {
  const now = partOf() ?? lastPart
  lastPart = now
  const [, groups] = MENU.find((m) => m[0] === now)
  const item = (id) => h('button', { type: 'button', class: 'leaf' + (UI.cur === id || SCREENS[UI.cur].under === id ? ' on' : ''), 'aria-current': UI.cur === id ? 'page' : null, onclick: () => open(id) }, h('span', {}, nameOf(id)), badgeOf(id) ? h('i', {}, comma(badgeOf(id))) : null)
  const group = (key, label, body) => { const shut = UI.shut.has(key); return h('div', { class: 'group' }, h('button', { type: 'button', class: 'branch', 'aria-expanded': String(!shut), onclick: () => { shut ? UI.shut.delete(key) : UI.shut.add(key); draw() } }, svg(shut ? 'chevron-right' : 'chevron-down', 12), label), shut ? null : body) }
  return h('aside', { class: 'tree', 'data-scroll': 'tree' },
    group('fav', [svg('star', 12), t('frame.fav')], favs().length ? favs().map(item) : h('div', { class: 'meta leaf' }, t('frame.fav_hint'))),
    h('div', { class: 'treename' }, t('part.' + now)), groups.map(([g, ids]) => group(now + g, t('group.' + g), ids.map(item))))
}
const viewTabs = () => h('div', { class: 'tabs', role: 'tablist', 'aria-label': t('frame.tabs') }, h('div', { class: 'tab home' + (UI.cur === 'home' ? ' on' : '') }, h('button', { type: 'button', role: 'tab', 'aria-selected': String(UI.cur === 'home'), 'aria-label': nameOf('home'), onclick: () => open('home') }, svg('house', 14))),
  UI.tabs.map((id) => h('div', { class: 'tab' + (UI.cur === id ? ' on' : '') }, h('button', { type: 'button', role: 'tab', 'aria-selected': String(UI.cur === id), onclick: () => open(id) }, nameOf(id)), h('button', { type: 'button', class: 'x', 'aria-label': t('frame.close_tab', { name: nameOf(id) }), onclick: () => closeTab(id) }, svg('x', 11)))))
function setFav(id) {
  M.fav = favs().includes(id) ? favs().filter((x) => x !== id) : [...favs(), id]
  call('base.fav_set', { ids: M.fav }).catch((e) => toast(errorText(e), 'error'))
  draw()
}
const viewWait = () => h('div', { class: 'none' }, FAILED.text ? [FAILED.text, ' ', btn(t('common.again'), () => load())] : t('common.loading'))
function viewMain() {
  const id = UI.cur, sc = SCREENS[id], ready = (sc.needs ?? []).every((n) => L[n])
  if (id === 'home') return h('main', { 'data-scroll': 'home' }, ready ? sc.view() : viewWait())
  const at = placeOf(sc.under ?? id), fav = favs().includes(id)
  const view = ready ? sc.view() : viewWait()
  return h('main', { 'data-scroll': 'main-' + id }, h('div', { class: 'title' }, h('h1', {}, nameOf(id)),
    sc.under ? null : h('button', { type: 'button', class: 'icon star' + (fav ? ' on' : ''), 'aria-pressed': String(fav), 'aria-label': t('frame.fav'), title: t('frame.fav'), onclick: () => setFav(id) }, svg('star', 15)),
    ST[id]?.cond ? icoBtn(ST[id].fold ? 'chevron-down' : 'chevron-up', ST[id].fold ? t('frame.unfold') : t('frame.fold'), () => { ST[id].fold = !ST[id].fold; draw() }, { class: 'icon fold' }) : null,
    h('span', { class: 'path' }, [t('part.' + at.part), t('group.' + at.group), nameOf(id)].filter((x, i, a) => a.indexOf(x) === i).join(' > '))), view)
}
const viewPops = () => UI.pops.map((p, i) => h('div', { class: 'popscrim', onpointerdown: (e) => { if (e.target === e.currentTarget) closePop() } }, h('div', { class: 'popwin', role: 'dialog', 'aria-label': p.title, style: `width:min(${p.w}px, calc(100% - 32px))` },
  h('div', { class: 'pophead' }, h('h2', {}, p.title), icoBtn('x', t('common.close'), () => closePop())),
  h('div', { class: 'popbody', 'data-scroll': `pop-${i}-${p.title}` }, (p.needs ?? []).every((n) => L[n]) ? p.view() : viewWait()), p.foot ? h('div', { class: 'popfoot' }, p.foot()) : null)))

// ---------- drawing ----------
/** While a letter is being composed or a button is held down the screen waits, so neither is lost. */
const HOLD = { compose: false, press: false, wait: false, draw: false }
const release = () => setTimeout(() => { if (HOLD.wait && !HOLD.compose && !HOLD.press) draw() })
document.addEventListener('compositionstart', () => { HOLD.compose = true })
document.addEventListener('compositionend', () => { HOLD.compose = false; release() })
document.addEventListener('pointerdown', (e) => { HOLD.press = !!e.target.closest?.('button, label, input[type=checkbox], input[type=radio]') }, true)
for (const k of ['pointerup', 'pointercancel']) document.addEventListener(k, () => { HOLD.press = false; release() }, true)
addEventListener('blur', () => { HOLD.press = false; release() })
function focusMark(root) {
  const el = document.activeElement
  if (!el || el === root || !root.contains(el)) return null
  const path = []
  for (let n = el; n !== root; n = n.parentElement) path.unshift([...n.parentElement.children].indexOf(n))
  return { k: el.dataset.k, path, tag: el.tagName, own: 'own' in el.dataset ? el.value : null, start: el.selectionStart, end: el.selectionEnd }
}
function focusBack(root, mark) {
  const el = (mark.k && root.querySelector(`[data-k="${CSS.escape(mark.k)}"]`)) || mark.path.reduce((n, i) => n?.children[i], root)
  if (el?.tagName !== mark.tag) return
  if (mark.own != null && el.dataset.k === mark.k) el.value = mark.own
  el.focus({ preventScroll: true })
  if (mark.start != null) try { el.setSelectionRange(mark.start, mark.end) } catch {}
}
const SEEN = {}
function draw() {
  if (HOLD.compose || HOLD.press) { HOLD.wait = true; return }
  HOLD.wait = false
  const root = byId('app')
  if (!M.base) { root.replaceChildren(viewWait()); return }
  const mark = focusMark(root)
  root.querySelectorAll('[data-scroll]').forEach((n) => { SEEN[n.dataset.scroll] = [n.scrollTop, n.scrollLeft] })
  PICTURES.used.clear()
  const next = h('div', { class: 'erp', 'data-tree': UI.tree == null ? 'auto' : UI.tree ? 'on' : 'off' }, viewHead(), viewMenu(), h('div', { class: 'body' }, viewTree(), h('div', { class: 'work' }, viewTabs(), viewMain())), viewPops())
  HOLD.draw = true
  root.replaceChildren(next)
  HOLD.draw = false
  root.querySelectorAll('[data-scroll]').forEach((n) => { const v = SEEN[n.dataset.scroll]; if (v) { n.scrollTop = v[0]; n.scrollLeft = v[1] } })
  root.querySelector('.tab.on')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  if (mark) focusBack(root, mark)
}
