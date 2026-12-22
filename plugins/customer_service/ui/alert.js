// Alert rules and the alerts they raised.
const alerts = (() => {
  const { t, errorText, call } = scope('alert')
  const render = () => app.render('alert')
  const S = {
    ov: null, busy: false, list: null, fresh: [], range: '30',
    rules: false, kind: 'all', edit: null, editError: '', filterOpts: null, preview: null, previewError: '', previewTimer: null, projects: null,
  }
  const KINDS = ['scheduled', 'anomaly', 'threshold', 'report', 'angry', 'keyword_spike', 'combo']
  const CX = ['angry', 'keyword_spike', 'combo']
  const watches = (k) => k === 'anomaly' || k === 'threshold'
  function trend(series, lines, marks, target, targetLabel) {
    return board.chartBox((w, hh) => board.chart({ w, h: hh, label: t('ui.preview'), labels: series.map((p) => p.t), series: [{ values: series.map((p) => p.value) }, ...lines], kind: 'line', marks, target, showTarget: target != null, targetLabel }), 170, 'chart mt12')
  }

  // ---------- data ----------
  async function refresh() {
    try {
      const [ov] = await Promise.all([call('overview'), loadAlerts()])
      S.ov = ov
    } catch (err) {
      toast(errorText(err))
    }
    render()
  }
  async function act(fn, after) {
    if (S.busy) return
    S.busy = true
    try {
      const r = await fn()
      if (after) await after(r)
    } catch (err) {
      toast(errorText(err))
    } finally {
      S.busy = false
      await refresh()
    }
  }
  const num = (v) => new Intl.NumberFormat(lang, { maximumFractionDigits: 2 }).format(v)
  const weekdayName = (n) => new Intl.DateTimeFormat(lang, { weekday: 'short' }).format(new Date(2024, 0, n))
  function tzLabel(name) {
    if (!name) return ''
    try {
      const p = new Intl.DateTimeFormat('en-US', { timeZone: name, timeZoneName: 'shortOffset' }).formatToParts(new Date()).find((x) => x.type === 'timeZoneName')?.value || ''
      return `${name} (${p.replace('GMT', 'UTC') || 'UTC'})`
    } catch { return name }
  }

  const metrics = () => S.ov?.metrics ?? []
  const metricById = (id) => metrics().find((m) => m.id === id || m.name === id)
  const metricName = (id) => metricById(id)?.name ?? id
  const unitOf = (id) => metricById(id)?.unit ?? ''

  // ---------- texts shared by the screens ----------
  const kindBadge = (k) => badge(t('kind.' + k))
  function baseText(grain, n) { return t('cond.base_' + grain, { n }) }
  function condText(r) {
    if (r.kind === 'anomaly') {
      if (r.method === 'percent') return t('cond.percent', { base: baseText(r.grain, r.baseline), value: pct(r.value) })
      return t('cond.stddev_' + (r.direction || 'both'), { value: num(r.value) })
    }
    if (r.kind === 'threshold') return t('cond.' + (r.op === 'lt' ? 'lt' : 'gt'), { value: fmtNum(r.value, unitOf(r.metrics[0])) })
    if (r.kind === 'report') return t('cond.report')
    if (r.kind === 'angry') return t('cond.angry')
    if (r.kind === 'keyword_spike') return t('cond.keyword_spike', { keyword: r.keyword || t('ui.any_keyword'), value: pct(r.kw_pct), n: r.kw_min })
    if (r.kind === 'combo') return t('cond.combo', { metric: t('cond.' + (r.op === 'lt' ? 'lt' : 'gt'), { value: fmtNum(r.value, unitOf(r.metrics[0])) }), keyword: r.keyword || t('ui.any_keyword') })
    return t('cond.scheduled_' + r.grain)
  }
  function scheduleText(r) {
    if (r.check === 'hourly') return t('sched.hourly')
    if (r.check === 'instant') return t('sched.instant')
    if (r.check === 'monthly') return t('sched.monthly', { time: r.time })
    if (r.check === 'quarterly') return t('sched.quarterly', { time: r.time })
    if (r.check === 'weekdays') return t('sched.weekdays', { time: r.time })
    if (r.check === 'weekly') return t('sched.weekly', { day: weekdayName(r.weekday), time: r.time })
    return t('sched.daily', { time: r.time })
  }
  function filterText(filters) {
    return (filters || []).filter((f) => ['eq', 'in'].includes(f.op)).map((f) => `${fieldLabel(f.field)} ${f.values.join(', ')}`).join(', ')
  }
  function fieldLabel(f) {
    const opt = S.filterOpts?.find((x) => x.field === f)
    return opt?.name ?? (f.startsWith('ai:') ? '' : f)
  }
  function lastRun(r) {
    const l = r.last_run
    if (!r.enabled) return [h('div', { class: 'num' }, l ? whenShort(l.at) : '-'), h('div', { class: 'sub' }, t('run.off'))]
    if (!l) return [h('div', {}, '-')]
    let line
    if (l.slack_error) line = h('div', { class: 'sub' }, t('run.slack_failed', { error: errorText({ message: l.slack_error }) }))
    else if (l.outcome === 'alert' || l.outcome === 'duplicate') line = h('div', { class: 'sub row', style: 'gap:6px' }, dot('danger'), t('run.alert'))
    else if (l.outcome === 'error') line = h('div', { class: 'sub error ellipsis', style: 'max-width:220px' }, errorText({ message: l.error }))
    else line = h('div', { class: 'sub' }, t('run.' + l.outcome))
    return [h('div', { class: 'num' }, whenShort(l.at)), line]
  }
  function destChips(r) {
    const slackBad = r.last_run?.slack_error
    return h('div', { class: 'chips' }, badge(t('dest.app')), r.dest?.slack ? badge(t('dest.slack'), slackBad ? 'danger' : '') : null, r.dest?.task ? badge(t('dest.task')) : null)
  }

  // ---------- rules ----------
  function viewRules() {
    const rules = S.ov.rules
    const n = (k) => rules.filter((r) => r.kind === k).length
    if (!rules.length) return metrics().length ? empty(t('ui.no_rules_title'), t('ui.no_rules')) : empty(t('ui.no_metrics_title'), t('ui.no_metrics'), btn('', t('ui.connect_data'), () => app.open('data', 'sources')))
    const top = h('div', { class: 'toolbar' },
      seg(S.kind, [['all', [t('ui.all'), count(rules.length)]], ...KINDS.map((k) => [k, [t('kind.' + k), count(n(k))]])], (v) => { S.kind = v; render() }),
      h('span', { class: 'meta' }, tzLabel(S.ov.timezone?.name) || S.ov.timezone?.label))
    const shown = rules.filter((r) => S.kind === 'all' || r.kind === S.kind)
    const rows = shown.map((r) => {
      const ftext = filterText(r.filters)
      const mtext = r.metrics.length > 1 ? t('ui.metric_more', { name: metricName(r.metrics[0]), n: r.metrics.length - 1 }) : metricName(r.metrics[0])
      return h('tr', { class: 'click', onclick: () => openEdit(r) },
        h('td', { style: 'width:64px' }, sw(r.enabled, (ev) => { ev.stopPropagation(); toggleRule(r) })),
        h('td', {}, h('b', {}, r.name)),
        h('td', {}, kindBadge(r.kind)),
        h('td', {}, h('div', { class: 'cell' }, mtext), ftext ? h('div', { class: 'sub' }, ftext) : null),
        h('td', {}, condText(r)),
        h('td', { class: 'num' }, scheduleText(r)),
        h('td', {}, destChips(r)),
        h('td', {}, lastRun(r)))
    })
    return h('div', {}, top,
      h('div', { class: 'card pad0 tablewrap mt12' }, h('table', { class: 'tbl' },
        h('tr', {}, [t('ui.col_on'), t('ui.col_rule'), t('ui.col_kind'), t('ui.col_metric'), t('ui.col_condition'), t('ui.col_schedule'), t('ui.col_dest'), t('ui.col_last')].map((x) => h('th', {}, x))),
        rows)))
  }

  function toggleRule(r) {
    act(() => call('save_rule', { rule: { ...r, enabled: !r.enabled } }))
  }

  // ---------- edit ----------
  function blankRule(metric) {
    const m = metricById(metric) ?? metrics()[0]
    return {
      id: '', name: '', kind: 'anomaly', enabled: true, metrics: m ? [m.id] : [], filters: [], grain: 'day', baseline: 14,
      method: 'percent', direction: 'both', op: 'gt', value: -10, check: 'hourly', time: '09:00', weekday: 1,
      window_from: '09:00', window_to: '22:00', timezone: '', repeat_hours: 24, dest: { slack: false, task: false, project: '' },
      include: [], keyword: '', kw_pct: 50, kw_min: 10,
    }
  }
  function openEdit(r, metric) {
    S.edit = r ? JSON.parse(JSON.stringify(r)) : blankRule(metric)
    S.editError = ''
    S.preview = null
    S.filterOpts = null
    render()
    loadFilterOpts()
    schedulePreview(0)
    loadProjects()
  }
  function closeEdit() { S.edit = null; S.preview = null; render() }
  function change(fn, opts = {}) {
    fn(S.edit)
    S.editError = ''
    render()
    if (opts.filters) loadFilterOpts()
    schedulePreview()
  }
  async function loadFilterOpts() {
    const e = S.edit
    if (!e || !watches(e.kind) || !e.metrics[0]) { S.filterOpts = []; return }
    const metric = e.metrics[0]
    try {
      const r = await call('filter_options', { metric })
      if (S.edit?.metrics[0] === metric) { S.filterOpts = r.fields; render() }
    } catch { S.filterOpts = [] }
  }
  async function loadProjects() {
    if (S.projects) return
    try {
      const r = await hostCall('projects.list', {})
      const list = Array.isArray(r) ? r : r?.projects ?? r?.items ?? []
      S.projects = list.map((p) => ({ id: p.id ?? p.key ?? p.name, name: p.name ?? p.title ?? p.id })).filter((p) => p.id)
    } catch { S.projects = [] }
    render()
  }
  function schedulePreview(delay = 400) {
    clearTimeout(S.previewTimer)
    S.previewTimer = setTimeout(loadPreview, delay)
  }
  async function loadPreview() {
    const e = S.edit
    const needsMetric = !['angry', 'keyword_spike'].includes(e?.kind) && !(e?.kind === 'report' && e.include?.length)
    if (!e || (needsMetric && !e.metrics.length)) { S.preview = null; render(); return }
    const sent = JSON.stringify(e)
    try {
      const p = await call('preview_rule', { rule: { ...e, name: e.name || t('ui.new_rule') } })
      if (JSON.stringify(S.edit) === sent) { S.preview = p; S.previewError = ''; render() }
    } catch (err) {
      if (JSON.stringify(S.edit) === sent) { S.preview = null; S.previewError = errorText(err); render() }
    }
  }
  function setKind(e, k) {
    const was = watches(e.kind)
    e.kind = k
    e.include = k === 'report' ? (e.include?.length ? e.include : ['voc_top', 'keywords', 'ltv', 'staffing', 'agents']) : []
    if (CX.includes(k)) {
      e.filters = []
      if (k === 'angry') { e.metrics = []; e.check = 'instant'; e.grain = 'day'; return }
      if (k === 'keyword_spike') { e.metrics = []; e.check = 'daily'; if (!['day', 'week'].includes(e.grain)) e.grain = 'day'; return }
      e.metrics = e.metrics.slice(0, 1)
      if (!e.metrics.length && metrics()[0]) e.metrics = [metrics()[0].id]
      if (e.op !== 'lt' && e.op !== 'gt') e.op = 'gt'
      if (['instant', 'monthly', 'quarterly'].includes(e.check)) e.check = 'daily'
      if (e.grain === 'hour' || e.grain === 'month') e.grain = 'day'
      return
    }
    if (['instant', 'monthly', 'quarterly'].includes(e.check) && k !== 'report') e.check = 'daily'
    if (watches(k) && !e.metrics.length && metrics()[0]) e.metrics = [metrics()[0].id]
    if (watches(k)) {
      e.metrics = e.metrics.slice(0, 1)
      if (!was) { e.check = 'hourly'; e.grain = 'day' }
      if (k === 'threshold' && e.op !== 'lt' && e.op !== 'gt') e.op = 'gt'
      if (k === 'threshold') { const last = S.preview?.series?.at(-1)?.value; e.value = last != null ? Number(last.toPrecision(2)) : 0 }
      if (k === 'anomaly') { e.method = 'percent'; e.value = -10 }
      if (k === 'anomaly' && e.method === 'percent' && e.value === 0) e.value = -10
    } else {
      e.filters = []
      if (e.check === 'hourly') e.check = k === 'report' ? 'weekly' : 'weekdays'
      if (e.grain === 'hour') e.grain = 'day'
      if (k === 'report' && was) { e.grain = 'week'; e.check = 'weekly' }
    }
  }
  const BASES = [['hour', 24], ['day', 7], ['day', 14], ['day', 28], ['week', 4], ['week', 8]]
  function viewEdit() {
    const e = S.edit
    const mOpts = metrics().map((m) => [m.id, m.name])
    const kinds = h('div', { class: 'kindpick' }, KINDS.map((k) => h('button', { type: 'button', class: e.kind === k ? 'on' : '', onclick: () => change((x) => setKind(x, k), { filters: true }) }, h('span', { class: 'radio' + (e.kind === k ? ' on' : '') }), t('kind.' + k))))
    let metricRow, condRow
    if (e.kind === 'angry' || e.kind === 'keyword_spike') {
      metricRow = null
    } else if (e.kind === 'combo') {
      metricRow = field(t('ui.metric'), select(e.metrics[0], mOpts, (v) => change((x) => { x.metrics = [v] })))
    } else if (watches(e.kind)) {
      const fopts = [['', t('ui.no_filter')]]
      for (const f of S.filterOpts ?? []) for (const v of f.values) fopts.push([JSON.stringify([f.field, v]), `${f.name} ${v}`])
      const cur = e.filters.find((f) => f.op === 'eq' && f.values.length === 1)
      const curKey = cur ? JSON.stringify([cur.field, cur.values[0]]) : ''
      if (cur && !fopts.some(([k]) => k === curKey)) fopts.push([curKey, `${fieldLabel(cur.field)} ${cur.values[0]}`])
      metricRow = h('div', { class: 'cols2' },
        field(t('ui.metric'), select(e.metrics[0], mOpts, (v) => change((x) => { x.metrics = [v]; x.filters = [] }, { filters: true }))),
        field(t('ui.filter'), select(curKey, fopts, (v) => change((x) => { x.filters = v ? [{ field: JSON.parse(v)[0], op: 'eq', values: [JSON.parse(v)[1]] }] : [] }))))
    } else {
      const left = mOpts.filter(([id]) => !e.metrics.includes(id))
      metricRow = field(t('ui.metrics'), h('div', { class: 'chips', style: 'min-height:32px' },
        e.metrics.map((id, i) => h('span', { class: 'chip' }, metricName(id), h('button', { class: 'x', type: 'button', 'aria-label': t('ui.remove'), onclick: () => change((x) => x.metrics.splice(i, 1)) }, '×'))),
        left.length ? h('select', { class: 'chip add', onchange: (ev) => { const v = ev.target.value; if (v) change((x) => x.metrics.push(v)) } }, h('option', { value: '' }, t('ui.add_metric')), left.map(([id, name]) => h('option', { value: id }, name))) : null))
    }
    const valueInput = () => input(e.value, (v) => { const n = Number(v); if (v.trim() !== '' && isFinite(n)) { e.value = n; schedulePreview() } }, { type: 'number', step: 'any', 'data-k': 'value', class: 'num' })
    if (e.kind === 'anomaly') {
      const bases = BASES.slice()
      if (!bases.some(([g, n]) => g === e.grain && n === e.baseline)) bases.push([e.grain, e.baseline])
      condRow = h('div', { class: 'stack g12' },
        h('div', { class: 'g3' },
          field(t('ui.baseline'), select(`${e.grain}:${e.baseline}`, bases.map(([g, n]) => [`${g}:${n}`, t('ui.base_avg', { base: baseText(g, n) })]), (v) => change((x) => { const [g, n] = v.split(':'); x.grain = g; x.baseline = Number(n); if (g === 'hour') x.check = 'hourly' }))),
          field(t('ui.method'), select(e.method, [['percent', t('method.percent')], ['stddev', t('method.stddev')]], (v) => change((x) => { x.method = v; x.value = v === 'percent' ? -10 : 3 }))),
          field(e.method === 'percent' ? t('ui.value_pct') : t('ui.value_times'), valueInput())),
        e.method === 'stddev' ? h('div', { class: 'g3' }, field(t('ui.direction'), select(e.direction, [['both', t('dir.both')], ['up', t('dir.up')], ['down', t('dir.down')]], (v) => change((x) => { x.direction = v })))) : null)
    } else if (e.kind === 'threshold') {
      condRow = h('div', { class: 'g3' },
        field(t('ui.grain'), select(e.grain, [['hour', t('grain.hour')], ['day', t('grain.day')], ['week', t('grain.week')]], (v) => change((x) => { x.grain = v; if (v === 'hour') x.check = 'hourly' }))),
        field(t('ui.op'), select(e.op, [['gt', t('op.gt')], ['lt', t('op.lt')]], (v) => change((x) => { x.op = v }))),
        field(unitOf(e.metrics[0]) ? t('ui.value_unit', { unit: unitOf(e.metrics[0]) }) : t('ui.value'), valueInput()))
    } else if (e.kind === 'angry') {
      condRow = null
    } else if (e.kind === 'keyword_spike' || e.kind === 'combo') {
      const kwRow = h('div', { class: 'g3' },
        field(t('ui.keyword'), input(e.keyword, (v) => { e.keyword = v; schedulePreview() }, { 'data-k': 'kw', maxlength: 40, placeholder: t('ui.any_keyword') })),
        field(t('ui.kw_pct'), input(e.kw_pct, (v) => { const n = Number(v); if (isFinite(n) && n > 0) { e.kw_pct = n; schedulePreview() } }, { type: 'number', 'data-k': 'kwp', class: 'num' })),
        field(t('ui.kw_min'), input(e.kw_min, (v) => { const n = Number(v); if (isFinite(n) && n >= 1) { e.kw_min = Math.round(n); schedulePreview() } }, { type: 'number', 'data-k': 'kwm', class: 'num' })))
      const grainRow = field(t('ui.compare'), select(e.grain, [['day', t('compare.day')], ['week', t('compare.week')]], (v) => change((x) => { x.grain = v })))
      condRow = e.kind === 'combo'
        ? h('div', { class: 'stack g12' }, h('div', { class: 'g3' }, grainRow,
          field(t('ui.op'), select(e.op, [['gt', t('op.gt')], ['lt', t('op.lt')]], (v) => change((x) => { x.op = v }))),
          field(unitOf(e.metrics[0]) ? t('ui.value_unit', { unit: unitOf(e.metrics[0]) }) : t('ui.value'), valueInput())), kwRow)
        : h('div', { class: 'stack g12' }, h('div', { class: 'cols2' }, grainRow), kwRow)
    } else {
      condRow = h('div', { class: 'stack g12' },
        h('div', { class: 'cols2' }, field(t('ui.compare'), select(e.grain, [['day', t('compare.day')], ['week', t('compare.week')], ...(e.kind === 'report' ? [['month', t('compare.month')]] : [])], (v) => change((x) => { x.grain = v; if (v === 'month' && !['monthly', 'quarterly'].includes(x.check)) x.check = 'monthly'; if (v !== 'month' && ['monthly', 'quarterly'].includes(x.check)) x.check = 'weekly' })))),
        e.kind === 'report' ? field(t('ui.include'), h('div', { class: 'chips' }, cx.PARTS.map((p) => {
          const on = (e.include ?? []).includes(p)
          return h('button', { type: 'button', class: 'chip' + (on ? ' on' : ''), 'aria-pressed': String(on), onclick: () => change((x) => { x.include = on ? x.include.filter((y) => y !== p) : [...(x.include ?? []), p] }) }, t('part.' + p))
        }))) : null)
    }
    const main = h('div', { class: 'card stack g16' },
      field(t('ui.name'), input(e.name, (v) => { e.name = v; S.editError = '' }, { 'data-k': 'name', maxlength: 120 })),
      field(t('ui.kind'), kinds), metricRow, condRow)

    // schedule
    const checks = e.kind === 'angry' ? ['instant'] : watches(e.kind) || e.kind === 'combo' ? ['hourly', 'daily', 'weekdays', 'weekly'] : e.kind === 'report' ? ['daily', 'weekdays', 'weekly', 'monthly', 'quarterly'] : ['daily', 'weekdays', 'weekly']
    const zones = (() => { let z = []; try { z = Intl.supportedValuesOf('timeZone') } catch {} return z })()
    const localName = S.ov.timezone?.name
    const tzOpts = [['', t('ui.tz_local', { zone: tzLabel(localName) || S.ov.timezone?.label || '' })], ...zones.filter((z) => z !== localName || e.timezone === z).map((z) => [z, tzLabel(z)])]
    if (e.timezone && !zones.includes(e.timezone)) tzOpts.push([e.timezone, e.timezone])
    const windows = [['00:00-23:00', t('win.all')], ['09:00-18:00', '09:00~18:00'], ['09:00-22:00', '09:00~22:00'], ['08:00-20:00', '08:00~20:00']]
    const wkey = `${e.window_from}-${e.window_to}`
    if (!windows.some(([k]) => k === wkey)) windows.push([wkey, `${e.window_from}~${e.window_to}`])
    const timeField = e.check === 'instant' ? null : e.check === 'hourly'
      ? field(t('ui.window'), select(wkey, windows, (v) => change((x) => { const [a, b] = v.split('-'); x.window_from = a; x.window_to = b })))
      : field(t('ui.time'), input(e.time, (v) => { if (/^([01]\d|2[0-3]):[0-5]\d$/.test(v)) change((x) => { x.time = v }) }, { type: 'time', 'data-k': 'time' }))
    const sched = h('div', { class: 'card stack g16' }, h('h3', {}, t('ui.schedule')),
      h('div', { class: 'cols2' },
        field(t('ui.check'), select(e.check, checks.map((c) => [c, t('check.' + c)]), (v) => change((x) => { x.check = v; if (v === 'hourly' && x.grain === 'week') x.grain = 'day'; if (['monthly', 'quarterly'].includes(v)) x.grain = 'month'; else if (x.grain === 'month') x.grain = 'week' }))),
        field(t('ui.timezone'), select(e.timezone, tzOpts, (v) => change((x) => { x.timezone = v }))),
        e.check === 'weekly' ? field(t('ui.weekday'), select(e.weekday, [1, 2, 3, 4, 5, 6, 7].map((d) => [d, weekdayName(d)]), (v) => change((x) => { x.weekday = Number(v) }))) : null,
        timeField,
        watches(e.kind) ? field(t('ui.repeat'), select(e.repeat_hours, [[0, t('repeat.every')], [1, t('repeat.h', { n: 1 })], [6, t('repeat.h', { n: 6 })], [24, t('repeat.h', { n: 24 })], [168, t('repeat.week')]], (v) => change((x) => { x.repeat_hours = Number(v) }))) : null))

    return h('div', {},
      S.editError ? h('div', { class: 'error', style: 'margin-bottom:8px' }, S.editError) : null,
      h('div', { class: 'split' },
        h('div', { class: 'stack g12' }, main, sched),
        h('div', { class: 'stack g12' }, viewDest(e), viewPreview(e), viewSample(e))))
  }

  function viewDest(e) {
    const sl = S.ov.slack || {}
    const slackBadge = !sl.set ? badge(t('ui.not_connected')) : !sl.valid ? badge([dot('danger'), t('ui.bad_webhook')]) : badge([dot('ok'), t('ui.connected')])
    const projects = S.projects ?? []
    return h('div', { class: 'card' }, h('h3', {}, t('ui.dest')),
      h('div', { class: 'list dest mt8' },
        h('div', { class: 'li' }, sw(true, null, 'fixed'), h('span', { class: 'grow' }, t('dest.app_full')), badge(t('ui.always'))),
        h('div', { class: 'li sub-row' },
          sw(e.dest.slack, () => change((x) => { x.dest.slack = !x.dest.slack })), h('span', { class: 'grow' }, t('dest.slack_full')), slackBadge,
          e.dest.slack ? h('div', { class: 'sub' },
            h('input', { class: 'mono grow', readonly: true, value: sl.masked || '', placeholder: t('ui.webhook_placeholder'), style: 'font-size:12px' }),
            btn('sm outline', t('ui.test_send'), testSlack, { disabled: !sl.set || !sl.valid })) : null,
          e.dest.slack && !sl.set ? h('div', { class: 'meta', style: 'width:100%' }, t('ui.slack_setup')) : null),
        h('div', { class: 'li sub-row' },
          sw(e.dest.task, () => change((x) => { x.dest.task = !x.dest.task })), h('span', { class: 'grow' }, t('dest.task_full')),
          e.dest.task && projects.length ? h('div', { class: 'sub' }, select(e.dest.project, [['', t('ui.default_list')], ...projects.map((p) => [p.id, t('ui.list_name', { name: p.name })])], (v) => change((x) => { x.dest.project = v }))) : null)))
  }

  function viewPreview(e) {
    const p = S.preview
    if (!watches(e.kind)) {
      return h('div', { class: 'card' }, h('h3', {}, t('ui.preview')),
        S.previewError ? h('div', { class: 'error mt12' }, S.previewError)
          : !p ? h('div', { class: 'meta mt12' }, t('ui.loading'))
          : h('ul', { class: 'lines mt12' }, (p.sample?.lines ?? []).map((l) => h('li', {}, l))))
    }
    const title = t('ui.preview_' + e.grain, { n: p?.count ?? (e.grain === 'hour' ? 72 : e.grain === 'week' ? 12 : 30) })
    let body
    if (S.previewError) body = h('div', { class: 'error mt12' }, S.previewError)
    else if (!p) body = h('div', { class: 'meta mt12' }, t('ui.loading'))
    else if (!p.series.length) body = h('div', { class: 'meta mt12' }, t('ui.no_data'))
    else {
      const idx = new Map(p.series.map((x, i) => [x.t, i]))
      const bound = (k) => p.series.map((x) => p.bounds.find((b) => b.t === x.t)?.[k] ?? null)
      const lines = ['line', 'hi', 'lo'].filter((k) => p.bounds.some((b) => b[k] != null)).map((k) => ({ values: bound(k), dash: true }))
      body = trend(p.series, lines, p.hits.map((x) => idx.get(x)).filter((i) => i != null))
    }
    return h('div', { class: 'card' },
      h('div', { class: 'between' }, h('h3', {}, title), p ? (p.hits.length ? badge([dot('danger'), t('ui.hits_n', { n: p.hits.length })]) : badge(t('ui.hits_none'))) : null),
      body)
  }

  function viewSample(e) {
    const s = S.preview?.sample
    return h('div', { class: 'card' }, h('h3', {}, e.dest.slack ? t('ui.slack_message') : t('ui.message')),
      s ? h('div', { class: 'msg mt12' },
        h('b', {}, e.name || t('ui.new_rule')),
        watches(e.kind) ? h('div', {}, s.lines[0]) : h('ul', { class: 'lines' }, s.lines.map((l) => h('li', {}, l))),
        h('div', { class: 'meta' }, s.at)) : h('div', { class: 'meta mt12' }, S.previewError ? '-' : t('ui.loading')))
  }

  async function saveRule() {
    S.editError = ''
    try {
      const r = await call('save_rule', { rule: S.edit })
      S.edit = r
      await refresh()
      toast(t('ui.saved'), 'ok')
    } catch (err) {
      S.editError = errorText(err)
      render()
    }
  }
  async function runNow() {
    if (S.busy) return
    S.busy = true
    render()
    try {
      const saved = await call('save_rule', { rule: S.edit })
      const r = await call('run_rule', { id: saved.id })
      S.edit = r.rule ?? saved
      if (r.outcome === 'error') toast(errorText({ message: r.error }))
      else toast(t('run.' + r.outcome), r.outcome === 'alert' || r.outcome === 'sent' ? 'ok' : 'info')
    } catch (err) {
      S.editError = errorText(err)
    }
    S.busy = false
    await refresh()
  }
  async function deleteRule() {
    const e = S.edit
    if (!(await confirmAsk(t('ui.delete_q', { name: e.name }), t('ui.delete')))) return
    await act(() => call('delete_rule', { id: e.id }), () => { S.edit = null; S.preview = null })
  }
  async function testSlack() {
    try {
      await call('test_slack')
      toast(t('ui.test_sent'), 'ok')
    } catch (err) {
      toast(errorText(err))
    }
  }

  // ---------- history ----------
  async function loadAlerts() {
    const since = S.range === 'all' ? undefined : new Date(Date.now() - Number(S.range) * 864e5).toISOString().slice(0, 19) + 'Z'
    try {
      const [shown, fresh] = await Promise.all([call('alerts', { since }), call('alerts', { status: 'new' })])
      S.list = shown.alerts
      S.fresh = fresh.alerts
    } catch (err) {
      toast(errorText(err))
    }
  }
  /** The alert with this id, read from the server when the list does not hold it. */
  async function find(id) {
    const known = [...(S.list ?? []), ...S.fresh].find((a) => a.id === id)
    if (known) return known
    const a = await call('alert', { id })
    S.list = [a, ...(S.list ?? [])]
    return a
  }
  function viewDeliveries(a) {
    const label = (d) => d.kind === 'app' ? t('dest.app_full') : d.kind === 'slack' ? t('dest.slack') : t('dest.task_named', { title: t('ui.task_title', { rule: a.title }) })
    return h('div', { class: 'list' }, a.deliveries.map((d) => h('div', { class: 'li' },
      dot(d.ok ? 'ok' : 'danger'),
      h('span', { class: 'grow ellipsis' }, d.ok ? label(d) : t('ui.delivery_failed', { what: label(d), error: errorText({ message: d.error }) })),
      d.ok && d.kind === 'task' && d.ref ? btn('sm ghost', t('ui.open'), () => openTask(d.ref))
        : d.ok ? h('span', { class: 'meta num' }, t('ui.sent_at', { time: whenShort(d.at) }))
        : d.kind !== 'app' ? btn('sm outline', t('ui.resend'), () => act(() => call('resend', { id: a.id, kind: d.kind }))) : null)))
  }
  /** One line under an alert's title: `환불 문의 수 21건`. */
  function brief(a) {
    const i = a.items[0]
    return watches(a.kind) && i ? `${i.name} ${fmtNum(i.value, i.unit)}` : t('kind.' + a.kind)
  }
  function viewAlert(a) {
    const i = a.items[0], b = a.basis
    const isNew = a.status === 'new'
    const head = h('div', { class: 'between', style: 'align-items:flex-start' },
      h('div', { class: 'grow' }, h('h2', { class: 'row' }, isNew ? dot('danger', t('status.new')) : null, h('span', { class: 'grow' }, a.title)), h('p', { class: 'meta num mt4' }, `${t('kind.' + a.kind)} · ${when(a.at, a.timezone)}`)),
      h('div', { class: 'row' },
        watches(a.kind) && i ? btn('outline sm', t('ui.analyze'), () => board.analyze(i.metric)) : null,
        isNew ? btn('outline sm', t('ui.ack'), () => act(() => call('ack', { id: a.id }))) : badge(t('status.acked'))))
    if (!watches(a.kind)) return h('div', { class: 'card stack g12' }, head, h('ul', { class: 'lines' }, a.summary.map((l) => h('li', {}, l))), viewDeliveries(a))
    const unitSplit = (v, unit) => { const s = fmtNum(v, unit); return unit && s.endsWith(unit) && CJK() ? [s.slice(0, -unit.length), h('small', {}, unit)] : s }
    const stat = (k, v) => h('div', { class: 'stat' }, h('div', { class: 'k' }, k), h('div', { class: 'v' }, v))
    const line = a.kind === 'anomaly' ? b?.mean : b?.limit
    const lineName = a.kind === 'anomaly' ? t('ui.base_avg', { base: baseText(a.grain, a.baseline) }) : t('ui.limit')
    const diff = a.kind === 'anomaly' ? b?.change_pct : b?.limit ? (i.value - b.limit) / Math.abs(b.limit) * 100 : null
    return h('div', { class: 'card stack g12' }, head,
      h('div', { class: 'stats' }, stat(i?.name, unitSplit(i?.value, i?.unit)), stat(lineName, unitSplit(line, i?.unit)), diff == null ? null : stat(t('ui.diff'), pct(diff))),
      a.series.length ? trend(a.series, [], [a.series.length - 1], line, `${lineName} ${fmtNum(line, i?.unit)}`) : null,
      viewDeliveries(a))
  }
  async function ackAll() {
    await act(() => call('ack', { all: true }))
  }

  // ---------- rules, shown over the second tab ----------
  function openRules(on = true) { S.rules = on; S.edit = null; render() }
  async function newRule(metric) {
    app.open('act', 'alerts')
    if (!S.ov) await refresh()
    S.rules = true
    if (metrics().length) openEdit(null, metric)
    else render()
  }
  function viewRulesTab() {
    const back = (label, onclick) => btn('ghost sm', '← ' + label, onclick)
    if (S.edit) {
      const e = S.edit
      return {
        lead: [back(t('ui.tab_rules'), closeEdit), h('h2', { class: 'ellipsis' }, e.id ? e.name : t('ui.new_rule'))],
        actions: [e.id ? btn('danger', t('ui.delete'), deleteRule) : null, e.id ? btn('outline', t('ui.run_now'), runNow, { disabled: S.busy }) : null, btn('', t('ui.save'), saveRule, { disabled: S.busy })],
        body: viewEdit(),
      }
    }
    return { lead: [back(t('ui.back_alerts'), () => openRules(false)), h('h2', {}, t('ui.tab_rules'))], actions: [btn('', t('ui.add_rule'), () => openEdit(null), { disabled: !metrics().length })], body: viewRules() }
  }
  function escape() {
    if (S.edit) return closeEdit()
    if (S.rules) openRules(false)
  }
  return { S, refresh, loadAlerts, find, watches, brief, viewAlert, viewRulesTab, openRules, newRule, ackAll, metrics, metricName, escape }
})()
