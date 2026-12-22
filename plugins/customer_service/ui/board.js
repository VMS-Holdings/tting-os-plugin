// Dashboard, metric analysis and record search.
const board = (() => {
  const { t, errorText, call } = scope('board')
  const render = () => app.render('board')
  const openData = () => app.open('data', 'sources')
  const ROW = 60, GAP = 12, COLS = 12
  const charts = []
  const S = {
    tab: 'board', ov: null,
    period: { grain: 'day', preset: 'last7_done', from: '', to: '', compare: 'previous' },
    dash: null, board: null, boardBusy: false, edit: false, draft: null, undo: [], sel: null, pop: null,
    ask: null, explain: null, exports: [],
    rec: { object: '', groups: [[]], q: '', columns: null, sort: null, offset: 0, data: null, stats: null, views: [], view: null, dirty: false, nl: null, nlText: '', fields: null, checked: new Set() },
    an: { metric: '', mode: 'trend', data: null, summary: null, summaryKey: '', aggProp: '', agg: null, recCount: null, sel: 0, drill: null },
    today: null,
  }

  /** Number and unit apart for big card values: `4.21` and `억원`. */
  function splitVal(v, unit) {
    const n = fmtNum(v)
    const m = n.match(/^(-?[\d.,]+)([^\d.,]+)$/)
    if (m) return [m[1], (CJK() ? '' : ' ') + m[2] + (unit ? (CJK() ? '' : ' ') + unit : '')]
    return [n, n === '-' ? '' : unit || '']
  }
  function signed(v, dec) {
    if (v == null || !isFinite(v)) return '-'
    const a = Math.abs(v)
    const d = dec ?? (a >= 100 ? 0 : a >= 10 ? 1 : 2)
    const s = new Intl.NumberFormat(lang, { maximumFractionDigits: d, minimumFractionDigits: Number.isInteger(a) ? 0 : Math.min(d, 1) }).format(a)
    return (v > 0 ? '+' : v < 0 ? '-' : '') + s
  }
  function deltaText(d, kind) {
    if (d == null) return '-'
    const a = Math.abs(d)
    const n = new Intl.NumberFormat(lang, { maximumFractionDigits: a >= 100 ? 0 : 1, minimumFractionDigits: a >= 100 ? 0 : 1 }).format(a)
    const s = (d > 0 ? '+' : d < 0 ? '-' : '') + n
    return kind === 'pp' ? s + t('unit.pp') : s + '%'
  }
  function gapText(g, unit) {
    if (g == null) return '-'
    if (unit === '%') return signed(g, 1) + t('unit.pp')
    const s = fmtNum(Math.abs(g))
    return (g > 0 ? '+' : g < 0 ? '-' : '') + withUnit(s, unit === '건' || unit === '' ? '' : unit)
  }
  function shortDate(s) {
    if (!s) return ''
    if (s.includes('T')) return t('ui.hour_label', { h: s.slice(11, 13) })
    const [y, m, d] = s.slice(0, 10).split('-')
    if (S.period.grain === 'month' && d === '01') return t('ui.month_label', { m: Number(m), y })
    return `${Number(m)}/${d}`
  }
  const rangeText = (r) => r ? (r.from === r.to ? shortDate(r.from) : `${shortDate(r.from)} ~ ${shortDate(r.to)}`) : ''

  const MORE = '<svg width="16" height="16" viewBox="0 0 16 16"><circle cx="3" cy="8" r="1.4" style="fill:var(--ink2)"/><circle cx="8" cy="8" r="1.4" style="fill:var(--ink2)"/><circle cx="13" cy="8" r="1.4" style="fill:var(--ink2)"/></svg>'
  const more = (onclick) => h('button', { class: 'icon', type: 'button', onclick, html: MORE, 'aria-label': t('ui.menu') })
  const grip = () => h('span', { class: 'grip', html: '<i></i><i></i><i></i><i></i><i></i><i></i>' })
  const toneDot = (tone) => tone === 'good' ? dot('ok', t('ui.better')) : tone === 'bad' ? dot('danger', t('ui.worse')) : null
  function legend(series, bars) {
    const mark = (i, s) => bars ? `<svg width="10" height="10"><rect width="10" height="10" rx="3" style="fill:${FILLS[i % 6]}"/></svg>` : `<svg width="18" height="8"><line x1="0" x2="18" y1="4" y2="4" style="${stroke(i, s)}"/></svg>`
    return h('div', { class: 'legend' }, series.map((s, i) => h('span', {}, h('span', { html: mark(i, s) }), s.name || '')))
  }
  function stroke(i, s = {}) {
    const k = s.dash ? { c: 'var(--ring)', w: 1.5, d: '3 4' } : STROKES[i % 6]
    return `fill:none;stroke:${k.c};stroke-width:${k.w};stroke-linejoin:round;stroke-linecap:round${k.d ? ';stroke-dasharray:' + k.d : ''}`
  }
  function emptyBox(title, hint, action) {
    return h('div', { class: 'inner-empty' }, h('b', {}, title), hint ? h('span', {}, hint) : null, action)
  }

  // ---------- charts (inline SVG) ----------
  function niceMax(v) {
    if (!(v > 0)) return 1
    const p = Math.pow(10, Math.floor(Math.log10(v)))
    for (const m of [1, 1.2, 1.6, 2, 2.4, 3, 4, 6, 8, 10]) if (m * p >= v) return m * p
    return 10 * p
  }
  /** Fills the width it is given; the line keeps its thickness. */
  function spark(vals) {
    const pts = vals.map((v, i) => [i, v]).filter((p) => p[1] != null)
    if (!pts.length) return ''
    const w = 200, h = 28, n = Math.max(vals.length - 1, 1)
    const ys = pts.map((p) => p[1]), min = Math.min(...ys), max = Math.max(...ys), r = max - min || 1
    const xy = pts.map(([i, v]) => [i * w / n, max === min ? h / 2 : h - 3 - (v - min) / r * (h - 6)])
    if (xy.length === 1) xy.unshift([0, xy[0][1]])
    return `<svg viewBox="0 0 ${w} ${h}" preserveAspectRatio="none" aria-hidden="true"><polyline points="${xy.map((p) => p.map((v) => v.toFixed(1)).join()).join(' ')}" style="fill:none;stroke:var(--ink2);stroke-width:1.5" vector-effect="non-scaling-stroke"/></svg>`
  }
  /** Line, area or bar chart. `o.series`: [{ name, values, dash }]. */
  function chart(o) {
    const w = Math.max(o.w || 600, 160), h = Math.max(o.h || 220, 100)
    const endLabels = o.endLabels && o.series.length > 1
    const padL = o.padL ?? 44, padR = endLabels ? Math.min(112, w * 0.22) : 16, padT = 12, padB = 24
    const n = o.labels.length
    const all = o.series.flatMap((s) => s.values).filter((v) => v != null).concat(o.target != null && o.showTarget ? [o.target] : [])
    const lo = Math.min(0, ...all), hi = all.length ? Math.max(...all) : 1
    const max = niceMax(hi * 1.05 || 1), min = lo < 0 ? -niceMax(-lo * 1.05) : 0
    const bar = o.kind === 'bar'
    const step = (w - padL - padR) / Math.max(bar ? n : n - 1, 1)
    const X = (i) => bar ? padL + step * (i + 0.5) : padL + (n === 1 ? (w - padL - padR) / 2 : i * step)
    const Y = (v) => padT + (1 - (v - min) / (max - min || 1)) * (h - padT - padB)
    const yfmt = o.yfmt || ((v) => fmtNum(v))
    let s = `<svg role="img" aria-label="${esc(o.label || '')}" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" xmlns="http://www.w3.org/2000/svg">`
    for (let k = 0; k <= 4; k++) {
      const v = min + (max - min) * k / 4, y = Y(v)
      s += `<line x1="${padL}" x2="${w - padR}" y1="${y}" y2="${y}" style="stroke:${k ? 'var(--line)' : 'var(--input)'};stroke-width:1"/>`
      s += `<text x="${padL - 8}" y="${y + 4}" text-anchor="end" style="font-size:11px;fill:var(--ink2)">${esc(yfmt(Number(v.toPrecision(6))))}</text>`
    }
    const every = Math.max(1, Math.ceil(n / Math.max(2, Math.floor((w - padL - padR) / 64))))
    o.labels.forEach((l, i) => {
      if ((i % every === 0 && n - 1 - i >= every * 0.6) || i === n - 1) s += `<text x="${X(i)}" y="${h - 6}" text-anchor="${i === n - 1 && !bar && padR < 24 ? 'end' : 'middle'}" style="font-size:11px;fill:var(--ink2)">${esc(shortDate(l))}</text>`
    })
    if (o.band != null && o.band > 0 && o.band < n) {
      const x0 = X(o.band) - (bar ? step / 2 : step / 2)
      s += `<rect x="${x0}" y="${padT}" width="${w - padR - x0}" height="${h - padT - padB}" style="fill:var(--tertiary)"/>`
    }
    let named = ''
    if (o.target != null && o.showTarget) {
      const y = Y(o.target)
      s += `<line x1="${padL}" x2="${w - padR}" y1="${y}" y2="${y}" style="stroke:var(--ink2);stroke-width:1;stroke-dasharray:4 4"/>`
      named = `<text x="${padL + 6}" y="${y - 6}" style="font-size:11px;fill:var(--ink2);stroke:var(--panel);stroke-width:4;paint-order:stroke">${esc(o.targetLabel || '')}</text>`
    }
    const ends = []
    const marks = (o.marks || []).map((i) => `<circle cx="${X(i).toFixed(1)}" cy="${Y(o.series[0].values[i]).toFixed(1)}" r="4" style="fill:var(--panel);stroke:var(--danger);stroke-width:2"/>`).join('')
    const k = o.series.length
    o.series.forEach((se, si) => {
      const c = FILLS[si % 6]
      if (bar) {
        const bw = Math.max(2, Math.min(28, step * 0.7 / k))
        se.values.forEach((v, i) => {
          if (v == null) return
          const x = X(i) - (bw * k) / 2 + bw * si, y0 = Y(0), y1 = Y(v)
          s += `<rect x="${x.toFixed(1)}" y="${Math.min(y0, y1).toFixed(1)}" width="${(bw - 1).toFixed(1)}" height="${Math.max(1, Math.abs(y0 - y1)).toFixed(1)}" rx="2" style="fill:${c}"/>`
          if (o.showValues && k === 1) s += `<text x="${(x + bw / 2).toFixed(1)}" y="${(y1 - 4).toFixed(1)}" text-anchor="middle" style="font-size:10px;fill:var(--ink2)">${esc(fmtNum(v))}</text>`
        })
        return
      }
      let d = '', pen = false, first = null, lastI = null
      se.values.forEach((v, i) => {
        if (v == null) { pen = false; return }
        d += (pen ? 'L' : 'M') + X(i).toFixed(1) + ' ' + Y(v).toFixed(1) + ' '
        pen = true
        if (first == null) first = i
        lastI = i
      })
      if (lastI == null) return
      if (o.kind === 'area' && k <= 2) s += `<path d="${d} L${X(lastI)} ${Y(Math.max(min, 0))} L${X(first)} ${Y(Math.max(min, 0))} Z" style="fill:${c};opacity:.07"/>`
      s += `<path d="${d}" style="${stroke(si, se)}"/>`
      if (o.showValues && k <= 2) se.values.forEach((v, i) => { if (v != null && (i % every === 0 || i === lastI)) s += `<text x="${X(i)}" y="${Y(v) - 8}" text-anchor="middle" style="font-size:10px;fill:var(--ink2)">${esc(fmtNum(v))}</text>` })
      if (!se.dash) ends.push({ y: Y(se.values[lastI]), name: se.name, first: si === 0 })
    })
    if (endLabels) {
      ends.sort((a, b) => a.y - b.y)
      for (let i = 1; i < ends.length; i++) if (ends[i].y - ends[i - 1].y < 14) ends[i].y = ends[i - 1].y + 14
      ends.forEach((e) => { s += `<text x="${w - padR + 8}" y="${e.y + 4}" style="font-size:11px;fill:${e.first ? 'var(--ink);font-weight:600' : 'var(--ink2)'}">${esc(clipText(e.name, 12))}</text>` })
    }
    return s + named + marks + '</svg>'
  }
  function vbars(items, w, h) {
    const n = items.length || 1, gap = 4, padB = 20, step = (w + gap) / n, bw = Math.min(28, step - gap)
    const max = Math.max(...items.map((i) => i.count), 1)
    let s = `<svg width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">`
    items.forEach((it, i) => {
      const bh = it.count / max * (h - padB - 6), x = i * step + (step - gap - bw) / 2
      s += `<rect x="${x.toFixed(1)}" y="${(h - padB - bh).toFixed(1)}" width="${bw.toFixed(1)}" height="${bh.toFixed(1)}" rx="3" style="fill:var(--ink2)"/>`
    })
    s += `<line x1="0" x2="${w}" y1="${h - padB}" y2="${h - padB}" style="stroke:var(--input)"/>`
    const every = Math.ceil(n / Math.max(1, Math.floor(w / 56)))
    items.forEach((it, i) => { if (i % every === 0 || i === n - 1) s += `<text x="${(i * step + (step - gap) / 2).toFixed(1)}" y="${h - 5}" text-anchor="middle" style="font-size:11px;fill:var(--ink2)">${esc(shortDate(it.t))}</text>` })
    return s + '</svg>'
  }
  /** A box whose SVG is drawn after layout, at its real width. */
  function chartBox(draw, height, cls = 'chart') {
    const el = h('div', { class: cls, style: height ? `height:${height}px` : '' })
    charts.push({ el, draw })
    return el
  }
  function drawCharts() {
    for (const c of charts.splice(0)) {
      if (!c.el.isConnected) continue
      const w = c.el.clientWidth, hh = c.el.clientHeight
      c.el.innerHTML = c.draw(w, hh)
      c.el._draw = c.draw
    }
  }
  function redrawAll() {
    document.querySelectorAll('.chart, .chartbox').forEach((el) => { if (el._draw) el.innerHTML = el._draw(el.clientWidth, el.clientHeight) })
  }
  function hbars(items, unit) {
    const max = Math.max(...items.map((i) => Math.abs(i.value ?? 0)), 1e-9)
    return h('div', { class: 'hbars' }, items.map((it, i) => h('div', { class: 'hbar' },
      h('span', { class: 'ellipsis', title: it.label }, it.label),
      h('div', { class: 'bar-track' }, h('div', { class: 'bar-fill' + (it.other ? ' other' : i === 0 ? ' hi' : ''), style: `width:${(Math.abs(it.value ?? 0) / max * 100).toFixed(1)}%` })),
      h('span', { class: 'v' }, fmtNum(it.value, unit)))))
  }

  // ---------- data ----------
  const metricOf = (id) => S.ov?.metrics.find((m) => m.id === id || m.name === id)
  const objectOf = (id) => S.ov?.objects.find((o) => o.id === id || o.name === id)
  function splitFields(objectId) {
    const o = objectOf(objectId)
    if (!o) return []
    const out = (o.properties || []).filter((p) => p.kind === 'category').map((p) => ({ field: p.column, name: p.name || p.column }))
    for (const a of o.ai_properties || []) if (['classify', 'sentiment', 'yesno'].includes(a.kind)) out.push({ field: 'ai:' + a.id, name: a.name })
    return out
  }
  function fieldName(field, objectId) {
    if (!field) return ''
    const objs = objectId ? [objectOf(objectId)].filter(Boolean) : S.ov?.objects || []
    for (const o of objs) {
      if (field.startsWith('ai:')) { const a = (o.ai_properties || []).find((x) => 'ai:' + x.id === field); if (a) return a.name }
      const p = (o.properties || []).find((x) => x.column === field); if (p) return p.name || field
    }
    return field
  }
  const periodArgs = () => ({ ...S.period })
  const current = () => S.ov?.dashboards.find((d) => d.id === S.dash) || S.ov?.dashboards[0]
  const shown = () => S.edit ? S.draft : current()

  async function refresh() {
    try {
      S.ov = await call('overview')
      S.exports = S.ov.exports || []
      if (!S.ov.dashboards.some((d) => d.id === S.dash)) S.dash = S.ov.dashboards[0]?.id ?? null
    } catch (e) { S.ov = { dashboards: [], views: [], metrics: [], objects: [], pins: [], exports: [], error: e.message } }
    render()
    load()
  }
  function load() {
    if (!S.ov?.metrics.length) return
    if (S.tab === 'board') loadBoard()
    if (S.tab === 'records') initRecords()
    if (S.tab === 'analysis') loadAnalysis()
  }
  /** `board` on the first tab, `analysis` or `records` on the second. */
  function open(tab) {
    S.tab = tab
    S.pop = null
    S.explain = null
    load()
  }
  function analyze(metric) {
    if (metric && metricOf(metric)) S.an.metric = metricOf(metric).id
    app.open('why', 'analysis')
  }
  async function loadBoard() {
    const d = current()
    if (!d) return
    S.boardBusy = true
    try { S.board = await call('board', { id: d.id, ...periodArgs() }) } catch (e) { S.board = { error: e.message, panels: {} } }
    S.boardBusy = false
    render()
  }
  async function reloadPanel(p) {
    try {
      const v = await call('panel', { panel: p, ...periodArgs() })
      S.board.panels[p.id] = v
    } catch (e) { S.board.panels[p.id] = { error: e.message } }
    render()
  }
  async function saveDash(d, moved) {
    try {
      const r = await call('save_dashboard', { dashboard: d, moved })
      const i = S.ov.dashboards.findIndex((x) => x.id === r.dashboard.id)
      if (i >= 0) S.ov.dashboards[i] = r.dashboard
      return r.dashboard
    } catch (e) { toast(errorText(e)) }
  }

  function openPop(kind, e, extra = {}) {
    e?.stopPropagation()
    S.pop = S.pop?.kind === kind && !extra.panel ? null : { kind, at: extra.at || 'head', ...extra }
    if (kind === 'export') loadExports()
    render()
  }

  // ---------- period ----------
  const PRESETS = ['today', 'yesterday', 'this_week', 'last_week', 'last7_done', 'last7', 'last14', 'last30', 'last90', 'this_month', 'last_month', 'last8w', 'last6m', 'last12m']
  const COMPARES = ['previous', 'year', 'none']
  const DEFAULT_PRESET = { hour: 'today', day: 'last7_done', week: 'last8w', month: 'last6m' }
  function periodBar(onchange) {
    const p = S.period
    const r = S.tab === 'analysis' ? S.an.data?.range : S.board?.range
    const pick = (patch) => { Object.assign(S.period, patch); S.pop = null; onchange() }
    return h('div', { class: 'row wrap end' },
      seg(p.grain, [['hour', t('grain.hour')], ['day', t('grain.day')], ['week', t('grain.week')], ['month', t('grain.month')]], (g) => pick({ grain: g, preset: DEFAULT_PRESET[g] })),
      h('div', { class: 'anchor' },
        btn('outline sm num', r ? rangeText(r) : t('preset.' + p.preset), (e) => openPop('range', e), { 'aria-expanded': String(S.pop?.kind === 'range') }),
        S.pop?.kind === 'range' ? rangePop(pick) : null))
  }
  function rangePop(pick) {
    const f = { from: S.period.from || (S.board?.range?.from ?? ''), to: S.period.to || (S.board?.range?.to ?? '') }
    return h('div', { class: 'pop', style: 'right:0;top:34px;width:240px', onclick: (e) => e.stopPropagation() },
      h('div', { class: 'body' }, field(t('ui.compare'), select(S.period.compare, COMPARES.map((k) => [k, t('compare.' + k)]), (v) => pick({ compare: v }), { class: 'sm' }))),
      h('div', { class: 'sep' }),
      PRESETS.map((k) => h('button', { type: 'button', class: 'mi', onclick: () => pick({ preset: k }) }, t('preset.' + k), S.period.preset === k ? h('span', {}, '✓') : null)),
      h('div', { class: 'sep' }),
      h('div', { class: 'grp' }, t('preset.custom')),
      h('div', { class: 'body' },
        h('input', { type: 'date', value: f.from, oninput: (e) => { f.from = e.target.value } }),
        h('input', { type: 'date', value: f.to, oninput: (e) => { f.to = e.target.value } }),
        btn('sm', t('ui.apply'), () => f.from && f.to && pick({ preset: 'custom', from: f.from, to: f.to }))))
  }

  // ---------- dashboard ----------
  function viewBoard() {
    const ov = S.ov, d = shown()
    if (!d) return [empty(t('ui.no_dashboards'), null, btn('outline sm', t('ui.new_dashboard'), newDashboard))]
    if (S.edit) {
      const side = h('div', {},
        h('div', { class: 'list' }, ov.dashboards.map((x) => h('button', { type: 'button', class: x.id === S.dash ? 'sel' : '', onclick: () => switchDash(x.id) },
          h('span', { class: 'grow ellipsis' }, x.id === S.dash ? S.draft.name : x.name), h('span', { class: 'meta' }, String((x.id === S.dash ? S.draft : x).panels.length))))),
        h('div', { class: 'stack mt8' }, btn('outline sm', t('ui.new_dashboard'), newDashboard), btn('outline sm', t('ui.duplicate'), () => duplicateDash(S.dash)),
          btn('danger sm', t('ui.delete_dashboard'), deleteDash, { disabled: ov.dashboards.length < 2 })))
      const main = h('div', {},
        h('div', { class: 'between wrap' },
          h('input', { value: S.draft.name, style: 'width:240px;font-weight:600', maxlength: 60, oninput: (e) => { S.draft.name = e.target.value }, 'aria-label': t('ui.dashboard_name') }),
          periodBar(loadBoard)),
        gridView(d, true))
      return [h('div', { class: 'edit-layout' }, side, main)]
    }
    const names = ov.dashboards.length > 1 ? seg(S.dash, ov.dashboards.map((x) => [x.id, x.name]), switchDash) : null
    const versus = S.period.compare === 'none' ? null : h('span', { class: 'meta' }, S.board?.cmp ? t('ui.versus', { range: rangeText(S.board.cmp) }) : t('compare.' + S.period.compare))
    return [h('div', { class: 'sec' }, h('h2', {}, t('ui.metrics')), versus, names ? h('div', { class: 'r' }, names) : null), gridView(d, false)]
  }
  function switchDash(id) {
    if (S.edit) commitEdit()
    S.dash = id
    S.board = null
    S.explain = null
    if (S.edit) { S.draft = structuredClone(current()); S.undo = [] }
    render()
    loadBoard()
  }
  async function newDashboard() {
    try {
      const r = await call('new_dashboard', {})
      S.ov.dashboards.push(r.dashboard)
      switchDash(r.dashboard.id)
    } catch (e) { toast(errorText(e)) }
  }
  async function duplicateDash(id) {
    try {
      const r = await call('duplicate_dashboard', { id })
      const i = S.ov.dashboards.findIndex((x) => x.id === id)
      S.ov.dashboards.splice(i + 1, 0, r.dashboard)
      S.pop = null
      switchDash(r.dashboard.id)
    } catch (e) { toast(errorText(e)) }
  }
  async function deleteDash() {
    const d = current()
    if (!(await confirmAsk(t('ui.delete_dashboard_q', { name: d.name }), t('ui.delete')))) return
    try {
      await call('delete_dashboard', { id: d.id })
      S.ov.dashboards = S.ov.dashboards.filter((x) => x.id !== d.id)
      S.edit = false
      S.dash = S.ov.dashboards[0]?.id
      render(); loadBoard()
    } catch (e) { toast(errorText(e)) }
  }

  function cellW(width) { return (width - GAP * (COLS - 1)) / COLS }
  function gridView(d, edit) {
    const box = h('div', { class: 'grid' + (edit ? ' edit' : ''), id: 'grid' })
    const panels = [...d.panels].sort((a, b) => a.y - b.y || a.x - b.x)
    const adder = edit ? (() => {
      const [x, y] = freeSpot(d.panels, 3, 2)
      return { id: '_add', kind: 'adder', x, y, w: 3, h: 2 }
    })() : null
    const layout = () => {
      const narrow = (window.innerWidth || 1200) < 760
      box.classList.toggle('narrow', narrow)
      const width = box.clientWidth - (edit ? 24 : 0)
      const cw = cellW(width)
      let bottom = 0
      for (const el of box.children) {
        const p = el._p
        if (!p) continue
        if (narrow) { el.style.cssText = `height:${p.h * ROW + (p.h - 1) * GAP}px`; continue }
        el.style.left = (edit ? 12 : 0) + p.x * (cw + GAP) + 'px'
        el.style.top = (edit ? 12 : 0) + p.y * (ROW + GAP) + 'px'
        el.style.width = p.w * cw + (p.w - 1) * GAP + 'px'
        el.style.height = p.h * ROW + (p.h - 1) * GAP + 'px'
        bottom = Math.max(bottom, (p.y + p.h) * (ROW + GAP) - GAP)
      }
      box.style.height = narrow ? '' : bottom + (edit ? 24 : 0) + 'px'
    }
    for (const p of panels) {
      const el = panelView(p, edit)
      el._p = p
      box.append(el)
    }
    if (adder) {
      const el = h('div', { class: 'panel adder', onclick: (e) => openPop('add', e, { at: 'tile' }) }, t('ui.add_panel'), S.pop?.kind === 'add' && S.pop.at === 'tile' ? addPop('tile') : null)
      el._p = adder
      box.append(el)
    }
    box._layout = layout
    requestAnimationFrame(() => { layout(); drawCharts() })
    return box
  }
  function freeSpot(panels, w, hh) {
    const bottom = Math.max(0, ...panels.map((p) => p.y + p.h))
    for (let y = 0; y <= bottom; y++) for (let x = 0; x <= COLS - w; x++) {
      if (!panels.some((q) => x < q.x + q.w && q.x < x + w && y < q.y + q.h && q.y < y + hh)) return [x, y]
    }
    return [0, bottom]
  }
  const MIN = { kpi: [2, 2], table: [4, 3] }
  function normalize(panels, first) {
    for (const p of panels) {
      const [mw, mh] = MIN[p.kind] || [3, 3]
      p.w = Math.min(COLS, Math.max(mw, p.w)); p.h = Math.min(24, Math.max(mh, p.h))
      p.x = Math.min(COLS - p.w, Math.max(0, p.x)); p.y = Math.max(0, p.y)
    }
    const order = [...panels].sort((a, b) => (b.id === first) - (a.id === first) || a.y - b.y || a.x - b.x)
    const placed = []
    for (const p of order) {
      for (;;) {
        const hit = placed.filter((q) => p.x < q.x + q.w && q.x < p.x + p.w && p.y < q.y + q.h && q.y < p.y + p.h)
        if (!hit.length) break
        p.y = Math.max(...hit.map((q) => q.y + q.h))
      }
      placed.push(p)
    }
  }

  function panelTitle(p, data) {
    const m = metricOf(p.metric)
    const name = m?.name ?? data?.metric?.name ?? t('ui.metric_gone')
    if (p.kind === 'trend') return p.opts.by ? t('ui.title_split', { metric: name, by: fieldName(p.opts.by, m?.object) }) : t('ui.title_trend', { metric: name })
    if (p.kind === 'breakdown') return t('ui.title_breakdown', { metric: name })
    if (p.kind === 'table') return t('ui.title_table', { prop: fieldName(p.prop || data?.prop, m?.object) })
    return name
  }
  function panelView(p, edit) {
    const data = S.board?.panels?.[p.id]
    const sel = edit && S.sel === p.id
    const lit = S.explain?.panel === p.id
    const nodata = p.kind === 'kpi' && data && !data.error && data.empty
    const pop = S.pop?.kind === 'panel' && S.pop.panel === p.id
    const cls = 'panel kind-' + p.kind + (sel ? ' sel' : '') + (lit ? ' lit' : '') + (nodata ? ' nodata' : '') + (pop ? ' has-pop' : '')
    const m = metricOf(p.metric)
    const titleCls = p.kind === 'kpi' ? 'name ellipsis' : 'title ellipsis'
    const titleRow = h('div', { class: 'ph' },
      h('div', { class: 'row', style: 'align-items:flex-start;min-width:0' }, edit ? grip() : null, h('span', { class: titleCls, title: panelTitle(p, data) }, panelTitle(p, data))),
      h('div', { class: 'row', style: 'flex:none' },
        !edit && p.kind === 'trend' && m ? select(p.opts.by || '', [['', t('ui.no_split')], ...splitFields(m.object).map((f) => [f.field, t('ui.split_by', { by: f.name })])], (v) => quickChange(p, { opts: { ...p.opts, by: v } }), { class: 'sm', style: 'width:120px' }) : null,
        !edit && p.kind === 'breakdown' && m ? select(p.prop || data?.prop || '', splitFields(m.object).map((f) => [f.field, f.name]), (v) => quickChange(p, { prop: v }), { class: 'sm', style: 'width:110px' }) : null,
        nodata ? null : more((e) => openPop('panel', e, { panel: p.id, at: 'panel' }))))
    const el = h('div', { class: cls, 'data-id': p.id, onclick: edit ? (e) => { if (S.sel !== p.id) { S.sel = p.id; render() } } : null }, titleRow, panelBody(p, data, edit))
    if (pop) el.append(panelPop(p, edit))
    if (edit) {
      el.querySelector('.grip').addEventListener('pointerdown', (e) => startDrag(e, p, 'move'))
      if (sel) { const r = h('span', { class: 'rs' }); r.addEventListener('pointerdown', (e) => startDrag(e, p, 'size')); el.append(r) }
    }
    return el
  }
  function panelBody(p, data, edit) {
    if (!data) return h('div', { class: 'body' }, h('span', { class: 'meta' }, S.boardBusy || !S.board ? t('ui.loading') : ''))
    if (data.error === 'error.metric_gone' && p.kind === 'kpi') return h('div', { class: 'body', style: 'justify-content:center;gap:8px;align-items:flex-start' }, btn('outline sm', t('ui.change_metric'), edit ? (e) => openPop('panel', e, { panel: p.id, at: 'panel' }) : startEdit))
    if (data.error === 'error.metric_gone') return h('div', { class: 'body' }, emptyBox(t('ui.metric_gone'), null, btn('outline sm', t('ui.change_metric'), (e) => openPop('panel', e, { panel: p.id, at: 'panel' }))))
    if (data.error) {
      if (p.kind === 'kpi') return h('div', { class: 'body', style: 'justify-content:center;gap:8px' },
        h('div', { class: 'row', style: 'font-size:13px;font-weight:600' }, h('span', { class: 'dot danger' }), h('span', { class: 'clamp2' }, t('ui.query_failed', { error: errorText({ message: data.error }) }))),
        h('div', { class: 'row' }, btn('outline sm', t('ui.retry'), () => reloadPanel(p)), btn('ghost sm', t('ui.open_source'), openData)))
      return h('div', { class: 'body' }, emptyBox(t('ui.query_failed', { error: errorText({ message: data.error }) }), null, h('div', { class: 'row' }, btn('outline sm', t('ui.retry'), () => reloadPanel(p)), btn('ghost sm', t('ui.open_source'), openData))))
    }
    const unit = data.metric?.unit || ''
    if (p.kind === 'kpi') return kpiBody(data, unit)
    if (p.kind === 'breakdown') {
      const items = (data.items || []).map((i) => ({ label: i.label || t('ui.blank'), value: i.value }))
      if (data.other != null && data.other > 0) items.push({ label: t('ui.other'), value: data.other, other: true })
      if (!items.length) return h('div', { class: 'body' }, emptyBox(t('ui.no_data_period'), t('ui.no_data_hint'), btn('outline sm', t('ui.open_data'), openData)))
      return h('div', { class: 'body', style: 'overflow-y:auto' }, hbars(items, unit))
    }
    if (p.kind === 'table') return tableBody(data, unit)
    const series = (data.series || []).map((s, i) => ({ name: s.name || data.metric?.name, values: s.values }))
    if (!data.labels?.length || !series.length) return h('div', { class: 'body' }, emptyBox(t('ui.no_data_period'), t('ui.no_data_hint'), btn('outline sm', t('ui.open_data'), openData)))
    if (data.prev && S.period.compare !== 'none') series.push({ name: t('ui.prev_period'), values: data.prev.slice(0, data.labels.length), dash: true })
    const o = p.opts || {}
    if (o.chart === 'table') {
      return h('div', { class: 'body scroll-x', style: 'overflow-y:auto' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('csv.time')), series.map((s) => h('th', { class: 'r' }, s.name))),
        data.labels.map((l, i) => h('tr', {}, h('td', {}, shortDate(l)), series.map((s) => h('td', { class: 'r' }, fmtNum(s.values[i], unit)))))))
    }
    const showLegend = o.legend !== false && series.length > 1
    return h('div', { class: 'body' }, showLegend && (o.chart === 'bar' || series.some((s) => s.dash)) ? legend(series, o.chart === 'bar') : null,
      chartBox((w, hh) => chart({ w, h: hh, label: panelTitle(p, data), labels: data.labels, series, kind: o.chart || 'line', target: data.target, showTarget: !!o.target, targetLabel: t('ui.target_short', { v: fmtNum(data.target, unit) }), showValues: !!o.values, endLabels: !o.values, yfmt: (v) => unit === '%' ? fmtNum(v) + '%' : fmtNum(v) }), null, 'chart mt8'))
  }
  function kpiBody(d, unit) {
    if (d.empty) return h('div', { class: 'body', style: 'margin:0;gap:4px' }, h('span', { class: 't13' }, t('ui.no_data')), h('span', { class: 'meta' }, t('ui.no_data_hint')))
    const [n, u] = splitVal(d.value, unit)
    const cmp = S.period.compare !== 'none' && d.delta != null
    return h('div', { class: 'body kpi', style: 'margin:0' },
      h('span', { class: 'val' }, n, h('small', {}, u)),
      h('div', { class: 'row meta' },
        cmp ? h('span', { class: 'delta', title: t(S.period.compare === 'year' ? 'ui.vs_year' : 'ui.vs_prev') }, toneDot(d.tone), deltaText(d.delta, d.delta_kind)) : null,
        d.target != null ? h('span', { class: 'ellipsis num', title: gapText(d.target_gap, unit) }, t('ui.target_short', { v: fmtNum(d.target, unit) })) : null),
      (d.spark || []).length > 1 ? h('span', { class: 'spk', html: spark(d.spark) }) : null)
  }
  const deltaCell = (change, good) => h('span', { class: 'delta' }, toneDot(tone(change, good)), deltaText(change, 'pct'))
  function tableBody(d, unit) {
    const cols = d.columns || []
    const cmp = S.period.compare !== 'none'
    return h('div', { class: 'body scroll-x', style: 'overflow-y:auto;margin:4px -14px -12px' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', {}, fieldName(d.prop, d.metric?.object)), h('th', { class: 'r' }, d.metric?.name), cmp ? h('th', { class: 'r' }, t('ui.change_rate')) : null, cols.map((c) => h('th', { class: 'r' }, c.metric.name))),
      (d.rows || []).map((r) => h('tr', {},
        h('td', {}, r.label || t('ui.blank')),
        h('td', { class: 'r' }, fmtNum(r.value, unit)),
        cmp ? h('td', { class: 'r' }, deltaCell(r.change, d.metric?.good_direction)) : null,
        r.cells.map((v, j) => h('td', { class: 'r' }, fmtNum(v, cols[j].metric.unit)))))))
  }
  function tone(d, good) { return d == null || Math.abs(d) < 1e-9 ? 'flat' : (d > 0) === (good !== 'down') ? 'good' : 'bad' }
  async function quickChange(p, patch) {
    const d = structuredClone(current())
    const q = d.panels.find((x) => x.id === p.id)
    Object.assign(q, patch)
    const saved = await saveDash(d)
    if (saved) { render(); reloadPanel(saved.panels.find((x) => x.id === p.id)) }
  }

  // panel menu
  function panelPop(p, edit) {
    const m = metricOf(p.metric)
    const stop = (e) => e.stopPropagation()
    const items = []
    if (edit) {
      const o = p.opts
      const upd = (patch) => { pushUndo(); Object.assign(p, patch); render(); if (patch.metric || patch.prop || patch.opts?.by !== undefined) reloadPanel(p) }
      if (p.kind === 'trend') {
        items.push(h('div', { class: 'grp' }, t('ui.chart_kind')),
          h('div', { class: 'body', style: 'padding:4px 10px 8px' }, seg(o.chart || 'line', [['line', t('chart.line')], ['bar', t('chart.bar')], ['area', t('chart.area')], ['table', t('chart.table')]], (v) => upd({ opts: { ...o, chart: v } }), 'sm')),
          h('div', { class: 'sep' }),
          h('div', { class: 'mi' }, t('ui.target_line'), sw(o.target, () => upd({ opts: { ...o, target: !o.target } }))),
          h('div', { class: 'mi' }, t('ui.show_values'), sw(o.values, () => upd({ opts: { ...o, values: !o.values } }))),
          h('div', { class: 'mi' }, t('ui.legend'), sw(o.legend !== false, () => upd({ opts: { ...o, legend: o.legend === false } }))),
          h('div', { class: 'mi' }, t('ui.split'), select(o.by || '', [['', t('ui.none')], ...splitFields(m?.object).map((f) => [f.field, f.name])], (v) => upd({ opts: { ...o, by: v } }), { class: 'sm', style: 'width:110px' })))
      }
      if (p.kind === 'breakdown' || p.kind === 'table') {
        items.push(h('div', { class: 'mi' }, t('ui.property'), select(p.prop || '', splitFields(m?.object).map((f) => [f.field, f.name]), (v) => upd({ prop: v }), { class: 'sm', style: 'width:120px' })))
      }
      if (p.kind === 'table') {
        const same = (S.ov.metrics || []).filter((x) => x.object === m?.object && x.id !== p.metric)
        items.push(h('div', { class: 'grp' }, t('ui.columns')), h('div', { class: 'body', style: 'max-height:160px;overflow:auto' }, same.map((x) => h('label', { class: 'row', style: 'font-size:13px' },
          h('input', { type: 'checkbox', checked: p.metrics.includes(x.id), onchange: (e) => upd({ metrics: e.target.checked ? [...p.metrics, x.id] : p.metrics.filter((k) => k !== x.id) }) }), x.name))))
      }
      if (items.length) items.push(h('div', { class: 'sep' }))
      items.push(h('div', { class: 'mi' }, t('ui.change_metric'), select(p.metric, S.ov.metrics.map((x) => [x.id, x.name]), (v) => upd({ metric: v, prop: '', metrics: [], opts: { ...p.opts, by: '' } }), { class: 'sm', style: 'width:120px' })),
        h('button', { type: 'button', class: 'mi', onclick: () => duplicatePanel(p) }, t('ui.duplicate_panel')),
        h('button', { type: 'button', class: 'mi danger', onclick: () => removePanel(p) }, t('ui.delete_panel')))
    } else {
      items.push(h('button', { type: 'button', class: 'mi', onclick: () => explain(p) }, t('ui.explain')))
      if (m) items.push(h('button', { type: 'button', class: 'mi', onclick: () => analyze(m.id) }, t('ui.analyze')))
      if (p.kind === 'kpi' && m) {
        const pinned = S.ov.pins.includes(m.id)
        items.push(h('button', { type: 'button', class: 'mi', onclick: () => pin(m.id, !pinned) }, t(pinned ? 'ui.unpin' : 'ui.pin')))
      }
      items.push(h('div', { class: 'sep' }),
        h('button', { type: 'button', class: 'mi', onclick: () => exportPanelCsv(p) }, t('ui.export_csv')),
        h('button', { type: 'button', class: 'mi', onclick: () => exportPng(p) }, t('ui.export_png')))
    }
    return h('div', { class: 'pop', style: `right:8px;top:40px;width:${edit ? 260 : 200}px`, onclick: stop, onpointerdown: stop }, items)
  }
  async function pin(metric, on) {
    try { S.ov.pins = (await call('pin', { metric, on })).pins; S.pop = null; toast(t(on ? 'ui.pinned' : 'ui.unpinned'), 'ok'); render() } catch (e) { toast(errorText(e)) }
  }

  // ---------- edit mode ----------
  function startEdit() { S.edit = true; S.draft = structuredClone(current()); S.undo = []; S.sel = null; S.pop = null; S.explain = null; render() }
  function pushUndo() { S.undo.push(structuredClone(S.draft)); if (S.undo.length > 50) S.undo.shift() }
  function undo() { const d = S.undo.pop(); if (d) { S.draft = d; render() } }
  async function commitEdit() {
    const saved = await saveDash(S.draft)
    if (saved) S.draft = structuredClone(saved)
  }
  async function finishEdit() {
    await commitEdit()
    S.edit = false; S.sel = null; S.pop = null; S.undo = []
    render(); loadBoard()
  }
  function addPanel(kind, metricId, at) {
    pushUndo()
    const m = metricOf(metricId)
    const size = { kpi: [3, 2], trend: [6, 5], breakdown: [5, 5], table: [12, 4] }[kind]
    const [x, y] = at || freeSpot(S.draft.panels, size[0], size[1])
    const fields = splitFields(m?.object)
    const p = { id: '', kind, metric: metricId, metrics: [], prop: kind === 'breakdown' || kind === 'table' ? (fields[0]?.field || '') : '', x, y, w: size[0], h: size[1],
      opts: { chart: kind === 'breakdown' ? 'bar' : 'line', target: false, values: false, legend: true, by: kind === 'trend' ? (m?.by?.[0] || '') : '' } }
    p.id = 'new' + Math.random().toString(16).slice(2, 10)
    S.draft.panels.push(p)
    normalize(S.draft.panels, p.id)
    S.sel = p.id; S.pop = null
    render()
    reloadPanel(p)
  }
  function addPop(at = 'head') {
    const f = { kind: 'kpi', metric: S.ov.metrics[0]?.id }
    const tile = at === 'tile' ? (() => { const a = freeSpot(S.draft.panels, 3, 2); return a })() : null
    return h('div', { class: 'pop', style: at === 'tile' ? 'left:0;top:calc(100% + 6px);width:260px' : 'right:0;top:34px;width:260px', onclick: (e) => e.stopPropagation() },
      h('div', { class: 'body' },
        h('label', { class: 'meta' }, t('ui.panel_kind')),
        select(f.kind, [['kpi', t('kind.kpi')], ['trend', t('kind.trend')], ['breakdown', t('kind.breakdown')], ['table', t('kind.table')]], (v) => { f.kind = v }),
        h('label', { class: 'meta' }, t('ui.metric')),
        select(f.metric, S.ov.metrics.map((m) => [m.id, m.name]), (v) => { f.metric = v }),
        btn('sm', t('ui.add'), () => addPanel(f.kind, f.metric, f.kind === 'kpi' ? tile : null))))
  }
  function duplicatePanel(p) {
    pushUndo()
    const c = structuredClone(p)
    c.id = 'new' + Math.random().toString(16).slice(2, 10)
    c.y = p.y + p.h
    S.draft.panels.push(c)
    normalize(S.draft.panels, c.id)
    S.board.panels[c.id] = S.board.panels[p.id]
    S.sel = c.id; S.pop = null
    render()
  }
  function removePanel(p) {
    pushUndo()
    S.draft.panels = S.draft.panels.filter((x) => x.id !== p.id)
    S.sel = null; S.pop = null
    render()
  }
  function startDrag(e, p, mode) {
    e.preventDefault(); e.stopPropagation()
    const box = byId('grid')
    const cw = cellW(box.clientWidth - 24)
    const start = { x: e.clientX, y: e.clientY, px: p.x, py: p.y, pw: p.w, ph: p.h }
    const before = structuredClone(S.draft)
    const el = box.querySelector(`[data-id="${p.id}"]`)
    el.classList.add('dragging')
    let changed = false
    const onMove = (ev) => {
      const dx = Math.round((ev.clientX - start.x) / (cw + GAP)), dy = Math.round((ev.clientY - start.y) / (ROW + GAP))
      const next = mode === 'move' ? { x: start.px + dx, y: start.py + dy } : { w: start.pw + dx, h: start.ph + dy }
      const target = S.draft.panels.find((q) => q.id === p.id)
      if (Object.entries(next).every(([k, v]) => target[k] === v)) return
      Object.assign(target, next)
      normalize(S.draft.panels, p.id)
      changed = true
      for (const child of box.children) if (child._p) child._p = S.draft.panels.find((q) => q.id === child._p.id) || child._p
      box._layout()
    }
    const onUp = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      el.classList.remove('dragging')
      if (changed) { S.undo.push(before); S.sel = p.id; render() }
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }

  // ---------- ask ----------
  async function ask(q) {
    S.ask = { pending: true, question: q }
    render()
    try { S.ask = await call('ask', { question: q }) } catch (e) { S.ask = { error: e.message, question: q } }
    render()
  }
  /** The metric half of an answer, or null when no metric fits the question. */
  function askView() {
    const r = S.ask
    if (!r?.ok) return null
    const c = r.chart, unit = r.metric.unit || ''
    const series = (c.series || []).map((s) => ({ name: s.name || r.metric.name, values: s.values }))
    return h('div', {},
      h('div', { class: 'between wrap' },
        h('p', { class: 'b' }, r.answer),
        h('div', { class: 'row' }, btn('outline sm', t('ui.add_to_board'), () => addAskToBoard(r)), btn('outline sm', t('ui.analyze'), () => analyze(r.metric.id)))),
      !c.labels?.length ? h('div', { class: 'meta mt8' }, t('ui.no_data_period')) : c.labels.length < 3 && series.length < 2 ? null : chartBox((w, hh) => chart({ w, h: hh, label: r.answer, labels: c.labels, series, kind: c.labels.length < 3 ? 'bar' : 'line', endLabels: true, yfmt: (v) => unit === '%' ? fmtNum(v) + '%' : fmtNum(v) }), 180, 'chart mt8'))
  }
  async function addAskToBoard(r) {
    const d = structuredClone(current())
    const [x, y] = freeSpot(d.panels, 6, 5)
    d.panels.push({ id: '', kind: 'trend', metric: r.metric.id, metrics: [], prop: '', x, y, w: 6, h: 5, opts: { chart: 'line', target: false, values: false, legend: true, by: r.by || '' } })
    if (await saveDash(d)) { toast(t('ui.added'), 'ok'); render(); loadBoard() }
  }

  // ---------- chart notes ----------
  async function explain(p) {
    S.pop = null
    S.explain = { panel: p.id, p, busy: true }
    render()
    try { S.explain.data = await call('explain', { panel: p, ...periodArgs() }) } catch (e) { S.explain.error = e.message }
    S.explain.busy = false
    render()
  }
  function explainText(d) {
    return [d.title, ...(d.summary || []), ...(d.changes || []).map((c) => `${c.text} (${c.value})`), ...(d.evidence || [])].join('\n')
  }
  function viewExplain() {
    const x = S.explain
    const d = x.data
    const p = x.p
    const data = S.board?.panels?.[p.id]
    const parts = [h('div', { class: 'chips' }, h('span', { class: 'chip' }, panelTitle(p, data)), S.board?.range ? h('span', { class: 'chip num' }, rangeText(S.board.range)) : null)]
    if (x.busy) parts.push(h('div', { class: 'meta' }, t('ui.explaining')))
    else if (x.error) parts.push(h('div', {}, errorText({ message: x.error })))
    else if (d) {
      parts.push(h('h3', {}, t('ui.summary')), ...d.summary.map((s) => h('p', { style: 'font-size:13px' }, s)))
      if (d.changes.length) parts.push(h('h3', {}, t('ui.key_changes')), h('div', { class: 'list' }, d.changes.map((c) => h('div', { class: 'li' }, dot(c.tone === 'good' ? 'ok' : c.tone === 'bad' ? 'danger' : ''), h('span', { class: 'grow' }, c.text), h('span', { class: 'meta num' }, c.value)))))
      if (d.evidence.length) parts.push(h('h3', {}, t('ui.evidence')), h('div', { class: 'row wrap' }, d.evidence.map((e) => h('span', { class: 'chip' }, e))))
    }
    return drawer(t('ui.explain_title'), closeExplain, parts, [btn('outline', t('ui.regenerate'), () => explain(p), { disabled: x.busy }), btn('outline', t('ui.copy'), () => copyText(explainText(d)), { disabled: !d })])
  }
  function closeExplain() { S.explain = null; render() }

  // ---------- exports ----------
  async function loadExports() {
    try { S.exports = (await call('exports')).exports } catch {}
    if (S.pop?.kind === 'export') render()
    if (S.exports.some((e) => e.status === 'running')) setTimeout(() => { if (S.pop?.kind === 'export' || S.exports.some((e) => e.status === 'running')) loadExports() }, 1500)
  }
  function exportPop() {
    const d = current()
    const f = S.pop
    if (!f.panel) f.panel = d.panels.find((p) => p.kind !== 'kpi')?.id || d.panels[0]?.id
    const p = d.panels.find((x) => x.id === f.panel)
    return h('div', { class: 'pop', style: 'right:0;top:34px;width:300px', onclick: (e) => e.stopPropagation() },
      h('div', { class: 'grp' }, t('ui.this_dashboard')),
      h('button', { type: 'button', class: 'mi', onclick: () => exportPng(null) }, t('ui.png'), h('span', { class: 'meta' }, t('ui.one_image'))),
      h('button', { type: 'button', class: 'mi', onclick: exportDashCsv }, 'CSV', h('span', { class: 'meta' }, t('ui.panels_zip', { n: d.panels.length }))),
      h('button', { type: 'button', class: 'mi', onclick: () => duplicateDash(d.id) }, t('ui.duplicate_dashboard')),
      h('div', { class: 'sep' }),
      h('div', { class: 'grp' }, t('ui.one_panel')),
      h('div', { class: 'mi' }, h('button', { type: 'button', class: 'btn ghost', style: 'padding:0;color:var(--ink)', onclick: () => p && exportPng(p) }, t('ui.png')),
        select(f.panel, d.panels.map((x) => [x.id, clipText(panelTitle(x, S.board?.panels?.[x.id]), 18)]), (v) => { f.panel = v; render() }, { class: 'sm', style: 'width:150px' })),
      h('button', { type: 'button', class: 'mi', onclick: () => p && exportPanelCsv(p) }, 'CSV'),
      S.exports.length ? [h('div', { class: 'sep' }), h('div', { class: 'grp' }, t('ui.export_history')), S.exports.slice(0, 5).map(exportRow)] : null)
  }
  function exportRow(e) {
    const status = e.status === 'running' ? badge(t('ui.making', { p: e.progress }))
      : e.status === 'failed' ? h('span', { class: 'badge danger', title: errorText({ message: e.error }) }, t('ui.failed'))
      : btn('ghost sm', t('ui.copy_path'), () => copyText(e.path))
    return h('div', { class: 'mi' }, h('span', { class: 'ellipsis', title: e.path || e.name }, `${e.name} ${e.kind.toUpperCase()}`), status)
  }
  async function exportPanelCsv(p) {
    S.pop = null; render()
    try { const r = await call('export_panel_csv', { panel: p, ...periodArgs() }); exportedToast(r.export) } catch (e) { toast(errorText(e)) }
  }
  async function exportDashCsv() {
    try { await call('export_dashboard_csv', { id: current().id, ...periodArgs() }); loadExports() } catch (e) { toast(errorText(e)) }
  }
  function exportedToast(e) { if (e?.status === 'done') toast(t('ui.exported', { path: e.path }), 'ok') }

  /** CSS variables replaced by their values so the SVG draws the same outside the page. */
  function resolveVars(svg) {
    const cs = getComputedStyle(document.documentElement)
    const val = (name) => cs.getPropertyValue(name).trim()
    let out = svg
    for (let i = 0; i < 6 && out.includes('var(--'); i++) out = out.replace(/var\((--[\w-]+)(?:,\s*([^()]*(?:\([^()]*\))?[^()]*))?\)/g, (_, n, fb) => val(n) || (fb ?? '#888'))
    return out
  }
  function panelSvg(p, x, y, w, hh) {
    const data = S.board?.panels?.[p.id] || {}
    const unit = data.metric?.unit || ''
    let s = `<g transform="translate(${x},${y})"><rect x="0.5" y="0.5" width="${w - 1}" height="${hh - 1}" rx="10" style="fill:var(--panel);stroke:var(--line)"/>`
    s += `<text x="16" y="26" style="font-size:13px;font-weight:600;fill:var(--ink)">${esc(clipText(panelTitle(p, data), Math.floor(w / 9)))}</text>`
    if (data.error) return s + `<text x="16" y="56" style="font-size:12px;fill:var(--danger)">${esc(t('ui.query_failed', { error: errorText({ message: data.error }) }))}</text></g>`
    if (p.kind === 'kpi') {
      const [n, u] = splitVal(data.value, unit)
      s += `<text x="16" y="66" style="font-size:26px;font-weight:600;fill:var(--ink)">${esc(n)}<tspan style="font-size:14px;fill:var(--ink2)"> ${esc(u)}</tspan></text>`
      if (S.period.compare !== 'none') s += `<text x="16" y="90" style="font-size:12px;fill:var(--ink)">${esc(deltaText(data.delta, data.delta_kind))} <tspan style="fill:var(--ink2)">${esc(t('ui.vs_prev'))}</tspan></text>`
      if (data.target != null) s += `<text x="16" y="110" style="font-size:12px;fill:var(--ink2)">${esc(t('ui.target_gap', { target: fmtNum(data.target, unit), gap: gapText(data.target_gap, unit) }))}</text>`
      if ((data.spark || []).length > 1 && w > 220) s += `<g transform="translate(${w - 112},44) scale(.48,1)">${spark(data.spark).replace(/<svg[^>]*>|<\/svg>/g, '')}</g>`
      return s + '</g>'
    }
    if (p.kind === 'breakdown') {
      const items = (data.items || []).slice(0, Math.floor((hh - 50) / 24))
      const max = Math.max(...items.map((i) => Math.abs(i.value ?? 0)), 1e-9)
      items.forEach((it, i) => {
        const yy = 50 + i * 24, bw = (w - 200) * Math.abs(it.value ?? 0) / max
        s += `<text x="16" y="${yy + 9}" style="font-size:12px;fill:var(--ink)">${esc(clipText(it.label, 10))}</text><rect x="110" y="${yy}" width="${bw}" height="10" rx="4" style="fill:${i ? 'var(--ink2)' : 'var(--ink)'}"/><text x="${w - 16}" y="${yy + 9}" text-anchor="end" style="font-size:12px;fill:var(--ink)">${esc(fmtNum(it.value, unit))}</text>`
      })
      return s + '</g>'
    }
    if (p.kind === 'table') {
      const rows = (data.rows || []).slice(0, Math.floor((hh - 60) / 24))
      s += `<text x="16" y="52" style="font-size:11px;fill:var(--ink2)">${esc(fieldName(data.prop))}</text><text x="${w - 16}" y="52" text-anchor="end" style="font-size:11px;fill:var(--ink2)">${esc(data.metric?.name)}</text>`
      rows.forEach((r, i) => { s += `<text x="16" y="${76 + i * 24}" style="font-size:12px;fill:var(--ink)">${esc(r.label)}</text><text x="${w - 16}" y="${76 + i * 24}" text-anchor="end" style="font-size:12px;fill:var(--ink)">${esc(fmtNum(r.value, unit))}</text>` })
      return s + '</g>'
    }
    const series = (data.series || []).map((se, i) => ({ name: se.name || data.metric?.name, values: se.values }))
    if (data.labels?.length && series.length) s += `<g transform="translate(8,40)">${chart({ w: w - 16, h: hh - 52, labels: data.labels, series, kind: p.opts?.chart === 'table' ? 'line' : p.opts?.chart, target: data.target, showTarget: !!p.opts?.target, targetLabel: t('ui.target_short', { v: fmtNum(data.target, unit) }), endLabels: true }).replace(/<svg[^>]*>|<\/svg>/g, '')}</g>`
    return s + '</g>'
  }
  async function exportPng(p) {
    S.pop = null; render()
    const d = current()
    const width = 1216, cw = cellW(width)
    const ps = p ? [{ ...p, x: 0, y: 0 }] : d.panels
    const W = p ? Math.max(360, p.w * cw + (p.w - 1) * GAP) : width
    const H = Math.max(...ps.map((q) => (q.y + q.h) * (ROW + GAP) - GAP))
    let svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${W + 48}" height="${H + (p ? 48 : 96)}" viewBox="0 0 ${W + 48} ${H + (p ? 48 : 96)}"><rect width="100%" height="100%" style="fill:var(--bg)"/>`
    if (!p) svg += `<text x="24" y="44" style="font-size:20px;font-weight:600;fill:var(--ink)">${esc(d.name)}</text><text x="${W + 24}" y="44" text-anchor="end" style="font-size:13px;fill:var(--ink2)">${esc(rangeText(S.board?.range))}</text>`
    const top = p ? 24 : 72
    for (const q of ps) svg += panelSvg(q, 24 + q.x * (cw + GAP), top + q.y * (ROW + GAP), p ? W : q.w * cw + (q.w - 1) * GAP, q.h * ROW + (q.h - 1) * GAP)
    svg += '</svg>'
    svg = resolveVars(svg).replace(/font-family:[^;"]*/g, '')
    const font = getComputedStyle(document.body).fontFamily.replace(/"/g, "'")
    svg = svg.replace('<svg ', `<svg style="font-family:${font}" `)
    try {
      const img = new Image()
      const url = URL.createObjectURL(new Blob([svg], { type: 'image/svg+xml' }))
      await new Promise((ok, bad) => { img.onload = ok; img.onerror = bad; img.src = url })
      const canvas = h('canvas', { width: img.width * 2, height: img.height * 2 })
      const ctx = canvas.getContext('2d')
      ctx.scale(2, 2); ctx.drawImage(img, 0, 0)
      URL.revokeObjectURL(url)
      const name = p ? `${panelTitle(p, S.board?.panels?.[p.id])} ${S.board?.range?.from ?? ''}` : `${d.name} ${S.board?.range?.from ?? ''}`
      const r = await call('save_png', { name, data: canvas.toDataURL('image/png') })
      exportedToast(r.export)
      loadExports()
    } catch (e) { toast(errorText(e)) }
  }

  // ---------- records ----------
  const OPS = {
    category: ['in', 'not_in', 'empty', 'not_empty'],
    text: ['contains', 'eq', 'ne', 'empty', 'not_empty'],
    number: ['gt', 'gte', 'lt', 'lte', 'eq', 'avg_gt', 'avg_lt', 'empty'],
    date: ['today', 'this_week', 'last_week', 'this_month', 'last_month', 'last_n_days', 'between', 'empty'],
  }
  const R = () => S.rec
  async function initRecords() {
    const r = R()
    if (!r.object) r.object = S.ov.objects[0]?.id || ''
    loadViews()
    if (!r.fields || r.fields.object !== r.object) await loadFields()
    if (!r.data) loadRecords()
    else render()
  }
  async function loadFields() {
    try { R().fields = await call('fields', { object: R().object }) } catch (e) { R().fields = { fields: [], object: R().object }; toast(errorText(e)) }
    render()
  }
  async function loadViews() {
    try { R().views = (await call('views')).views } catch {}
    render()
  }
  const groupsArg = () => R().groups.filter((g) => g.length)
  async function loadRecords() {
    const r = R()
    r.busy = true; render()
    const args = { object: r.object, groups: groupsArg(), q: r.q, columns: r.columns, sort: r.sort, limit: 25, offset: r.offset }
    try { r.data = await call('records', args); r.error = null } catch (e) { r.data = null; r.error = e.message }
    r.busy = false
    r.checked = new Set()
    render()
    if (r.nl && r.data) {
      try { r.stats = await call('record_stats', { object: r.object, groups: groupsArg(), q: r.q }) } catch { r.stats = null }
      render()
    }
  }
  function changed() { R().dirty = true; R().offset = 0; loadRecords() }
  function fieldInfo(f) { return R().fields?.fields.find((x) => x.field === f) }
  function condText(c) {
    const f = fieldInfo(c.field)
    const vals = c.values || []
    switch (c.op) {
      case 'in': case 'eq': return vals.join(', ')
      case 'not_in': case 'ne': return t('op.not_short', { v: vals.join(', ') })
      case 'contains': return t('op.contains_short', { v: vals[0] ?? '' })
      case 'gt': return t('op.gt_short', { v: vals[0] }); case 'gte': return t('op.gte_short', { v: vals[0] })
      case 'lt': return t('op.lt_short', { v: vals[0] }); case 'lte': return t('op.lte_short', { v: vals[0] })
      case 'avg_gt': return t('op.avg_gt_short', { n: c.n ?? 1 }); case 'avg_lt': return t('op.avg_lt_short', { n: c.n ?? 1 })
      case 'last_n_days': return t('op.last_n_days_short', { n: c.n ?? 7 })
      case 'between': return `${shortDate(vals[0])} ~ ${shortDate(vals[1] || vals[0])}`
      default: return t('op.' + c.op) + (f ? '' : '')
    }
  }
  function viewRecords() {
    const r = R()
    const fields = r.fields?.fields || []
    const left = h('div', {},
      r.views.length ? h('div', { class: 'list' }, r.views.map((v) => h('button', { type: 'button', class: r.view === v.id ? 'sel' : '', onclick: () => openView(v) },
        h('span', { class: 'grow ellipsis' }, v.name), h('span', { class: 'meta num' }, v.count == null ? '' : fmtNum(v.count)))))
        : h('div', { class: 'meta', style: 'padding:6px 2px' }, t('ui.no_views')),
      r.view ? h('div', { class: 'stack mt12' }, btn('outline sm', t('ui.new_view'), newView), btn('ghost sm', t('ui.delete_view'), deleteView)) : null)
    const top = h('form', { class: 'row', onsubmit: (e) => { e.preventDefault(); applyNl() } },
      select(r.object, S.ov.objects.map((o) => [o.id, o.name]), (v) => { r.object = v; r.groups = [[]]; r.columns = null; r.sort = null; r.nl = null; r.view = null; r.data = null; r.offset = 0; r.dirty = false; initRecords() }, { style: 'width:120px;flex:none', 'aria-label': t('ui.object') }),
      h('input', { class: 'grow', value: r.nlText, placeholder: t('ui.nl_filter'), oninput: (e) => { r.nlText = e.target.value }, 'aria-label': t('ui.nl_filter') }),
      btn('outline', r.nlBusy ? t('ui.applying') : t('ui.apply'), null, { type: 'submit', disabled: r.nlBusy }))
    const box = r.nl ? nlBox() : filterBox()
    const sortField = r.sort?.field || ''
    const countRow = h('div', { class: 'between wrap' },
      h('div', { class: 'row' }, h('b', { class: 'num' }, r.data ? t('ui.records_n', { n: r.data.total }) : ''), r.data?.capped ? badge(t('ui.capped')) : null, r.dirty ? badge(t('ui.unsaved')) : null),
      h('div', { class: 'row' }, h('span', { class: 'meta' }, t('ui.sort')),
        select(sortField ? `${sortField}|${r.sort.dir}` : '', [['', t('ui.default_order')], ...fields.flatMap((f) => [[`${f.field}|desc`, t('ui.sort_desc', { name: f.name })], [`${f.field}|asc`, t('ui.sort_asc', { name: f.name })]])], (v) => { const [field, dir] = v.split('|'); r.sort = field ? { field, dir } : null; changed() }, { class: 'sm', style: 'width:180px' })))
    const table = recordsTable(r.data, fields)
    const main = r.nl && r.stats ? h('div', { class: 'split r360 mt8' }, table, statsPanel(r.stats)) : h('div', { class: 'mt8' }, table)
    return [h('div', { class: 'side-layout' }, left, h('div', { class: 'stack g12' }, top, box, h('div', {}, countRow, main)))]
  }
  function filterBox() {
    const r = R()
    const rows = r.groups.map((g, gi) => h('div', { class: 'row wrap' },
      gi > 0 ? h('span', { class: 'joiner' }, t('ui.or')) : null,
      h('span', { class: 'meta', style: 'min-width:44px' }, t('ui.group_n', { n: gi + 1 })),
      g.map((c, ci) => [ci > 0 ? h('span', { class: 'joiner' }, t('ui.and')) : null, condChip(c, gi, ci)]),
      h('div', { class: 'anchor' }, h('button', { type: 'button', class: 'chip add', onclick: (e) => openCond(e, gi, -1) }, t('ui.condition')), S.pop?.kind === 'cond' && S.pop.g === gi && S.pop.c === -1 ? condPop() : null),
      r.groups.length > 1 && !g.length ? btn('ghost sm', t('ui.delete'), () => { r.groups.splice(gi, 1); render() }) : null))
    return h('div', { class: 'filterbox' }, rows, h('div', {}, btn('ghost sm', t('ui.add_group'), () => { r.groups.push([]); render() })))
  }
  function condChip(c, gi, ci) {
    const f = fieldInfo(c.field)
    return h('div', { class: 'anchor' },
      h('span', { class: 'chip' }, h('button', { type: 'button', style: 'border:0;background:none;padding:0;display:inline-flex;gap:6px;color:inherit', onclick: (e) => openCond(e, gi, ci) }, h('span', {}, f?.name ?? c.field), h('b', {}, condText(c))),
        h('button', { type: 'button', class: 'x', 'aria-label': t('ui.delete'), onclick: () => { R().groups[gi].splice(ci, 1); changed() } }, '×')),
      S.pop?.kind === 'cond' && S.pop.g === gi && S.pop.c === ci ? condPop() : null)
  }
  function openCond(e, g, c) {
    e.stopPropagation()
    const cond = c >= 0 ? structuredClone(R().groups[g][c]) : { field: R().fields?.fields[0]?.field || '', op: '', values: [] }
    S.pop = { kind: 'cond', g, c, cond, distinct: null }
    if (!cond.op) cond.op = OPS[fieldInfo(cond.field)?.kind || 'text'][0]
    render()
    loadDistinct()
  }
  async function loadDistinct() {
    const p = S.pop
    const f = fieldInfo(p.cond.field)
    if (f?.kind !== 'category') return
    try { p.distinct = (await call('distinct', { object: R().object, field: f.field, limit: 30 })).values } catch { p.distinct = [] }
    if (S.pop === p) render()
  }
  function condPop() {
    const p = S.pop, c = p.cond
    const f = fieldInfo(c.field)
    const kind = f?.kind || 'text'
    const ops = OPS[kind]
    const val = (i) => c.values?.[i] ?? ''
    let input = null
    if (kind === 'category' && ['in', 'not_in'].includes(c.op)) {
      input = h('div', { style: 'max-height:180px;overflow:auto;display:grid;gap:6px' }, (p.distinct || []).map((d) => h('label', { class: 'row', style: 'font-size:13px' },
        h('input', { type: 'checkbox', checked: c.values.includes(String(d.value)), onchange: (e) => { const v = String(d.value); c.values = e.target.checked ? [...c.values, v] : c.values.filter((x) => x !== v) } }),
        h('span', { class: 'grow ellipsis' }, d.value ?? t('ui.blank')), h('span', { class: 'meta num' }, fmtNum(d.count)))), p.distinct ? null : h('span', { class: 'meta' }, t('ui.loading')))
    } else if (['avg_gt', 'avg_lt', 'last_n_days'].includes(c.op)) {
      input = h('input', { type: 'number', min: '0', step: 'any', value: c.n ?? (c.op === 'last_n_days' ? 7 : 2), oninput: (e) => { c.n = Number(e.target.value) } })
    } else if (c.op === 'between') {
      input = h('div', { class: 'stack' }, h('input', { type: 'date', value: val(0), oninput: (e) => { c.values[0] = e.target.value } }), h('input', { type: 'date', value: val(1), oninput: (e) => { c.values[1] = e.target.value } }))
    } else if (!['empty', 'not_empty', 'today', 'this_week', 'last_week', 'this_month', 'last_month'].includes(c.op)) {
      input = h('input', { type: kind === 'number' ? 'number' : 'text', step: 'any', value: val(0), oninput: (e) => { c.values = [e.target.value] } })
    }
    const apply = () => {
      if (['avg_gt', 'avg_lt', 'last_n_days'].includes(c.op) && c.n == null) c.n = c.op === 'last_n_days' ? 7 : 2
      const needs = !['empty', 'not_empty', 'today', 'this_week', 'last_week', 'this_month', 'last_month', 'avg_gt', 'avg_lt', 'last_n_days'].includes(c.op)
      if (needs && !(c.values || []).filter((x) => String(x).trim()).length) return
      const g = R().groups[p.g]
      if (p.c >= 0) g[p.c] = c; else g.push(c)
      S.pop = null
      changed()
    }
    return h('div', { class: 'pop', style: 'left:0;top:34px;width:280px', onclick: (e) => e.stopPropagation() }, h('div', { class: 'body' },
      h('label', { class: 'meta' }, t('ui.field')),
      select(c.field, (R().fields?.fields || []).map((x) => [x.field, x.name]), (v) => { c.field = v; c.op = OPS[fieldInfo(v)?.kind || 'text'][0]; c.values = []; delete c.n; p.distinct = null; render(); loadDistinct() }),
      h('label', { class: 'meta' }, t('ui.operator')),
      select(c.op, ops.map((o) => [o, t('op.' + o)]), (v) => { c.op = v; c.values = []; delete c.n; render() }),
      input,
      h('div', { class: 'row' }, btn('sm', p.c >= 0 ? t('ui.apply') : t('ui.add'), apply), btn('ghost sm', t('ui.cancel'), () => { S.pop = null; render() }))))
  }
  function nlBox() {
    const r = R()
    const conds = r.groups.flatMap((g, gi) => [gi > 0 ? h('span', { class: 'joiner' }, t('ui.or')) : null, ...g.map((c, ci) => [ci > 0 ? h('span', { class: 'meta' }, t('ui.and')) : null,
      h('span', { class: 'chip' }, h('span', {}, fieldInfo(c.field)?.name ?? c.field), h('b', {}, condText(c)), removeX(t('ui.delete'), () => { r.groups[gi].splice(ci, 1); changed() }))])])
    return h('div', { class: 'filterbox', style: 'justify-items:stretch' }, h('div', { class: 'between' },
      h('div', { class: 'row wrap' }, badge(t('ui.nl_badge'), 'solid'), conds, r.nl.dropped ? h('span', { class: 'meta' }, t('ui.nl_dropped', { n: r.nl.dropped })) : null),
      btn('outline sm', t('ui.edit_as_filter'), () => { r.nl = null; r.stats = null; if (!r.groups.length) r.groups = [[]]; render() })))
  }
  async function applyNl() {
    const r = R()
    const text = r.nlText.trim()
    if (!text || r.nlBusy) return
    r.nlBusy = true; render()
    try {
      const out = await call('nl_filter', { object: r.object, text })
      if (!out.groups.length) { toast(t('ui.nl_none'), 'warn') } else { r.groups = out.groups; r.nl = { text, dropped: out.dropped }; r.view = null; r.dirty = true; r.offset = 0 }
    } catch (e) { toast(errorText(e)) }
    r.nlBusy = false
    if (r.nl) loadRecords(); else render()
  }
  function recordsTable(data, fields) {
    const r = R()
    if (r.error) return empty(errorText({ message: r.error }), null, btn('outline sm', t('ui.retry'), loadRecords))
    if (!data) return loading()
    if (!data.rows.length) return empty(t('ui.no_records'), t('ui.no_records_hint'))
    const name = (c) => fields.find((f) => f.field === c)?.name ?? c
    const kindOf = (c) => fields.find((f) => f.field === c)?.kind
    const all = data.rows.length && data.rows.every((x) => r.checked.has(String(x[data.key])))
    const cell = (c, v) => {
      if (v == null || v === '') return h('td', {}, '')
      const k = kindOf(c)
      if (k === 'number') return h('td', { class: 'r' }, fmtNum(Number(v)))
      if (k === 'date') return h('td', { class: 'num', style: 'white-space:nowrap' }, String(v).slice(5, 16).replace('-', '/'))
      if (c === data.key) return h('td', { class: 'mono', style: 'white-space:nowrap' }, String(v))
      return h('td', { class: 'cut', title: String(v) }, String(v))
    }
    const tableEl = h('div', { class: 'card pad0 scroll-x' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', { style: 'width:40px' }, h('input', { type: 'checkbox', checked: all, onchange: (e) => { data.rows.forEach((x) => e.target.checked ? r.checked.add(String(x[data.key])) : r.checked.delete(String(x[data.key]))); render() }, 'aria-label': t('ui.select_all') })),
        data.columns.map((c) => h('th', { class: kindOf(c) === 'number' ? 'r' : '' }, name(c)))),
      data.rows.map((x) => h('tr', { class: r.checked.has(String(x[data.key])) ? 'sel' : '' },
        h('td', {}, h('input', { type: 'checkbox', checked: r.checked.has(String(x[data.key])), onchange: (e) => { e.target.checked ? r.checked.add(String(x[data.key])) : r.checked.delete(String(x[data.key])); render() } })),
        data.columns.map((c) => cell(c, x[c]))))))
    const from = data.total ? r.offset + 1 : 0, to = r.offset + data.rows.length
    return h('div', {}, tableEl, h('div', { class: 'between mt12' }, h('span', { class: 'meta num' }, t('ui.page', { from, to, total: data.total })),
      h('div', { class: 'row' }, btn('outline sm', t('ui.prev'), () => { r.offset = Math.max(0, r.offset - 25); loadRecords() }, { disabled: r.offset === 0 }),
        btn('outline sm', t('ui.next'), () => { r.offset += 25; loadRecords() }, { disabled: to >= data.total }))))
  }
  function statsPanel(st) {
    const items = st.items.map((i) => ({ label: i.value || t('ui.blank'), value: i.count }))
    if (st.other > 0) items.push({ label: t('ui.other'), value: st.other, other: true })
    return h('div', { class: 'card stack g12' },
      st.by ? h('div', { class: 'between' }, h('h3', {}, t('ui.by_field', { name: st.by_name })), h('span', { class: 'meta num' }, fmtNum(st.total))) : null,
      st.by ? hbars(items) : null,
      st.days.length ? [h('h3', { class: 'mt8' }, t('ui.by_day')), chartBox((w) => vbars(st.days, w, 110), 110, 'chartbox')] : null,
      st.sample ? h('span', { class: 'meta' }, t('ui.sample', { n: 1000 })) : null)
  }
  function columnsPop() {
    const r = R()
    const fields = r.fields?.fields || []
    const cur = new Set(r.columns || r.data?.columns || fields.map((f) => f.field))
    return h('div', { class: 'pop', style: 'right:0;top:34px;width:240px;max-height:360px;overflow:auto', onclick: (e) => e.stopPropagation() },
      h('div', { class: 'body' }, fields.map((f) => h('label', { class: 'row', style: 'font-size:13px' },
        h('input', { type: 'checkbox', checked: cur.has(f.field), onchange: (e) => { e.target.checked ? cur.add(f.field) : cur.delete(f.field); r.columns = fields.map((x) => x.field).filter((x) => cur.has(x)); changed() } }), f.name))))
  }
  function viewNamePop() {
    const f = { name: '' }
    return h('form', { class: 'pop', style: 'right:0;top:34px;width:260px', onclick: (e) => e.stopPropagation(), onsubmit: (e) => { e.preventDefault(); saveView(f.name) } },
      h('div', { class: 'body' }, h('label', { class: 'meta' }, t('ui.view_name')), h('input', { maxlength: 60, oninput: (e) => { f.name = e.target.value } }), btn('sm', t('ui.save'), null, { type: 'submit' })))
  }
  async function saveView(name) {
    const r = R()
    const old = r.views.find((v) => v.id === r.view)
    const view = { id: old?.id, name: name ?? old?.name, object: r.object, groups: groupsArg(), columns: r.columns, sort: r.sort, q: r.q }
    if (!view.name?.trim()) return
    try { const out = await call('save_view', { view }); r.view = out.view.id; r.dirty = false; S.pop = null; toast(t('ui.saved'), 'ok'); loadViews() } catch (e) { toast(errorText(e)) }
  }
  function openView(v) {
    const r = R()
    Object.assign(r, { view: v.id, object: v.object, groups: v.groups?.length ? structuredClone(v.groups) : [[]], columns: v.columns, sort: v.sort, q: v.q || '', nl: null, stats: null, dirty: false, offset: 0, data: null })
    initRecords()
  }
  function newView() { Object.assign(R(), { view: null, groups: [[]], columns: null, sort: null, q: '', nl: null, dirty: false, offset: 0 }); loadRecords() }
  async function deleteView() {
    const r = R(), v = r.views.find((x) => x.id === r.view)
    if (!v || !(await confirmAsk(t('ui.delete_view_q', { name: v.name }), t('ui.delete')))) return
    try { await call('delete_view', { id: v.id }); newView(); loadViews() } catch (e) { toast(errorText(e)) }
  }
  async function exportRecords() {
    const r = R()
    const name = r.views.find((v) => v.id === r.view)?.name || objectOf(r.object)?.name || 'records'
    try { await call('export_records_csv', { object: r.object, groups: groupsArg(), q: r.q, columns: r.columns ?? r.data?.columns, sort: r.sort, name }); toast(t('ui.export_started'), 'ok') } catch (e) { toast(errorText(e)) }
  }

  // ---------- analysis ----------
  const A = () => S.an
  async function loadAnalysis() {
    const a = A()
    if (!a.metric) a.metric = S.ov.metrics[0]?.id
    if (!a.metric) return
    a.busy = true; render()
    try { a.data = await call('analyze', { metric: a.metric, ...periodArgs() }); a.error = null } catch (e) { a.data = null; a.error = e.message }
    a.busy = false; a.sel = 0; a.drill = a.data?.drill || null; a.agg = null
    render()
    if (!a.data) return
    loadRecordCount()
    const key = a.metric + JSON.stringify(S.period)
    if (a.summaryKey !== key) { a.summaryKey = key; loadSummary() }
    if (a.mode === 'agg') loadAgg()
  }
  function analysisGroups() {
    const d = A().data
    const conds = (d.filters || []).map((f) => ({ field: f.field, op: f.op, values: f.values }))
    if (d.time) conds.push({ field: d.time, op: 'between', values: [d.range.from, d.range.to] })
    return [conds]
  }
  async function loadRecordCount() {
    const a = A()
    try { a.recCount = (await call('records', { object: a.data.object, groups: analysisGroups(), limit: 1 })).total } catch { a.recCount = null }
    render()
  }
  async function loadSummary() {
    const a = A()
    a.summary = { busy: true }; render()
    try { a.summary = await call('analysis_summary', { metric: a.metric, ...periodArgs() }) } catch (e) { a.summary = { error: e.message } }
    render()
  }
  async function loadAgg() {
    const a = A()
    if (!a.aggProp) a.aggProp = a.data.props[0]?.field || ''
    if (!a.aggProp) return
    try { a.agg = await call('panel', { panel: { id: 'agg', kind: 'table', metric: a.metric, prop: a.aggProp, metrics: [], x: 0, y: 0, w: 12, h: 4, opts: {} }, ...periodArgs() }) } catch (e) { a.agg = { error: e.message } }
    render()
  }
  async function pickDrill(i) {
    const a = A(), row = a.data.contributions[i]
    a.sel = i; render()
    try { a.drill = await call('drill', { metric: a.metric, prop: row.prop, value: row.value, ...periodArgs() }) } catch { a.drill = null }
    render()
  }
  function viewAnalysis() {
    const a = A()
    if (a.error) return [empty(errorText({ message: a.error }), null, btn('outline sm', t('ui.retry'), loadAnalysis))]
    const d = a.data
    if (!d) return [loading()]
    const modes = seg(a.mode, [['trend', t('mode.trend')], ['summary', t('mode.summary')], ['agg', t('mode.agg')]], (v) => { a.mode = v; render(); if (v === 'agg' && !a.agg) loadAgg() })
    const unit = d.metric.unit || ''
    const k = d.kpi
    const cmp = d.compare !== 'none'
    const stat = (name, ...value) => h('div', { class: 'stat' }, h('div', { class: 'k' }, name), h('div', { class: 'v' }, value))
    const toned = (tn, text) => h('span', { class: 'row', style: 'gap:6px' }, toneDot(tn), text)
    const [n, u] = splitVal(k.value, unit)
    const headStats = h('div', { class: 'between wrap', style: 'align-items:flex-start' }, h('div', { class: 'stats' },
      stat(d.metric.name, n, h('small', {}, u)),
      cmp ? stat(t(d.compare === 'year' ? 'ui.vs_year' : 'ui.vs_prev'), toned(k.tone, deltaText(k.delta, k.delta_kind))) : null,
      k.target != null ? stat(t('ui.vs_target'), toned(tone(k.target_gap, d.metric.good_direction), gapText(k.target_gap, unit))) : null,
      d.extra ? stat(d.extra.metric.name, fmtNum(d.extra.value, d.extra.metric.unit)) : null), modes)
    let mainCard
    if (a.mode === 'summary') {
      const vals = (d.chart.values.slice(d.chart.band)).filter((v) => v != null)
      const rowsS = [[t('ui.current_value'), fmtNum(k.value, unit)], cmp ? [t('ui.prev_value'), fmtNum(k.prev, unit)] : null, cmp ? [t('ui.change'), deltaText(k.delta, k.delta_kind)] : null,
        k.target != null ? [t('ui.target'), fmtNum(k.target, unit)] : null, vals.length ? [t('ui.max_point'), fmtNum(Math.max(...vals), unit)] : null, vals.length ? [t('ui.min_point'), fmtNum(Math.min(...vals), unit)] : null,
        vals.length ? [t('ui.avg_point'), fmtNum(vals.reduce((x, y) => x + y, 0) / vals.length, unit)] : null, [t('ui.period'), rangeText(d.range)], cmp && d.cmp ? [t('ui.compare_period'), rangeText(d.cmp)] : null].filter(Boolean)
      mainCard = h('div', { class: 'card' }, headStats, h('table', { class: 'tbl mt12' }, rowsS.map(([x, y]) => h('tr', {}, h('td', { class: 'muted' }, x), h('td', { class: 'r' }, y)))))
    } else if (a.mode === 'agg') {
      const by = select(a.aggProp, d.props.map((p) => [p.field, p.name]), (v) => { a.aggProp = v; a.agg = null; render(); loadAgg() }, { class: 'sm', style: 'width:140px', 'aria-label': t('ui.property') })
      mainCard = h('div', { class: 'card' }, headStats, h('div', { class: 'mt12' }, by),
        !a.agg ? loading() : a.agg.error ? h('div', { class: 'mt12' }, errorText({ message: a.agg.error }))
          : h('table', { class: 'tbl mt8' }, h('tr', {}, h('th', {}, fieldName(a.aggProp, d.object)), h('th', { class: 'r' }, t('ui.this_period')), cmp ? h('th', { class: 'r' }, t('ui.change_rate')) : null),
            a.agg.rows.map((r) => h('tr', {}, h('td', {}, r.label || t('ui.blank')), h('td', { class: 'r' }, fmtNum(r.value, unit)), cmp ? h('td', { class: 'r' }, deltaCell(r.change, d.metric.good_direction)) : null))))
    } else {
      const ch = d.chart
      const has = ch.values.some((v) => v != null)
      mainCard = h('div', { class: 'card' }, headStats,
        has ? chartBox((w, hh) => chart({ w, h: hh, labels: ch.labels, label: d.metric.name, series: [{ name: d.metric.name, values: ch.values }], kind: 'area', band: ch.band, target: ch.target, showTarget: ch.target != null, targetLabel: t('ui.target_short', { v: fmtNum(ch.target, unit) }), yfmt: (v) => unit === '%' ? fmtNum(v) + '%' : fmtNum(v) }), 220, 'chart mt12')
          : h('div', { class: 'mt12' }, empty(t('ui.no_data_period'), t('ui.no_data_hint'), btn('outline sm', t('ui.open_data'), openData))))
    }
    const rows = d.contributions || []
    const maxAbs = Math.max(...rows.map((r) => Math.abs(r.contrib)), 1e-9)
    const contribCard = !cmp ? null : h('div', { class: 'card pad0' },
      h('div', { class: 'between', style: 'padding:8px 12px' }, h('h3', {}, t('ui.drivers')), d.cmp ? h('span', { class: 'meta num' }, t('ui.versus', { range: rangeText(d.cmp) })) : null),
      rows.length ? h('div', { class: 'scroll-x' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('ui.property')), h('th', {}, t('ui.value')), h('th', { style: 'width:260px' }, unit === '%' ? t('ui.contrib_pp') : t('ui.contrib')), h('th', { class: 'r' }, t('ui.this_period')), h('th', { class: 'r' }, t('ui.prev_period'))),
        rows.map((r, i) => h('tr', { class: 'click' + (i === a.sel ? ' sel' : ''), onclick: () => pickDrill(i) },
          h('td', { class: 'muted' }, r.prop_name), h('td', {}, h('b', {}, r.value || t('ui.blank'))),
          h('td', {}, h('div', { class: 'row' }, h('div', { class: 'ctrb' }, h('div', { class: 'axis' }), h('div', { class: r.contrib >= 0 ? 'pos' : 'neg', style: `width:${(Math.abs(r.contrib) / maxAbs * 50).toFixed(1)}%` })),
            h('span', { class: 'num', style: 'width:56px;text-align:right' }, signed(r.contrib)))),
          h('td', { class: 'r' }, fmtNum(r.cur, unit)), h('td', { class: 'r' }, fmtNum(r.prev, unit))))))
        : h('div', { class: 'meta', style: 'padding:0 12px 12px' }, t('ui.no_drivers')))
    const sum = a.summary
    const side = h('div', { class: 'stack g12' },
      h('div', { class: 'card stack' }, h('div', { class: 'between' }, h('h3', {}, t('ui.ai_summary')), btn('ghost sm', t('ui.regenerate'), loadSummary, { disabled: sum?.busy })),
        !sum || sum.busy ? h('span', { class: 'meta' }, t('ui.explaining')) : sum.error ? h('span', { class: 'meta' }, errorText({ message: sum.error }))
          : h('ul', { class: 'lines' }, sum.lines.map((l) => h('li', {}, l)))),
      a.drill?.items?.length ? h('div', { class: 'card stack g12' }, h('div', { class: 'between' }, h('h3', { class: 'ellipsis' }, t('ui.inside', { value: a.drill.value })), h('span', { class: 'meta' }, t('ui.top_n', { n: a.drill.items.length }))),
        h('span', { class: 'meta' }, t('ui.split_by', { by: a.drill.by_name })), hbars(a.drill.items.map((i) => ({ label: i.label || t('ui.blank'), value: i.value })), unit)) : null,
      h('div', { class: 'card stack' }, h('h3', {}, t('ui.next_steps')),
        btn('outline full sm', a.recCount == null ? t('ui.see_records') : t('ui.see_records_n', { n: a.recCount }), openAnalysisRecords),
        btn('outline full sm', t('ui.make_alert'), () => alerts.newRule(a.metric)),
        btn('outline full sm', t('ui.get_actions'), () => assist.about(a.metric))))
    return [h('div', { class: 'split r360' }, h('div', { class: 'stack g12' }, mainCard, a.mode === 'trend' ? contribCard : null), side)]
  }
  function openAnalysisRecords() {
    const d = A().data
    Object.assign(S.rec, { object: d.object, groups: analysisGroups(), view: null, nl: null, dirty: true, offset: 0, data: null, columns: null, sort: null })
    app.open('why', 'records')
  }
  async function addAnalysisToBoard() {
    const d = structuredClone(current())
    const [x, y] = freeSpot(d.panels, 3, 2)
    d.panels.push({ id: '', kind: 'kpi', metric: A().metric, metrics: [], prop: '', x, y, w: 3, h: 2, opts: { chart: 'line', target: false, values: false, legend: true, by: '' } })
    if (await saveDash(d)) toast(t('ui.added'), 'ok')
  }
  async function exportAnalysis() {
    try { const r = await call('export_panel_csv', { panel: { id: 'a', kind: 'trend', metric: A().metric, metrics: [], prop: '', x: 0, y: 0, w: 6, h: 5, opts: { chart: 'line', by: '' } }, ...periodArgs() }); exportedToast(r.export) } catch (e) { toast(errorText(e)) }
  }

  // ---------- Today view ----------
  async function loadToday() {
    try { S.today = await call('today') } catch (e) { S.today = { error: e.message, cards: [] } }
    render()
  }
  function viewToday() {
    const d = S.today
    const openApp = () => go({ screen: 'plugin', key: 'customer_service' })
    if (!d) return loading()
    if (d.error || !d.cards.length) return empty(d.error ? errorText({ message: d.error }) : t('ui.no_pins'), d.error ? null : t('ui.no_pins_hint'), btn('outline sm', t('ui.open_app'), openApp))
    return [h('div', { class: 'between' }, h('h2', {}, raw('view.metrics')), h('span', { class: 'meta num' }, rangeText(d.range))),
      h('div', { class: 'today-row mt8' }, d.cards.map((c) => h('button', { type: 'button', class: 'panel static' + (c.empty ? ' nodata' : ''), onclick: openApp },
        h('div', { class: 'ph' }, h('span', { class: 'name ellipsis' }, c.metric?.name)),
        c.error ? h('div', { class: 'body' }, h('span', { class: 'meta' }, t('ui.query_failed', { error: errorText({ message: c.error }) }))) : kpiBody(c, c.metric?.unit || ''))))]
  }

  // ---------- the tabs ----------
  const popButton = (cls, label, kind, body, extra) => h('div', { class: 'anchor' }, btn(cls, label, (e) => openPop(kind, e), extra), S.pop?.kind === kind && S.pop.at === 'head' ? body() : null)
  function boardActions() {
    if (!S.ov?.metrics.length) return []
    if (S.edit) {
      return [h('span', { class: 'meta' }, t('ui.editing')), popButton('outline', t('ui.add_panel'), 'add', addPop),
        btn('outline', t('ui.undo'), undo, { disabled: !S.undo.length }), btn('', t('ui.done'), finishEdit)]
    }
    return [btn('outline', t('ui.edit'), startEdit, { disabled: !current() }), popButton('outline', t('ui.export'), 'export', exportPop, { disabled: !current() })]
  }
  const noMetrics = () => empty(t('ui.no_metrics'), S.ov.error ? errorText({ message: S.ov.error }) : t('ui.no_metrics_hint'), btn('', t('ui.connect_data'), openData))
  function viewWhy() {
    const subs = [['analysis', t('ui.tab_analysis')], ['records', t('ui.tab_records')]]
    if (!S.ov) return { body: loading() }
    if (!S.ov.metrics.length) return { body: noMetrics() }
    const onRecords = S.tab === 'records'
    return {
      subs, sub: S.tab,
      actions: onRecords
        ? [popButton('outline', t('ui.columns'), 'cols', columnsPop), btn('outline', t('ui.export_csv'), exportRecords, { disabled: !S.rec.data?.total }),
          S.rec.view ? btn('', t('ui.save_view'), () => saveView()) : popButton('', t('ui.save_view'), 'view', viewNamePop)]
        : [btn('outline', t('ui.add_to_board'), addAnalysisToBoard, { disabled: !S.an.data }), btn('outline', t('ui.export_csv'), exportAnalysis, { disabled: !S.an.data })],
      tools: onRecords ? null : [select(S.an.metric, S.ov.metrics.map((m) => [m.id, m.name]), (v) => { S.an.metric = v; loadAnalysis() }, { class: 'sm auto', 'aria-label': t('ui.metric') }), periodBar(loadAnalysis)],
      body: onRecords ? viewRecords() : viewAnalysis(),
    }
  }

  document.addEventListener('click', () => { if (S.pop) { S.pop = null; render() } })
  document.addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === 'z' && S.edit && app.shows('board') && !['INPUT', 'SELECT', 'TEXTAREA'].includes(e.target.tagName)) { e.preventDefault(); undo() }
  })
  let resizeTimer
  window.addEventListener('resize', () => { clearTimeout(resizeTimer); resizeTimer = setTimeout(() => { byId('grid')?._layout?.(); redrawAll() }, 120) })
  function escape() {
    if (S.pop) S.pop = null
    else if (S.explain) S.explain = null
    else return
    render()
  }
  /** Things a timed refresh would throw away. */
  const editing = () => S.edit || S.pop
  return { S, refresh, open, analyze, ask, askView, chart, chartBox, drawCharts, redrawAll, boardActions, noMetrics, viewBoard, viewWhy, viewExplain, viewToday, loadToday, periodBar, loadBoard, escape, editing }
})()
