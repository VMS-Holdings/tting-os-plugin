// Conversations from help desks and call logs: the overview questions, VOC, agents, staffing, quality and connections.
const cx = (() => {
  const { t, call, errorText } = scope('cx')
  const S = {
    ov: null, sum: null, voc: null, kw: null, ag: null, staff: null, qa: null, conn: null, tpl: null, people: null,
    vocTab: 'types', agTab: 'people', axis: 'q_type', sort: 'surge', channel: '', grain: 'week',
    open: null, list: null, drawer: null, qaDraft: null, setDraft: null, peek: null, busy: '', edit: null,
    tk: null, tkRules: null, tkDraft: null, tkTab: 'rules',
    box: null, state: 'reply', limit: 100, sel: '', task: null, detail: false,
    agAff: '', agFlag: '', agSort: 'tickets', agDesc: true,
  }
  const CHANNELS = ['chat', 'kakao', 'email', 'phone', 'web', 'other']
  const CONNECTORS = ['channeltalk', 'zendesk', 'freshdesk']
  const SCHEDULES = ['5m', '15m', 'hourly']
  const AXES = ['q_type', 'service_type', 'customer_type']
  const PARTS = ['voc_top', 'keywords', 'ltv', 'staffing', 'long_voc', 'agents', 'quotes', 'qa_fail']

  const period = () => {
    const p = board.S.period
    return { preset: p.grain === 'hour' ? 'today' : p.preset, from: p.from, to: p.to, compare: p.compare === 'none' ? 'previous' : p.compare }
  }
  const args = (extra = {}) => ({ ...period(), channel: S.channel || undefined, ...extra })
  const has = () => (S.ov?.tickets ?? 0) > 0

  // ---------- formats ----------
  const min = (v) => v == null ? '-' : fmtNum(Math.round(v * 10) / 10, t('unit.min'))
  const hours = (v) => v == null ? '-' : fmtNum(Math.round(v / 6) / 10, t('unit.hour'))
  const rate = (v) => v == null ? '-' : fmtNum(Math.round(v * 10) / 10) + '%'
  const money = (v) => v == null ? '-' : fmtNum(Math.round(v), t('unit.money'))
  const score = (v) => v == null ? '-' : fmtNum(Math.round(v * 10) / 10)
  const shortDay = (d) => d ? `${Number(d.slice(5, 7))}/${Number(d.slice(8, 10))}` : ''
  const rangeLabel = (r) => r ? `${shortDay(r.from)} ~ ${shortDay(r.to)}` : ''
  /** Change against the previous period, with the side that is good marked. */
  function change(v, good = 'up') {
    if (v == null || !isFinite(v)) return h('span', { class: 'meta num' }, '-')
    const bad = good === 'up' ? v < 0 : v > 0
    return h('span', { class: 'delta' + (Math.abs(v) >= 0.05 ? '' : ' muted') }, Math.abs(v) >= 0.05 ? dot(bad ? 'danger' : 'ok') : null, pct(v))
  }
  const bandTag = (st) => st?.needs_input?.length ? btn('outline sm', t('ui.need_minutes'), () => app.open('agents', 'staffing')) : st?.occupancy == null ? badge('-') : st.partial ? badge(`${Math.round(st.occupancy)}% ${t('ui.period_' + st.partial)}`) : badge(`${Math.round(st.occupancy)}% ${t('band.' + st.band)}`, st.tone)
  const periodTag = (tag) => tag ? badge(t('ui.period_' + tag), 'warn') : null
  const ltvTip = (l) => l ? t('formula.ltv_n', { churned: fmtNum(l.churned), watching: fmtNum(l.watching ?? 0), days: fmtNum(l.days ?? 90) }) : t('formula.ltv')
  const chanName = (c) => t('channel.' + (c || 'other'))
  const tip = (text, ...children) => h('span', { title: text, class: 'tip' }, children)

  async function load(fn) {
    try { return await fn() } catch (e) { toast(errorText(e)); return null }
  }

  // ---------- reading ----------
  async function refreshOv() { S.ov = await load(() => call('overview')) ?? S.ov }
  async function refreshNow() {
    await refreshOv()
    if (has()) {
      const [sum, tk] = await Promise.all([load(() => call('summary', args())), load(() => call('auto_tasks', { limit: 1 }))])
      S.sum = sum
      S.tk = tk ?? S.tk
    }
    app.render('cx')
  }
  async function refreshVoc() {
    await refreshOv()
    if (!has()) return app.render('cx')
    if (S.vocTab === 'types') S.voc = await load(() => call('voc', args({ axis: S.axis, sort: S.sort })))
    else S.kw = await load(() => call('keywords', args()))
    app.render('cx')
  }
  async function refreshAgents() {
    await refreshOv()
    if (S.agTab === 'people' && has()) S.ag = await load(() => call('agents', args()))
    if (S.agTab === 'staffing' && has()) S.staff = await load(() => call('staffing', { grain: S.grain }))
    if (S.agTab === 'qa') { S.qa = await load(() => call('qa_criteria')); if (!S.qaDraft && S.qa) S.qaDraft = structuredClone(S.qa.criteria) }
    app.render('cx')
  }
  async function refreshData(sub) {
    await refreshOv()
    if (sub === 'connect') {
      const [c, p] = await Promise.all([load(() => call('connectors')), load(() => call('people'))])
      S.conn = c ?? S.conn
      S.people = p ?? S.people
    }
    if (sub === 'template') {
      S.tpl = await load(() => call('template'))
      if (S.tpl && !S.setDraft) S.setDraft = structuredClone(S.tpl.settings)
    }
    app.render('cx')
  }

  // ---------- the overview ----------
  function noData() {
    return empty(t('ui.no_tickets'), t('ui.no_tickets_hint'), btn('outline sm', t('ui.connect'), () => app.open('data', 'connect')))
  }
  function card(title, body, foot) {
    return h('div', { class: 'card stack q' }, h('div', { class: 'k' }, title), body, foot ? h('div', { class: 'meta' }, foot) : null)
  }
  function topList(rows, value) {
    if (!rows?.length) return h('div', { class: 'meta' }, '-')
    return h('div', { class: 'stack g4' }, rows.map((r) => h('button', { type: 'button', class: 'qrow', onclick: () => openType(r.value) },
      h('span', { class: 'ellipsis grow' }, r.value || t('ui.unclassified')), h('span', { class: 'num' }, value(r)))))
  }
  function openType(value) {
    S.axis = 'q_type'
    S.vocTab = 'types'
    S.open = value
    app.open('voc')
    loadList({ types: [['q_type', value]], inbound_only: true })
  }
  function actionLine(a) {
    const vars = { type: a.value ?? '', n: fmtNum(a.n ?? 0), delta: pct(a.delta), pct: rate(a.occupancy), gap: String(Math.abs(a.gap ?? 0)), loss: money(a.loss), hours: hours((a.hours ?? 0) * 60) }
    const go = { surge: () => openType(a.value), long: () => openType(a.value), ltv: () => openType(a.value), hire: () => app.open('agents', 'staffing'), cut: () => app.open('agents', 'staffing'), qa_low: () => app.open('agents', 'people') }[a.kind]
    return h('div', { class: 'li' }, dot(a.kind === 'hire' || a.kind === 'surge' ? 'danger' : 'warn'), h('span', { class: 'grow' }, t('action.' + a.kind, vars)), btn('outline sm', t('ui.see'), go))
  }
  /** Five questions over the screen's period, then up to three things to do. */
  function viewNowTop() {
    if (!S.ov) return null
    if (!has()) return h('div', { class: 'mb16' }, noData())
    const s = S.sum
    if (!s) return loading()
    const cur = s.inbound.cur
    const ch = s.inbound.channels.filter((c) => c.n).map((c) => `${chanName(c.channel)} ${fmtNum(c.n)}`).join(', ')
    const costTip = t('formula.cost', { cost: money(s.labor_cost), minutes: fmtNum(s.work_minutes) })
    return h('div', { class: 'stack g12 mb16' },
      flowLine(),
      aiLine(),
      taskLine(),
      s.period_tag ? h('div', { class: 'row' }, periodTag(s.period_tag)) : null,
      h('div', { class: 'qgrid' },
        card(t('q.volume'), h('div', { class: 'row' }, h('span', { class: 'big num' }, fmtNum(cur.inbound)), change(s.inbound.delta.inbound, 'down')), ch || null),
        card(t('q.types'), topList(s.categories, (r) => fmtNum(r.cur.inbound))),
        card(tip(costTip, t('q.long')), topList(s.long, (r) => hours(r.cur.handle_total))),
        card(t('q.ltv'), s.has_orders ? topList(s.ltv, (r) => h('span', { title: ltvTip(r.ltv), class: 'tip' }, money(r.ltv?.loss))) : h('div', { class: 'stack g4' }, h('div', { class: 'meta' }, t('ui.no_orders')), btn('outline sm', t('ui.import_orders'), () => app.open('data', 'connect')))),
        card(t('q.agents'), h('div', { class: 'stack g4' },
          h('div', { class: 'row wrap' }, tip(t('formula.occupancy'), bandTag(s.staffing)), s.staffing_range ? h('span', { class: 'meta num' }, rangeLabel(s.staffing_range)) : null, s.staffing.gap ? badge(t(s.staffing.gap > 0 ? 'ui.short_n' : 'ui.extra_n', { n: Math.abs(s.staffing.gap) }), s.staffing.gap > 0 ? 'danger' : 'warn') : null),
          s.agents.top ? h('div', { class: 'meta' }, t('ui.top_bottom', { top: s.agents.top.name, top_n: fmtNum(s.agents.top.n), low: s.agents.bottom?.name ?? '-', low_n: fmtNum(s.agents.bottom?.n ?? 0) })) : null,
          s.agents.qa_low ? h('div', { class: 'meta' }, t('ui.qa_low_n', { n: s.agents.qa_low })) : null))),
      s.actions.length ? [sec(t('ui.actions'), s.actions.length), h('div', { class: 'list' }, s.actions.map(actionLine))] : null)
  }

  // ---------- VOC ----------
  function channelPick() {
    return select(S.channel, [['', t('ui.all_channels')], ...CHANNELS.map((c) => [c, chanName(c)])], (v) => { S.channel = v; reload() }, { class: 'sm auto', 'aria-label': t('ui.channel') })
  }
  function trend(vals) {
    if (!vals?.length) return ''
    const w = 80, ht = 20, max = Math.max(...vals, 1), n = Math.max(vals.length - 1, 1)
    const pts = vals.map((v, i) => `${(i * w / n).toFixed(1)},${(ht - 2 - v / max * (ht - 4)).toFixed(1)}`).join(' ')
    return h('span', { class: 'trend', html: `<svg viewBox="0 0 ${w} ${ht}" width="${w}" height="${ht}" aria-hidden="true"><polyline points="${pts}" style="fill:none;stroke:var(--ink2);stroke-width:1.5"/></svg>` })
  }
  function viewTypes() {
    const v = S.voc
    if (!v) return loading()
    const costTip = t('formula.cost', { cost: money(v.labor_cost), minutes: fmtNum(v.work_minutes) })
    const head = h('tr', {}, h('th', {}, t('col.type')), h('th', { class: 'r' }, t('col.tickets')), h('th', { class: 'r' }, t('col.share')), h('th', { class: 'r' }, t('col.change')),
      h('th', { class: 'r' }, t('col.handle')), h('th', { class: 'r' }, t('col.handle_total')), h('th', { class: 'r', title: costTip }, t('col.cost_total')),
      h('th', { class: 'r' }, t('col.angry')), v.has_orders ? h('th', { class: 'r', title: t('formula.ltv') }, t('col.ltv')) : null, h('th', {}, t('col.trend')))
    const rows = v.rows.map((r) => h('tr', { class: 'click' + (S.open === r.value ? ' sel' : ''), onclick: () => { S.open = r.value; loadList({ types: [[S.axis, r.value]], inbound_only: true }) } },
      h('td', { class: 'cut' }, h('b', {}, r.value)),
      h('td', { class: 'r' }, fmtNum(r.cur.inbound)), h('td', { class: 'r' }, rate(r.share)), h('td', { class: 'r' }, change(r.delta, 'down')),
      h('td', { class: 'r' }, min(r.cur.handle)), h('td', { class: 'r' }, hours(r.cur.handle_total)), h('td', { class: 'r', title: costTip }, money(r.cur.cost_total)),
      h('td', { class: 'r' }, rate(r.cur.angry_rate)), v.has_orders ? h('td', { class: 'r', title: ltvTip(r.ltv) }, r.ltv ? money(r.ltv.loss) : '-') : null,
      h('td', {}, trend(r.trend))))
    return [
      h('div', { class: 'row wrap mb8' },
        seg(S.axis, AXES.map((a) => [a, t('axis.' + a)]), (a) => { S.axis = a; S.open = null; S.list = null; reload() }),
        select(S.sort, ['surge', 'tickets', 'handle', ...(v.has_orders ? ['ltv'] : [])].map((k) => [k, t('sort.' + k)]), (k) => { S.sort = k; reload() }, { class: 'sm auto', 'aria-label': t('ui.sort') }),
        channelPick(), v.unclassified ? badge(t('ui.unclassified_n', { n: v.unclassified }), 'warn') : null),
      v.rows.length ? h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' }, head, rows))
        : empty(t('ui.no_types'), t('ui.no_types_hint'), btn('outline sm', t('ui.edit_types'), () => app.open('data', 'template'))),
      viewList(),
    ]
  }
  async function loadList(filter) {
    S.list = { filter, total: null, rows: [] }
    app.render('cx')
    const r = await load(() => call('tickets', args({ ...filter, limit: 30 })))
    if (r && S.list?.filter === filter) { S.list = { filter, ...r }; app.render('cx') }
  }
  function ticketRow(r) {
    return h('button', { type: 'button', onclick: () => openTicket(r.id) },
      h('span', { class: 'meta num', style: 'width:72px;flex:none' }, when(r.at)),
      badge(chanName(r.channel)), r.angry ? badge(t('ui.angry'), 'danger') : null,
      h('span', { class: 'grow ellipsis' }, r.summary || '-'),
      h('span', { class: 'meta ellipsis', style: 'max-width:96px' }, r.agent || ''),
      r.qa != null ? badge(t('ui.qa_n', { n: Math.round(r.qa) }), r.qa < (S.ov?.settings.qa_low ?? 75) ? 'warn' : '') : null)
  }
  function viewList() {
    const l = S.list
    if (!l) return null
    const title = l.filter.types?.[0]?.[1] ?? l.filter.title ?? ''
    return [sec(title, l.total, btn('ghost sm', raw('shell.close'), () => { S.list = null; S.open = null; app.render('cx') })),
      l.total == null ? loading() : l.rows.length ? h('div', { class: 'list' }, l.rows.map(ticketRow)) : empty(t('ui.no_list'))]
  }
  function viewKeywords() {
    const k = S.kw
    if (!k) return loading()
    const tipText = t('formula.spike', { pct: fmtNum(k.spike_pct), n: fmtNum(k.spike_min) })
    return [
      h('div', { class: 'row wrap mb8' }, channelPick(), h('span', { class: 'meta num' }, rangeLabel(k.range)), h('span', { class: 'meta num' }, `${t('col.before')} ${rangeLabel(k.prev)}`)),
      k.rows.length ? h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('col.keyword')), h('th', { class: 'r' }, t('col.now')), h('th', { class: 'r' }, t('col.before')), h('th', { class: 'r' }, t('col.change')),
          h('th', { class: 'r' }, t('col.angry_n')), h('th', { class: 'r' }, t('col.answer_rate')), h('th', { class: 'r' }, t('col.handle')), h('th', {})),
        k.rows.map((r) => h('tr', { class: 'click', onclick: () => loadList({ keyword: r.keyword, in_text: r.risk, title: r.keyword, inbound_only: true }) },
          h('td', { class: 'cut' }, h('b', {}, r.keyword)), h('td', { class: 'r' }, fmtNum(r.cur)), h('td', { class: 'r' }, fmtNum(r.prev)),
          h('td', { class: 'r' }, r.delta == null ? badge(t('ui.new')) : change(r.delta, 'down')), h('td', { class: 'r' }, fmtNum(r.angry)),
          h('td', { class: 'r' }, rate(r.answer_rate)), h('td', { class: 'r' }, min(r.handle)),
          h('td', {}, r.risk ? badge(t('ui.risk'), 'warn') : null, ' ', r.spike ? h('span', { title: tipText }, badge(t('ui.spike'), 'danger')) : null)))))
        : empty(t('ui.no_keywords'), t('ui.no_keywords_hint')),
      viewList(),
    ]
  }
  function viewVoc() {
    if (!S.ov) return { body: loading() }
    if (!has()) return { body: noData() }
    return {
      lead: seg(S.vocTab, [['types', t('ui.types')], ['keywords', t('ui.keywords')]], (k) => { S.vocTab = k; S.list = null; S.open = null; reload() }),
      tools: board.periodBar(reload),
      actions: [btn('outline', t('ui.export'), () => exportCsv(false))],
      body: S.vocTab === 'types' ? viewTypes() : viewKeywords(),
      over: viewDrawer(),
    }
  }
  async function exportCsv(contacts) {
    const r = await load(() => call('export', args({ contacts })))
    if (r) toast(t('ui.exported', { path: r.path, n: fmtNum(r.rows) }), 'ok')
  }

  // ---------- agents ----------
  function stat(k, v, d) { return h('div', { class: 'stat' }, h('div', { class: 'k' }, k), h('div', { class: 'row' }, h('span', { class: 'v' }, v), d ?? null)) }
  function viewPeople() {
    const a = S.ag
    if (!a) return loading()
    const c = a.cur
    const low = a.settings.qa_low, enough = a.settings.qa_min_checks
    const COLS = [
      ['tickets', (r) => r.cur.inbound + r.cur.outbound], ['answer_rate', (r) => r.cur.answer_rate], ['frt', (r) => r.cur.frt], ['handle', (r) => r.cur.handle],
      ['per_day', (r) => r.per_day], ['csat', (r) => r.cur.csat], ['qa', (r) => r.qa], ['qa_n', (r) => r.qa_n], ['angry_n', (r) => r.cur.angry],
      ['sla', (r) => r.cur.sla_rate], ['occupancy', (r) => r.occupancy],
    ]
    const TIPS = { occupancy: t('formula.occupancy'), sla: t('formula.sla') }
    const by = Object.fromEntries(COLS)
    const sortBy = (k) => { if (S.agSort === k) S.agDesc = !S.agDesc; else { S.agSort = k; S.agDesc = k !== 'name' } app.render('cx') }
    const th = (k, label, cls = 'r') => h('th', { class: cls + ' click', title: TIPS[k], 'aria-sort': S.agSort === k ? (S.agDesc ? 'descending' : 'ascending') : 'none', onclick: () => sortBy(k) },
      label, S.agSort === k ? (S.agDesc ? ' ↓' : ' ↑') : '')
    const head = h('tr', {}, th('name', t('col.agent'), ''), th('tickets', t('col.tickets')), th('answer_rate', t('col.answer_rate')), th('frt', t('col.frt')),
      th('handle', t('col.handle')), th('per_day', t('col.per_day')), th('csat', t('col.csat')), th('qa', t('col.qa')), th('qa_n', t('col.qa_n')),
      th('angry_n', t('col.angry_n')), th('sla', t('col.sla_pct')), th('occupancy', t('col.occupancy')), h('th', { class: 'r' }, t('col.person_minutes')))
    const flagged = (r) => S.agFlag === 'qa_low' ? r.qa != null && r.qa < low : S.agFlag === 'sla_miss' ? r.cur.sla_rate != null && r.cur.sla_rate < 100 : true
    const shown = a.rows.filter((r) => (!S.agAff || (r.affiliation || 'inhouse') === S.agAff) && flagged(r))
    const val = S.agSort === 'name' ? (r) => r.name : by[S.agSort] ?? by.tickets
    shown.sort((x, y) => {
      const p = val(x), q = val(y)
      if (p == null && q == null) return 0
      if (p == null) return 1
      if (q == null) return -1
      const c = typeof p === 'string' ? p.localeCompare(q) : p - q
      return S.agDesc ? -c : c
    })
    const filters = h('div', { class: 'row wrap' },
      select(S.agAff, [['', t('ui.aff_all')], ['inhouse', t('aff.inhouse')], ['outsource', t('aff.outsource')]], (v) => { S.agAff = v; app.render('cx') }, { class: 'sm auto', 'aria-label': t('ui.aff') }),
      select(S.agFlag, [['', t('ui.flag_all')], ['qa_low', t('ui.flag_qa_low', { n: fmtNum(low) })], ['sla_miss', t('ui.flag_sla_miss')]], (v) => { S.agFlag = v; app.render('cx') }, { class: 'sm auto', 'aria-label': t('ui.flag') }))
    return [
      h('div', { class: 'card' }, h('div', { class: 'stats' },
        stat(t('col.tickets'), fmtNum(c.inbound), change(a.delta.inbound, 'down')),
        stat(t('col.answer_rate'), rate(c.answer_rate), change(a.delta.answer_rate)),
        stat(t('col.frt'), min(c.frt), change(a.delta.frt, 'down')),
        stat(t('col.handle'), min(c.handle), change(a.delta.handle, 'down')),
        stat(t('col.csat'), score(c.csat), change(a.delta.csat)),
        stat(t('col.qa'), score(a.qa), change(a.qa_delta)))),
      a.period_tag ? h('div', { class: 'row mt8' }, periodTag(a.period_tag)) : null,
      a.channels.length ? h('div', { class: 'row wrap mt8' }, a.channels.map((x) => h('span', { class: 'chip' }, chanName(x.channel), h('b', { class: 'num' }, rate(x.share))))) : null,
      a.criteria_changed ? h('div', { class: 'mt8' }, badge(t('ui.criteria_changed'), 'warn')) : null,
      sec(t('ui.people'), shown.length === a.rows.length ? a.rows.length : `${shown.length} / ${a.rows.length}`, a.rows.length ? filters : null),
      a.rows.length && !shown.length ? empty(t('ui.no_match'), t('ui.no_match_hint'), btn('outline sm', t('ui.clear_filter'), () => { S.agAff = ''; S.agFlag = ''; app.render('cx') })) : null,
      shown.length ? h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' }, head, shown.map((r) => h('tr', { class: 'click', onclick: () => { S.list = null; loadList({ person: r.person, title: r.name }) } },
        h('td', { class: 'cut' }, h('div', { class: 'row' }, h('b', { class: 'ellipsis' }, r.name), badge(t('aff.' + (r.affiliation || 'inhouse'))), r.vendor ? h('span', { class: 'meta ellipsis' }, r.vendor) : null)),
        h('td', { class: 'r' }, fmtNum(r.cur.inbound + r.cur.outbound)), h('td', { class: 'r' }, rate(r.cur.answer_rate)), h('td', { class: 'r' }, min(r.cur.frt)),
        h('td', { class: 'r' }, min(r.cur.handle)), h('td', { class: 'r' }, fmtNum(Math.round(r.per_day * 10) / 10)), h('td', { class: 'r' }, score(r.cur.csat)),
        h('td', { class: 'r' }, r.qa == null ? '-' : r.qa_n < enough ? h('span', { class: 'muted', title: t('ui.qa_few', { n: enough }) }, score(r.qa)) : r.qa < low ? badge(score(r.qa), 'warn') : score(r.qa)),
        h('td', { class: 'r num' }, fmtNum(r.qa_n)), h('td', { class: 'r' }, r.cur.angry ? badge(fmtNum(r.cur.angry), 'danger') : '0'),
        h('td', { class: 'r', title: t('formula.sla') }, r.cur.sla_rate == null ? '-' : r.cur.sla_rate < 100 ? badge(rate(r.cur.sla_rate), 'warn') : rate(r.cur.sla_rate)),
        h('td', { class: 'r' }, r.occupancy == null ? '-' : rate(r.occupancy)),
        h('td', { class: 'r', onclick: (e) => e.stopPropagation() }, minutesInput(a, r))))))
        : a.rows.length ? null : empty(t('ui.no_people'), t('ui.no_people_hint'), btn('outline sm', t('ui.map_accounts'), () => app.open('data', 'connect'))),
      viewList(),
    ]
  }
  /** Handling minutes of one agent, over the channel's. */
  function minutesInput(a, r) {
    const save = async (e) => {
      const all = { ...a.settings.person_minutes }
      if (Number(e.target.value) > 0) all[r.person] = Number(e.target.value); else delete all[r.person]
      if (await load(() => call('save_settings', { settings: { person_minutes: all } }))) { S.setDraft = null; toast(t('ui.saved'), 'ok'); reload() }
    }
    return r.person ? h('input', { type: 'number', class: 'sm', style: 'width:72px', min: 0, step: 'any', value: a.settings.person_minutes?.[r.person] ?? '', 'aria-label': `${r.name} ${t('col.person_minutes')}`, 'data-k': 'pm-' + r.person, onchange: save }) : '-'
  }
  function setField(label, key, extra = {}) {
    const d = S.setDraft
    return field(label, h('input', { type: 'number', value: d[key], step: 'any', min: 0, class: 'sm', 'data-k': 'set-' + key, oninput: (e) => { d[key] = Number(e.target.value) }, ...extra }))
  }
  function mapField(label, group, key) {
    const d = S.setDraft
    return field(label, h('input', { type: 'number', value: d[group][key] == null ? '' : Math.round(d[group][key] * 100) / 100, step: 'any', min: 0, class: 'sm', 'data-k': `set-${group}-${key}`, oninput: (e) => { if (e.target.value === '') delete d[group][key]; else d[group][key] = Number(e.target.value) } }))
  }
  async function saveSettings() {
    const r = await load(() => call('save_settings', { settings: S.setDraft }))
    if (!r) return
    S.setDraft = structuredClone(r)
    toast(t('ui.saved'), 'ok')
    reload()
  }
  function viewStaffing() {
    const s = S.staff
    if (!s) return loading()
    if (!S.setDraft) S.setDraft = structuredClone(s.settings)
    const tipText = t('formula.occupancy')
    const rows = s.periods.map((p) => h('tr', {},
      h('td', { class: 'num' }, `${shortDay(p.from)} ~ ${shortDay(p.to)}`), h('td', { class: 'r' }, fmtNum(p.inbound)),
      h('td', { class: 'r', title: t('formula.load') }, hours(p.staffing.load_min)), h('td', { class: 'r' }, fmtNum(p.staffing.agents)),
      h('td', { class: 'r', title: tipText }, bandTag(p.staffing)), h('td', { class: 'r', title: t('formula.needed') }, p.staffing.needed == null ? '-' : fmtNum(p.staffing.needed)),
      h('td', { class: 'r' }, p.staffing.partial ? '-' : p.staffing.gap ? badge((p.staffing.gap > 0 ? '+' : '') + p.staffing.gap, p.staffing.gap > 0 ? 'danger' : 'warn') : '0')))
    return [
      s.periods.some((p) => p.staffing.needs_input?.length) ? h('div', { class: 'list mb8' }, h('div', { class: 'li' }, dot('warn'), h('span', { class: 'b' }, t('ui.need_minutes')), h('span', { class: 'meta' }, [...new Set(s.periods.flatMap((p) => p.staffing.needs_input ?? []))].map(chanName).join(', ')))) : null,
      h('div', { class: 'row wrap mb8' }, seg(S.grain, [['week', t('grain.week')], ['month', t('grain.month')], ['quarter', t('grain.quarter')]], (g) => { S.grain = g; reload() })),
      h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('col.period')), h('th', { class: 'r' }, t('col.tickets')), h('th', { class: 'r', title: t('formula.load') }, t('col.load')), h('th', { class: 'r' }, t('col.agents')),
          h('th', { class: 'r', title: tipText }, t('col.occupancy')), h('th', { class: 'r', title: t('formula.needed') }, t('col.needed')), h('th', { class: 'r' }, t('col.gap'))), rows)),
      h('div', { class: 'split mt16' },
        h('div', { class: 'card stack g12' }, h('h3', {}, t('ui.staff_settings')),
          h('div', { class: 'cols2' }, setField(t('set.hours_per_day'), 'hours_per_day'), setField(t('set.days_per_week'), 'days_per_week'),
            setField(t('set.shrinkage_pct'), 'shrinkage_pct'), setField(t('set.headcount'), 'headcount')),
          h('div', { class: 'label' }, t('set.concurrency')),
          h('div', { class: 'g3' }, CHANNELS.slice(0, 6).map((c) => mapField(chanName(c), 'concurrency', c))),
          h('div', { class: 'label' }, t('set.handle_minutes')),
          h('div', { class: 'g3' }, CHANNELS.map((c) => mapField(chanName(c), 'handle_minutes', c))),
          h('div', { class: 'row end' }, btn('sm', t('ui.save'), saveSettings))),
        h('div', { class: 'card stack' }, h('h3', {}, t('ui.bands')),
          h('div', { class: 'list' }, s.bands.map((b, i) => h('div', { class: 'li' }, h('span', { class: 'num meta', style: 'width:72px' }, b.from == null ? `< ${s.bands[i - 1]?.from ?? ''}%` : i === 0 ? `≥ ${b.from}%` : `${b.from}~${s.bands[i - 1].from - 1}%`), badge(t('band.' + b.key), b.tone)))))),
    ]
  }
  // quality criteria
  function newCriterion() { return { id: '', name: '', rule: '', weight: 10, good: '', bad: '', bands: '' } }
  function viewQa() {
    const q = S.qa, d = S.qaDraft
    if (!q || !d) return loading()
    const set = (o, k) => (v) => { o[k] = v }
    const total = d.items.reduce((s, x) => s + (Number(x.weight) || 0), 0)
    const kw = { v: '' }
    return [
      h('div', { class: 'row wrap mb8' },
        badge(t('ui.version_n', { n: d.version || 0 })), badge(t('ui.checked_n', { n: q.done })), q.pending ? badge(t('ui.pending_n', { n: q.pending }), 'warn') : null,
        h('span', { class: 'grow' }),
        btn('outline sm', t('ui.run_qa'), async () => { S.busy = 'qa'; app.render('cx'); await load(() => call('run_qa', { limit: 20 })); S.busy = ''; reload() }, { disabled: !q.criteria.items.length || S.busy === 'qa' })),
      h('div', { class: 'stack g8' }, d.items.map((x, i) => h('div', { class: 'card stack g8' },
        h('div', { class: 'qa-head' },
          field(t('qa.name'), input(x.name, set(x, 'name'), { class: 'sm', maxlength: 40, 'data-k': `qa-n-${i}` })),
          field(t('qa.weight'), h('input', { type: 'number', min: 0, max: 100, value: x.weight, class: 'sm', 'data-k': `qa-w-${i}`, oninput: (e) => { x.weight = Number(e.target.value) } })),
          removeX(t('ui.remove'), () => { d.items.splice(i, 1); app.render('cx') })),
        field(t('qa.rule'), h('textarea', { rows: 2, style: 'min-height:56px', maxlength: 300, 'data-k': `qa-r-${i}`, oninput: (e) => { x.rule = e.target.value } }, x.rule)),
        h('div', { class: 'cols2' },
          field(t('qa.good'), input(x.good, set(x, 'good'), { class: 'sm', maxlength: 300, 'data-k': `qa-g-${i}` })),
          field(t('qa.bad'), input(x.bad, set(x, 'bad'), { class: 'sm', maxlength: 300, 'data-k': `qa-b-${i}` }))),
        field(t('qa.bands'), input(x.bands, set(x, 'bands'), { class: 'sm', maxlength: 300, placeholder: t('qa.bands_ph'), 'data-k': `qa-s-${i}` }))))),
      h('div', { class: 'row mt8' }, btn('outline sm', t('ui.add_criterion'), () => { d.items.push(newCriterion()); app.render('cx') }), h('span', { class: 'meta num' }, t('ui.weight_total', { n: total }))),
      h('div', { class: 'card stack g12 mt16' },
        field(t('qa.forbidden'), h('div', { class: 'chips' }, d.forbidden.map((f, i) => h('span', { class: 'chip' }, f, removeX(t('ui.remove'), () => { d.forbidden.splice(i, 1); app.render('cx') }))),
          h('form', { class: 'row', onsubmit: (e) => { e.preventDefault(); if (kw.v.trim()) { d.forbidden.push(kw.v.trim()); app.render('cx') } } },
            input('', (v) => { kw.v = v }, { class: 'sm', style: 'width:180px', maxlength: 60, placeholder: t('qa.forbidden_ph'), 'data-k': 'qa-fb' })))),
        h('div', { class: 'g3' },
          field(t('qa.penalty'), h('input', { type: 'number', min: 0, max: 100, value: d.penalty, class: 'sm', oninput: (e) => { d.penalty = Number(e.target.value) } })),
          field(t('qa.target'), select(d.target, [['all', t('qa.all')], ['angry', t('ui.angry')], ...CHANNELS.map((c) => [c, chanName(c)])], (v) => { d.target = v })),
          field(t('qa.start'), select(d.start, [['closed', t('qa.on_close')], ['manual', t('qa.manual')]], (v) => { d.start = v }))),
        h('label', { class: 'row' }, sw(!!d.context, () => { d.context = !d.context; app.render('cx') }), t('qa.context')),
        h('div', { class: 'row end' }, btn('sm', t('ui.save'), saveQa))),
      d.history?.length ? [sec(t('ui.history'), d.history.length), h('div', { class: 'list' }, d.history.slice().reverse().map((x) => h('div', { class: 'li' }, badge(t('ui.version_n', { n: x.version })), h('span', { class: 'meta num' }, when(x.saved_at)))))] : null,
    ]
  }
  async function saveQa() {
    const r = await load(() => call('save_qa_criteria', { criteria: S.qaDraft }))
    if (!r) return
    S.qa = r
    S.qaDraft = structuredClone(r.criteria)
    toast(t('ui.saved'), 'ok')
    app.render('cx')
  }
  function viewAgents() {
    if (!S.ov) return { body: loading() }
    const subs = [['people', t('ui.people')], ['staffing', t('ui.staffing')], ['qa', t('ui.qa')]]
    const body = S.agTab === 'qa' ? viewQa() : !has() ? noData() : S.agTab === 'staffing' ? viewStaffing() : viewPeople()
    return { subs, sub: S.agTab, tools: S.agTab === 'people' && has() ? h('div', { class: 'row wrap end' }, channelPick(), board.periodBar(reload)) : null, body, over: viewDrawer() }
  }

  // ---------- one conversation ----------
  async function openTicket(id) {
    S.drawer = { id, data: null, edit: null }
    app.render('cx')
    const r = await load(() => call('ticket', { id }))
    if (S.drawer?.id === id) { S.drawer.data = r; app.render('cx') }
  }
  async function fixAi(field, value) {
    const id = S.drawer.id
    const r = await load(() => call('fix_ai', { id, field, value }))
    if (r) { S.drawer.data.ai = r; app.render('cx') }
  }
  async function saveEdit() {
    const e = S.drawer.edit
    const r = await load(() => call('edit_qa', { id: S.drawer.id, criterion: e.criterion, score: Number(e.score), reason: e.reason }))
    if (!r) return
    Object.assign(S.drawer.data.qa, { total: r.total, items: r.items })
    S.drawer.data.edits = r.edits
    S.drawer.edit = null
    app.render('cx')
  }
  function viewDrawer() {
    const d = S.drawer
    if (!d) return null
    const close = () => { S.drawer = null; app.render('cx') }
    if (!d.data) return drawer(t('ui.ticket'), close, loading())
    const { ticket: tk, ai, qa, messages, edits } = d.data
    const types = S.ov?.types ?? {}
    const lit = new Set((qa?.items ?? []).flatMap((x) => x.evidence ?? []))
    const critName = (id) => id === 'forbidden' ? t('qa.forbidden') : (qa?.items ?? []).find((x) => x.criterion === id)?.name || id
    const jump = (seq) => { const el = document.getElementById('cx-msg-' + seq); if (el) { el.scrollIntoView({ block: 'center' }); el.classList.add('flash'); setTimeout(() => el.classList.remove('flash'), 1200) } }
    const aiRow = (axis) => field(t('axis.' + axis), select(ai?.[axis] ?? '', [['', '-'], ...(types[axis] ?? []).map((v) => [v, v])], (v) => fixAi(axis, v), { class: 'sm' }))
    const qaItems = (qa?.items ?? []).map((x) => {
      const editing = d.edit?.criterion === x.criterion
      return h('div', { class: 'li top' },
        h('div', { class: 'grow stack g4' },
          h('div', { class: 'row' }, h('b', {}, x.criterion === 'forbidden' ? t('qa.forbidden') : x.name), x.edited ? badge(t('ui.edited'), 'accent') : null),
          x.reason ? h('div', { class: 'meta' }, x.reason) : null,
          x.evidence?.length ? h('div', { class: 'row wrap g4' }, x.evidence.map((seq) => h('button', { type: 'button', class: 'chip sm', title: t('ui.go_line'), onclick: () => jump(seq) }, '#' + seq))) : null,
          editing ? h('div', { class: 'stack g4' },
            h('div', { class: 'row' }, h('input', { type: 'number', class: 'sm', style: 'width:80px', value: d.edit.score, 'data-k': 'qa-edit-score', oninput: (e) => { d.edit.score = e.target.value } }),
              input(d.edit.reason, (v) => { d.edit.reason = v }, { class: 'sm', placeholder: t('qa.reason_ph'), maxlength: 300, 'data-k': 'qa-edit-reason' })),
            h('div', { class: 'row end' }, btn('ghost sm', t('ui.cancel'), () => { d.edit = null; app.render('cx') }), btn('sm', t('ui.save'), saveEdit, { disabled: !d.edit.reason.trim() }))) : null),
        h('span', { class: 'num b' }, x.criterion === 'forbidden' ? score(x.score || 0) : `${score(x.score)}/${score(x.max)}`),
        editing ? null : btn('ghost sm', t('ui.edit'), () => { d.edit = { criterion: x.criterion, score: x.score, reason: '' }; app.render('cx') }))
    })
    const body = h('div', { class: 'stack g12' },
      h('div', { class: 'row wrap' }, badge(chanName(tk.channel)), badge(t('status.' + (tk.closed_at ? 'closed' : 'open'))), tk.recontact ? badge(t('ui.recontact'), 'warn') : null,
        ai?.angry ? badge(t('ui.angry'), 'danger') : null, tk.sla_met === false ? badge(t('ui.sla_missed'), 'warn') : null, h('span', { class: 'meta num' }, when(tk.at))),
      h('div', { class: 'stats' }, stat(t('col.frt'), min(tk.frt)), stat(t('metric.handle'), min(tk.handle)), stat(t('col.csat'), score(tk.csat)), stat(t('col.agent'), d.data.end_name || '-')),
      ai?.summary?.ask ? h('div', { class: 'msg' }, h('div', {}, ai.summary.ask), ai.summary.done ? h('div', { class: 'meta' }, ai.summary.done) : null) : null,
      h('div', { class: 'g3' }, AXES.map(aiRow)),
      qa ? [sec(t('col.qa'), null, h('span', { class: 'b num' }, score(qa.total)), d.data.agent_qa != null ? h('span', { class: 'meta num' }, t('ui.agent_avg', { n: score(d.data.agent_qa) })) : null), h('div', { class: 'list' }, qaItems)]
        : S.ov?.qa.items ? btn('outline sm', t('ui.run_qa_one'), async () => { await load(() => call('run_qa', { id: d.id })); openTicket(d.id) }) : null,
      edits?.length ? h('div', { class: 'stack g4' }, h('div', { class: 'label' }, t('ui.edit_log')), edits.map((e) => h('div', { class: 'meta' }, `${when(e.at)} ${critName(e.criterion)} ${score(e.before)} → ${score(e.after)} ${e.reason}`))) : null,
      sec(t('ui.transcript'), messages.length),
      h('div', { class: 'chat' }, messages.map((m) => h('div', { class: 'line ' + m.sender + (lit.has(m.seq) ? ' lit' : ''), id: 'cx-msg-' + m.seq },
        h('span', { class: 'meta num' }, String(m.seq)), h('div', { class: 'grow' }, h('div', { class: 'meta' }, m.sender === 'agent' ? (m.name || t('sender.agent')) : t('sender.' + m.sender), ' ', when(m.at)), h('div', { class: 'text' }, m.text || t('in.file')))))))
    return drawer(t('ui.ticket'), close, body)
  }

  // ---------- connections (data tab) ----------
  async function saveConnector(kind, patch) {
    const c = S.edit?.kind === kind ? S.edit : {}
    const r = await load(() => call('save_connector', { kind, domain: c.domain, email: c.email, schedule: c.schedule, first_days: c.first_days ? Number(c.first_days) : undefined, ...patch }))
    if (!r) return
    S.conn.connectors = S.conn.connectors.map((x) => x.kind === kind ? r : x)
    S.edit = null
    app.render('cx')
    if (patch.enabled) syncNow(kind)
  }
  async function syncNow(kind) {
    const r = await load(() => call('sync', { kind }))
    if (r) { S.conn.connectors = S.conn.connectors.map((x) => x.kind === kind ? r : x); app.render('cx') }
    setTimeout(() => refreshData('connect'), 2500)
  }
  function statusTag(c) {
    const m = { ok: ['ok', 'ok'], syncing: ['warn', 'syncing'], rate_wait: ['warn', 'rate_wait'], error: ['danger', 'error'], idle: ['', 'idle'] }[c.enabled ? c.status : 'idle'] ?? ['', c.status]
    return badge([dot(m[0]), t('conn.' + m[1])], m[0] === 'danger' ? 'danger' : '')
  }
  function connectorCard(c) {
    const e = S.edit?.kind === c.kind ? S.edit : null
    const val = (k) => e ? e[k] : c[k]
    const set = (k) => (v) => { if (!S.edit || S.edit.kind !== c.kind) S.edit = { kind: c.kind, domain: c.domain, email: c.email, schedule: c.schedule, first_days: c.first_days }; S.edit[k] = v }
    const missing = c.secrets.filter((s) => !s.set)
    // No new connections: the tool no longer gives out this kind of key. One made before keeps working.
    if (c.soon) return h('div', { class: 'card' }, h('div', { class: 'between' }, h('h3', {}, t('conn.' + c.kind)), badge(t('conn.soon'))))
    return h('div', { class: 'card stack g12' },
      h('div', { class: 'between' }, h('h3', {}, t('conn.' + c.kind)), statusTag(c)),
      h('div', { class: 'row wrap' }, c.secrets.map((s) => badge([dot(s.set ? 'ok' : ''), t('secret.' + s.key)], s.set ? '' : 'warn')),
        missing.length ? btn('ghost sm', t('ui.open_settings'), () => go({ screen: 'plugin', key: 'customer_service' })) : null),
      c.kind !== 'channeltalk' ? field(t('conn.domain'), h('div', { class: 'row' }, input(val('domain'), set('domain'), { class: 'sm', placeholder: 'mycompany', 'data-k': `cd-${c.kind}` }), h('span', { class: 'meta', style: 'flex:none' }, `.${c.kind}.com`))) : null,
      c.kind === 'zendesk' ? field(t('conn.email'), input(val('email'), set('email'), { class: 'sm', type: 'email', 'data-k': 'cd-email' })) : null,
      h('div', { class: 'cols2' },
        field(t('conn.schedule'), select(val('schedule'), [...SCHEDULES, ...(SCHEDULES.includes(c.schedule) ? [] : [c.schedule])].map((k) => [k, t('sched.' + k)]), set('schedule'), { class: 'sm' })),
        field(t('conn.first_days'), h('input', { type: 'number', min: 1, max: 730, value: val('first_days'), class: 'sm', oninput: (ev) => set('first_days')(ev.target.value) }))),
      c.error ? h('div', { class: 'error' }, t(c.error)) : null,
      h('div', { class: 'between wrap' },
        h('span', { class: 'meta num' }, c.synced_at ? t('conn.synced', { at: when(c.synced_at), n: fmtNum(c.tickets) }) : c.tickets ? t('conn.tickets_n', { n: fmtNum(c.tickets) }) : ''),
        h('div', { class: 'row' },
          c.enabled ? btn('ghost sm', t('ui.disconnect'), async () => { const r = await load(() => call('disconnect', { kind: c.kind })); if (r) refreshData('connect') }) : null,
          c.enabled && e ? btn('outline sm', t('ui.save'), () => saveConnector(c.kind, {})) : null,
          c.enabled ? btn('outline sm', c.running ? t('conn.syncing') : t('ui.sync_now'), () => syncNow(c.kind), { disabled: c.running })
            : btn('sm', t('ui.connect'), () => saveConnector(c.kind, { enabled: true }), { disabled: !!missing.length }))),
      c.runs?.length ? h('div', { class: 'stack g4' }, c.runs.slice(0, 3).map((r) => h('div', { class: 'row meta num' }, dot(r.status === 'failed' ? 'danger' : r.status === 'rate_wait' ? 'warn' : 'ok'),
        h('span', {}, when(r.started_at)), h('span', {}, t('run.' + r.status)), h('span', {}, t('run.rows', { new: fmtNum(r.new_rows), updated: fmtNum(r.updated_rows) })), r.error ? h('span', { class: 'error' }, t(r.error)) : null))) : null)
  }
  async function pickCsv(kind) {
    const [item] = await pickFiles('.csv,.tsv,.txt')
    if (!item) return
    const method = kind === 'orders' ? 'import_orders' : 'import_csv'
    const r = await load(() => call(method, { path: item.path, source: 'phone', peek: true }))
    if (r) { S.peek = { kind, path: item.path, name: item.name, ...r }; app.render('cx') }
  }
  async function importCsv() {
    const p = S.peek
    S.busy = 'csv'
    app.render('cx')
    const r = await load(() => call(p.kind === 'orders' ? 'import_orders' : 'import_csv', { path: p.path, source: 'phone', map: p.map }))
    S.busy = ''
    if (r) { S.peek = null; toast(p.kind === 'orders' ? t('ui.orders_done', { n: fmtNum(r.orders) }) : t('ui.import_done', { new: fmtNum(r.new), updated: fmtNum(r.updated) }), 'ok') }
    refreshData('connect')
  }
  const ORDER_FIELDS = ['id', 'customer', 'at', 'amount', 'refunded']
  function viewPeek() {
    const p = S.peek
    const fields = p.kind === 'orders' ? ORDER_FIELDS : p.fields
    return drawer(p.name, () => { S.peek = null; app.render('cx') },
      h('div', { class: 'stack g12' }, h('div', { class: 'row' }, badge(t('ui.rows_n', { n: fmtNum(p.rows) })), badge(t('ui.columns_n', { n: p.columns.length }))),
        fields.map((f) => field(t('field.' + f), select(p.map[f] ?? '', [['', '-'], ...p.columns.map((c) => [c, c])], (v) => { p.map[f] = v }, { class: 'sm' })))),
      [btn('ghost', t('ui.cancel'), () => { S.peek = null; app.render('cx') }), btn('', S.busy === 'csv' ? t('ui.importing') : t('ui.import'), importCsv, { disabled: S.busy === 'csv' })])
  }
  function fileCard(kind) {
    const n = kind === 'orders' ? S.ov.orders : S.ov.files.find((f) => f.source === 'phone')?.tickets ?? 0
    return h('div', { class: 'card stack g12' },
      h('div', { class: 'between' }, h('h3', {}, t(kind === 'orders' ? 'conn.orders' : 'conn.phone')), n ? badge(t(kind === 'orders' ? 'ui.orders_n' : 'conn.tickets_n', { n: fmtNum(n) })) : badge(t('conn.idle'))),
      h('div', { class: 'row end' },
        kind === 'phone' && n ? btn('ghost sm', t('ui.remove_all'), async () => { if (await confirmAsk(t('ui.remove_phone_q'), t('ui.remove_all'))) { await load(() => call('remove_tickets', { source: 'phone' })); refreshData('connect') } }) : null,
        btn('outline sm', t('ui.pick_csv'), () => pickCsv(kind))))
  }
  function viewAccounts() {
    const p = S.people
    if (!p) return loading()
    if (!p.accounts.length) return empty(t('ui.no_accounts'))
    const people = [['', t('ui.no_person')], ...p.people.map((x) => [x.id, x.name])]
    const link = async (a, patch) => { await load(() => call('link_account', { account: a.id, person: a.person, kind: a.kind, excluded: a.excluded, ...patch })); refreshData('connect') }
    return h('div', { class: 'split' },
      h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('col.account')), h('th', {}, t('col.source')), h('th', {}, t('col.person')), h('th', {}, t('col.kind'))),
        p.accounts.map((a) => h('tr', {}, h('td', { class: 'cut' }, a.name || a.ext_id), h('td', {}, badge(t('conn.' + a.source))),
          h('td', {}, select(a.person, people, (v) => link(a, { person: v }), { class: 'sm', 'aria-label': t('col.person') })),
          h('td', {}, select(a.kind, ['agent', 'bot', 'system'].map((k) => [k, t('acc.' + k)]), (v) => link(a, { kind: v }), { class: 'sm', 'aria-label': t('col.kind') })))))),
      h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('col.person')), h('th', {}, t('tk.me')), h('th', {}, t('col.affiliation')), h('th', {}, t('col.vendor')), h('th', {})),
        p.people.map((x) => h('tr', {}, h('td', { class: 'cut' }, h('b', {}, x.name)),
          h('td', {}, sw(p.me === x.id, async () => { await load(() => call('set_me', { person: p.me === x.id ? '' : x.id })); refreshData('connect') })),
          h('td', {}, select(x.affiliation, [['inhouse', t('aff.inhouse')], ['outsource', t('aff.outsource')]], async (v) => { await load(() => call('save_person', { person: { ...x, affiliation: v } })); refreshData('connect') }, { class: 'sm' })),
          h('td', {}, input(x.vendor, (v) => { x.vendor = v }, { class: 'sm', onchange: async () => { await load(() => call('save_person', { person: x })) } })),
          h('td', {}, p.people.length > 1 ? select('', [['', t('ui.merge_into')], ...p.people.filter((y) => y.id !== x.id).map((y) => [y.id, y.name])], async (v) => { if (v) { await load(() => call('merge_person', { from: x.id, into: v })); refreshData('connect') } }, { class: 'sm' }) : null))))))
  }
  function viewConnect() {
    if (!S.ov || !S.conn) return loading()
    return [
      h('div', { class: 'conns' }, S.conn.connectors.map(connectorCard)),
      h('div', { class: 'cols2 mt12' }, fileCard('phone'), fileCard('orders')),
      sec(t('ui.accounts'), S.people?.accounts.length ?? null),
      viewAccounts(),
    ]
  }

  // ---------- template (data tab) ----------
  function typeEditor(axis, list) {
    const add = { v: '' }
    return field(t('axis.' + axis), h('div', { class: 'chips' }, list.map((v, i) => h('span', { class: 'chip' }, v, removeX(t('ui.remove'), () => { list.splice(i, 1); app.render('cx') }))),
      h('form', { class: 'row', onsubmit: (e) => { e.preventDefault(); const v = add.v.trim(); if (v && !list.includes(v)) { list.push(v); app.render('cx') } } },
        input('', (v) => { add.v = v }, { class: 'sm', style: 'width:140px', maxlength: 40, placeholder: t('ui.add_value'), 'data-k': 'ty-' + axis }))))
  }
  function riskEditor(d) {
    const list = d.risk_words ?? t('risk.words').split(',').map((x) => x.trim()).filter(Boolean)
    const add = { v: '' }
    return field(t('set.risk_words'), h('div', { class: 'chips' }, list.map((v) => h('span', { class: 'chip' }, v, removeX(t('ui.remove'), () => { d.risk_words = list.filter((x) => x !== v); app.render('cx') }))),
      h('form', { class: 'row', onsubmit: (e) => { e.preventDefault(); const v = add.v.trim(); if (v && !list.includes(v)) { d.risk_words = [...list, v]; app.render('cx') } } },
        input('', (v) => { add.v = v }, { class: 'sm', style: 'width:140px', maxlength: 40, placeholder: t('ui.add_value'), 'data-k': 'risk' }))))
  }
  async function saveTypes() {
    const r = await load(() => call('save_types', S.typeDraft))
    if (r) { S.typeDraft = null; toast(t('ui.saved'), 'ok'); refreshData('template') }
  }
  function viewTemplate() {
    const tp = S.tpl
    if (!tp) return loading()
    if (!S.typeDraft) S.typeDraft = { q_type: [...tp.types.q_type], service_type: [...tp.types.service_type], customer_type: [...tp.types.customer_type] }
    if (!S.setDraft) S.setDraft = structuredClone(tp.settings)
    const d = S.setDraft
    return [
      h('div', { class: 'split' },
        h('div', { class: 'card stack g12' }, h('div', { class: 'between' }, h('h3', {}, t('ui.types')), tp.types.suggested ? badge(t('ui.suggested'), 'accent') : null),
          AXES.map((a) => typeEditor(a, S.typeDraft[a])),
          h('div', { class: 'row end' },
            btn('ghost sm', t('ui.suggest'), async () => { S.busy = 'suggest'; app.render('cx'); const r = await load(() => call('suggest_types')); S.busy = ''; if (r) S.typeDraft = null; refreshData('template') }, { disabled: S.busy === 'suggest' || tp.tickets < 3 }),
            btn('sm', t('ui.save'), saveTypes))),
        h('div', { class: 'card stack g8' }, h('h3', {}, t('ui.ai_fields')),
          h('div', { class: 'list' }, tp.ai.map((x) => h('div', { class: 'li' }, h('span', { class: 'grow' }, t('ai.' + x.field)), h('span', { class: 'meta num' }, `${fmtNum(x.done)} / ${fmtNum(tp.tickets)}`)))),
          h('div', { class: 'row end' }, btn('outline sm', t('ui.classify'), async () => { S.busy = 'cls'; app.render('cx'); await load(() => call('classify', { limit: 50 })); S.busy = ''; refreshData('template') }, { disabled: S.busy === 'cls' || !tp.types.q_type.length })))),
      h('div', { class: 'split mt12' },
        h('div', { class: 'card stack g12' }, h('h3', {}, t('ui.rules')),
          h('div', { class: 'cols2' },
            setField(t('set.close_after_hours'), 'close_after_hours'),
            field(t('set.agent_basis'), select(d.agent_basis, [['end', t('set.basis_end')], ['start', t('set.basis_start')]], (v) => { d.agent_basis = v }, { class: 'sm' })),
            setField(t('set.labor_cost'), 'labor_cost', { title: t('formula.cost', { cost: money(d.labor_cost), minutes: fmtNum(d.work_minutes) }) }),
            setField(t('set.work_minutes'), 'work_minutes'),
            setField(t('set.spike_pct'), 'spike_pct'), setField(t('set.spike_min'), 'spike_min'),
            setField(t('set.qa_low'), 'qa_low'), setField(t('set.qa_min_checks'), 'qa_min_checks'),
            setField(t('set.ltv_days'), 'ltv_days', { min: 1, max: 730 })),
          h('div', { class: 'label' }, t('set.sla_minutes')),
          h('div', { class: 'g3' }, CHANNELS.map((c) => mapField(chanName(c), 'sla_minutes', c))),
          riskEditor(d),
          h('div', { class: 'row end' }, btn('sm', t('ui.save'), saveSettings))),
        h('div', { class: 'card stack g8' }, h('h3', {}, t('ui.metrics')),
          h('div', { class: 'list' }, tp.metrics.map((m) => h('div', { class: 'li' }, h('span', { class: 'grow ellipsis' }, m.name || t('metric.' + m.key)), m.exists ? badge(t('ui.in_use')) : badge(t('ui.removed'), 'warn')))))),
    ]
  }


  // ---------- the to-do tab ----------
  const STATES = ['reply', 'wait', 'done']
  let saving = Promise.resolve()
  async function refreshInbox() {
    if (!S.ov) await refreshOv()
    const state = S.state
    const r = await load(() => call('inbox', { state, limit: S.limit }))
    if (r && state === S.state) S.box = r
    // On a wide screen the first task is open from the start.
    if (S.box && !S.box.rows.some((x) => x.ticket === S.sel) && !S.detail) S.sel = S.box.rows[0]?.ticket ?? ''
    await readTask()
  }
  async function readTask() {
    const id = S.sel
    if (!id) S.task = null
    else {
      const r = await load(() => call('task', { ticket: id }))
      if (id !== S.sel) return
      S.task = r
    }
    app.render('cx')
  }
  function pickTask(id) { S.sel = id; S.detail = true; S.task = S.task?.ticket === id ? S.task : null; app.render('cx'); readTask() }
  function pickState(k) { S.state = k; S.sel = ''; S.detail = false; S.task = null; S.limit = 100; S.box = S.box ? { ...S.box, rows: null } : null; app.render('cx'); refreshInbox() }
  function saveTask(patch) {
    const id = S.task.ticket
    saving = load(() => call('save_task', { ticket: id, ...patch }))
  }
  async function act(action, done) {
    const k = S.task
    if (S.busy) return
    S.busy = 'task-' + action
    app.render('cx')
    // A text left just before the button was pressed is saved first.
    await saving
    const r = await load(() => call('task_action', { ticket: k.ticket, action, seen: k.last_at }))
    S.busy = ''
    if (r && S.sel === k.ticket) S.task = r
    if (r && done) done(r)
    refreshInbox()
  }
  /** Where the sync and the model stand, only when something is wrong. */
  function aiLine() {
    const ai = S.box?.ai ?? S.ov?.ai
    if (!ai || !(ai.error || ai.failed)) return null
    const retry = async () => { S.busy = 'ai'; app.render('cx'); await load(() => call('retry_ai')); S.busy = ''; S.box = null; reload() }
    return h('div', { class: 'list' }, h('div', { class: 'li' }, dot(ai.error ? 'danger' : 'warn'),
      h('span', { class: 'grow row wrap' }, h('span', { class: 'b' }, ai.error ? t('in.ai_down') : t('in.ai_failed_n', { n: fmtNum(ai.failed) })),
        ai.error ? h('span', { class: 'meta' }, errorText(ai.error), ' ', ai.next_at ? t('in.ai_next', { at: when(ai.next_at) }) : '') : null),
      btn('outline sm', t('in.retry'), retry, { disabled: S.busy === 'ai' })))
  }
  function flowLine() {
    const f = S.ov?.flow
    if (!f?.came) return null
    return h('div', { class: 'card stack' }, h('div', { class: 'k' }, t('flow.title')), h('div', { class: 'hbars' }, ['came', 'typed', 'tasks', 'answered', 'done'].map((k) =>
      h('div', { class: 'hbar' }, h('span', {}, t('flow.' + k)), h('div', { class: 'bar-track on' }, h('div', { class: 'bar-fill hi', style: `width:${Math.min(100, f[k] / f.came * 100)}%` })), h('span', { class: 'v' }, fmtNum(f[k], t('unit.count')))))))
  }
  const priTag = (p) => p === 'urgent' || p === 'high' ? badge(t('tk.pri.' + p), p === 'urgent' ? 'danger' : 'warn') : null
  function inboxRow(r) {
    const done = r.state === 'done'
    return h('button', { type: 'button', class: 'pick todo' + (r.ticket === S.sel ? ' on' : ''), 'aria-current': r.ticket === S.sel ? 'true' : null, onclick: () => pickTask(r.ticket) },
      h('div', { class: 'between' }, h('div', { class: 'row wrap g4' }, done ? null : priTag(r.priority), r.angry ? badge(t('ui.angry'), 'danger') : null, badge(r.type || t('ui.unclassified')), r.again && !done ? badge(t('in.again'), 'accent') : null),
        h('span', { class: 'meta num', style: 'flex:none' }, whenShort(done ? r.done_at : r.last_at))),
      h('div', { class: 'ellipsis t13 b' }, r.title || '-'),
      h('div', { class: 'meta ellipsis' }, [r.customer, r.agent || t('in.no_agent'), done ? (r.done_by ? t('in.by.' + r.done_by) : '') : r.late ? t('tk.status.late') : r.due_at ? t('in.due', { at: whenShort(r.due_at) }) : ''].filter(Boolean).join(', ')))
  }
  function taskDetail() {
    const k = S.task
    if (!S.sel) return h('div', { class: 'card meta' }, t('in.pick'))
    if (!k) return loading()
    const d = k.draft, busy = !!S.busy, done = k.state === 'done'
    const rule = done ? '' : k.rule_name || t('tk.default_' + k.rule)
    const note = d.pending && !d.text ? t('in.draft_making') : d.failed ? t('in.draft_failed') : d.old ? t('in.draft_old') : d.basis ? t('task.basis', { doc: d.basis }) : t('in.draft_none')
    return h('div', { class: 'card stack g12' },
      h('div', { class: 'between' }, h('div', { class: 'row wrap g4' }, done ? null : priTag(k.priority), k.angry ? badge(t('ui.angry'), 'danger') : null, badge(k.type || t('ui.unclassified')), k.ai_failed ? badge(t('conn.error'), 'warn') : null,
        k.channel ? badge(chanName(k.channel)) : null, badge(t('in.' + k.state))), h('span', { class: 'meta ellipsis' }, done ? (k.done_by ? t('in.by.' + k.done_by) : '') : rule)),
      h('h2', { style: 'font-size:15px' }, k.title || '-'),
      h('div', { class: 'chat inbox-chat' }, k.messages.length ? k.messages.map((m) => h('div', { class: 'line ' + m.sender }, h('div', { class: 'grow' },
        h('div', { class: 'meta' }, m.sender === 'customer' && k.customer ? k.customer : t('sender.' + m.sender), ' ', when(m.at)), h('div', { class: 'text' }, m.text || t('in.file'))))) : h('div', { class: 'meta' }, t('in.file'))),
      h('div', { class: 'row wrap' },
        done ? btn('sm', t('in.reopen'), () => act('reopen', () => { S.state = 'reply'; S.box = null }), { disabled: busy })
          : btn('sm', t('in.finish'), () => act('done', () => { toast(t('in.finished'), 'ok'); S.sel = ''; S.detail = false }), { disabled: busy }),
        k.url ? btn('outline sm', t('in.open_source'), () => openUrl(k.url)) : null,
        k.readable && (!k.type || k.ai_failed) ? btn('outline sm', t('in.classify'), () => act('classify'), { disabled: busy }) : null,
        k.app === 'made' ? btn('outline sm', t('in.in_app'), () => openTask(k.ref)) : k.app ? badge(t('in.app_pending'), 'warn') : done ? null : btn('outline sm', t('in.send'), () => act('send'), { disabled: busy })),
      k.error ? h('div', { class: 'error' }, t(k.error)) : null,
      done && !d.text ? null : h('div', { class: 'stack' }, h('div', { class: 'between' }, h('h3', {}, t('in.draft')), h('span', { class: 'meta ellipsis', title: note }, note)),
        h('textarea', { rows: 5, maxlength: 5000, placeholder: t('in.draft_ph'), 'aria-label': t('in.draft'), 'data-k': 'todo-draft', oninput: (e) => { d.text = e.target.value }, onchange: (e) => saveTask({ draft: e.target.value }) }, d.text),
        h('div', { class: 'row end' }, btn('ghost sm', t('in.redraft'), () => act('draft'), { disabled: busy }), btn('outline sm', t('in.copy'), () => copyText(d.text), { disabled: !d.text && !d.edited }))),
      h('div', { class: 'stack' }, h('h3', {}, t('in.memo')),
        h('textarea', { rows: 2, style: 'min-height:56px', maxlength: 5000, 'aria-label': t('in.memo'), 'data-k': 'todo-memo', oninput: (e) => { k.memo = e.target.value }, onchange: (e) => saveTask({ memo: e.target.value }) }, k.memo)))
  }
  function viewInbox() {
    const b = S.box
    if (!S.ov || !b) return { body: loading() }
    if (!b.tickets && !b.connectors.length) return { body: noData() }
    const last = b.connectors.map((c) => c.synced_at).filter(Boolean).sort().pop()
    const bad = b.connectors.filter((c) => c.error)
    return {
      lead: seg(S.state, STATES.map((k) => [k, [t('in.' + k), count(fmtNum(b.counts[k]))]]), pickState),
      tools: last ? h('span', { class: 'meta num' }, t('in.synced', { at: whenShort(last) })) : null,
      body: h('div', { class: 'stack g12' }, aiLine(),
        bad.length || b.error ? h('div', { class: 'list' }, bad.map((c) => h('div', { class: 'li' }, dot('danger'), h('span', { class: 'b' }, t('conn.' + c.kind)), h('span', { class: 'grow meta' }, t(c.error)), btn('outline sm', t('ui.see'), () => app.open('data', 'connect')))),
          b.error ? h('div', { class: 'li' }, dot('danger'), h('span', { class: 'grow' }, t(b.error))) : null) : null,
        !b.rows ? loading() : !b.rows.length && !S.detail ? empty(t('in.none')) : h('div', { class: 'inbox' + (S.detail ? ' open' : '') },
          h('div', { class: 'list picks' }, b.rows.map(inboxRow), b.rows.length < b.counts[S.state] ? btn('ghost sm', t('in.more'), () => { S.limit += 100; refreshInbox() }) : null),
          h('div', { class: 'stack' }, h('div', { class: 'back' }, btn('ghost sm', t('in.back'), () => { S.detail = false; app.render('cx') })), taskDetail()))),
    }
  }

  // ---------- tasks made from conversations ----------
  const PRI = ['urgent', 'high', 'medium', 'low', 'none']
  async function refreshTasks() {
    const [tk, rules] = await Promise.all([load(() => call('auto_tasks', { limit: 100 })), load(() => call('task_rules'))])
    S.tk = tk ?? S.tk
    S.tkRules = rules ?? S.tkRules
    app.render('cx')
  }
  function taskLine() {
    const k = S.tk
    if (!k || !(k.open || k.today || k.state?.error)) return null
    return h('div', { class: 'list' }, h('div', { class: 'li' }, dot(k.state?.error ? 'danger' : k.late ? 'warn' : 'ok'),
      h('span', { class: 'b' }, t('tk.list')),
      h('span', { class: 'grow row wrap' }, badge(t('tk.open_n', { n: fmtNum(k.open) })), badge(t('tk.today_n', { n: fmtNum(k.today) })),
        k.late ? badge(t('tk.late_n', { n: fmtNum(k.late) }), 'warn') : null, k.state?.error ? badge(t(k.state.error), 'danger') : null),
      btn('outline sm', t('ui.see'), () => app.open('todo'))))
  }
  const ruleName = (r) => r.name || t('tk.default_' + r.id)
  const taskTag = (st) => badge(t('tk.status.' + st), { error: 'danger', late: 'warn', closed: '', pending: 'warn' }[st] ?? 'ok')
  function viewTaskList() {
    const k = S.tk
    if (!k) return loading()
    const head = h('div', { class: 'row wrap mb8' }, badge(t('tk.open_n', { n: fmtNum(k.open) })), badge(t('tk.today_n', { n: fmtNum(k.today) })),
      k.late ? badge(t('tk.late_n', { n: fmtNum(k.late) }), 'warn') : null,
      k.state?.at ? h('span', { class: 'meta num' }, t('tk.last_run', { at: when(k.state.at) })) : null,
      k.state?.error ? badge(t(k.state.error), 'danger') : null)
    if (!k.rows.length) return [head, empty(t('tk.no_tasks'), t('tk.no_tasks_hint'), btn('outline sm', t('tk.rules'), () => { S.tkTab = 'rules'; app.render('cx') }))]
    return [head, h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', {}, t('tk.col.at')), h('th', {}, t('tk.col.title')), h('th', {}, t('tk.col.rule')), h('th', {}, t('tk.col.priority')), h('th', {}, t('tk.col.due')), h('th', {}, t('tk.col.status')), h('th', {}, t('tk.col.made'))),
      k.rows.map((r) => h('tr', { class: 'click', onclick: () => openTicket(r.ticket) },
        h('td', { class: 'num meta' }, when(r.at)),
        h('td', { class: 'cut' }, h('span', { class: 'row' }, r.angry ? badge(t('ui.angry'), 'danger') : null, h('span', { class: 'ellipsis' }, r.title)), r.draft ? h('span', { class: 'meta' }, t('tk.has_draft')) : null),
        h('td', { class: 'cut meta' }, r.rule_name || t('tk.default_' + r.rule)),
        h('td', {}, r.priority ? badge(t('tk.pri.' + r.priority), r.priority === 'urgent' ? 'danger' : '') : '-'),
        h('td', { class: 'num' }, r.due_at ? `${shortDay(r.due_at)} ${r.due_at.slice(11, 16)}` : '-'),
        h('td', {}, taskTag(r.status), r.status === 'closed' && r.reason ? h('div', { class: 'meta' }, t('tk.reason.' + r.reason)) : null, r.error && r.status !== 'pending' ? h('div', { class: 'meta' }, t(r.error)) : null),
        h('td', { class: 'num meta' }, when(r.made_at))))))]
  }
  function listPick(label, all, list, name) {
    return field(label, h('div', { class: 'chips' }, all.map((v) => h('button', { type: 'button', class: 'chip' + (list.includes(v) ? ' on' : ''), 'aria-pressed': String(list.includes(v)),
      onclick: () => { const i = list.indexOf(v); if (i >= 0) list.splice(i, 1); else list.push(v); app.render('cx') } }, name(v)))))
  }
  function tagPick(list) {
    const add = { v: '' }
    return field(t('tk.tags'), h('div', { class: 'chips' }, list.map((v, i) => h('span', { class: 'chip' }, v, removeX(t('ui.remove'), () => { list.splice(i, 1); app.render('cx') }))),
      h('form', { class: 'row', onsubmit: (e) => { e.preventDefault(); const v = add.v.trim(); if (v && !list.includes(v)) { list.push(v); app.render('cx') } } },
        input('', (v) => { add.v = v }, { class: 'sm', style: 'width:120px', maxlength: 40, placeholder: t('ui.add_value') }))))
  }
  function ruleCard(r, i, v) {
    const d = S.tkDraft
    const numIn = (key, label) => field(label, h('input', { type: 'number', min: 0, value: r[key] || '', oninput: (e) => { r[key] = Number(e.target.value) || 0 } }))
    const stat = v.rules.find((x) => x.rule.id === r.id)
    return h('div', { class: 'card stack g12' },
      h('div', { class: 'between wrap' }, h('div', { class: 'row grow', style: 'min-width:200px' }, sw(r.enabled, () => { r.enabled = !r.enabled; app.render('cx') }),
        input(r.name, (x) => { r.name = x }, { class: 'grow', maxlength: 80, placeholder: ruleName(r), 'aria-label': t('tk.name') })),
        h('label', { class: 'row', style: 'flex:none' }, t('tk.to_app'), sw(r.to_app, () => { r.to_app = !r.to_app; app.render('cx') })),
        h('div', { class: 'row' }, stat ? badge(t('tk.today_n', { n: fmtNum(stat.today) })) : null,
          stat?.last_run ? h('span', { class: 'meta num' }, when(stat.last_run)) : null,
          removeX(t('ui.remove'), () => { d.splice(i, 1); app.render('cx') }))),
      h('div', { class: 'row wrap' },
        h('label', { class: 'row' }, sw(r.mine, () => { r.mine = !r.mine; app.render('cx') }), t('tk.mine')),
        h('label', { class: 'row' }, sw(r.unassigned, () => { r.unassigned = !r.unassigned; app.render('cx') }), t('tk.unassigned'))),
      v.types.length ? listPick(t('tk.types'), v.types, r.types, (x) => x) : null,
      listPick(t('tk.channels'), v.channels, r.channels, chanName),
      h('div', { class: 'g3' },
        field(t('tk.angry'), select(r.angry, ['any', 'yes', 'no'].map((x) => [x, t('tk.angry_' + x)]), (x) => { r.angry = x })),
        numIn('wait_min', t('tk.wait')),
        field(t('tk.priority'), select(r.priority, PRI.map((x) => [x, t('tk.pri.' + x)]), (x) => { r.priority = x }))),
      h('div', { class: 'g3' }, numIn('due_hours', t('tk.due')), field(t('tk.project'), input(r.project, (x) => { r.project = x }, { maxlength: 200 }))),
      tagPick(r.tags))
  }
  function viewTaskRules() {
    const v = S.tkRules
    if (!v) return loading()
    if (!S.tkDraft) S.tkDraft = structuredClone(v.rules.map((x) => x.rule))
    const d = S.tkDraft
    const me = v.people.length
      ? field(t('tk.me'), select(v.me, [['', t('tk.me_none')], ...v.people.map((p) => [p.id, p.name])], async (x) => { await load(() => call('set_me', { person: x })); refreshTasks() }, { class: 'auto' }))
      : null
    return h('div', { class: 'stack g12' },
      h('div', { class: 'row wrap between' }, me, h('div', { class: 'row' }, v.default ? badge(t('tk.default')) : null)),
      !v.me && d.some((r) => r.mine) ? h('div', { class: 'meta' }, t('tk.me_hint')) : null,
      d.map((r, i) => ruleCard(r, i, v)),
      h('div', { class: 'row between' }, btn('outline sm', t('tk.add_rule'), () => { d.push({ id: '', name: '', enabled: true, mine: false, unassigned: false, types: [], channels: [], angry: 'any', wait_min: 0, tags: [], priority: 'medium', due_hours: 0, project: '', to_app: false }); app.render('cx') }),
        btn('sm', t('ui.save'), async () => { const r = await load(() => call('save_task_rules', { rules: d })); if (r) { S.tkRules = r; S.tkDraft = null; toast(t('ui.saved'), 'ok'); app.render('cx') } })))
  }
  /** The tasks sub of the respond tab. */
  function viewTasks() {
    return h('div', { class: 'stack g12' },
      h('div', { class: 'between' }, seg(S.tkTab, [['rules', t('tk.rules')], ['list', t('tk.list')]], (x) => { S.tkTab = x; app.render('cx') }),
        btn('outline sm', t('tk.run'), async () => { S.tk = await load(() => call('run_tasks', { limit: 100 })) ?? S.tk; refreshTasks() })),
      S.tkTab === 'rules' ? viewTaskRules() : viewTaskList(), viewDrawer())
  }
  const tasksLabel = () => [t('tk.tab'), S.tk?.late ? count(S.tk.late) : null]

  // ---------- the tabs ----------
  function reload() {
    const tab = app.tab()
    if (tab === 'todo') return refreshInbox()
    if (tab === 'now') return refreshNow()
    if (tab === 'voc') return refreshVoc()
    if (tab === 'agents') return refreshAgents()
    if (tab === 'data') return refreshData(data.S.tab)
  }
  function openAgents(sub) { if (sub) S.agTab = sub; S.list = null }
  function dataSub(sub) {
    if (sub === 'connect') return { body: viewConnect(), over: S.peek ? viewPeek() : null }
    return { body: viewTemplate() }
  }
  function escape() {
    if (S.drawer) S.drawer = null
    else if (app.tab() === 'todo' && S.detail) S.detail = false
    else if (S.peek) S.peek = null
    else return
    app.render('cx')
  }
  const editing = () => !!(S.edit || S.peek || S.drawer?.edit || S.tkDraft && app.tab() === 'act')
  return { S, viewInbox, refreshInbox, replies: () => S.box?.counts.reply ?? 0, viewTasks, tasksLabel, refreshTasks, viewNowTop, viewVoc, viewAgents, dataSub, refreshNow, refreshVoc, refreshAgents, refreshData, openAgents, reload, escape, editing, openTicket, PARTS }
})()
