// What to do about an alert or a question, repeat decisions and ideas.
const assist = (() => {
  const { t, errorText, call } = scope('assist')
  const render = () => app.render('assist')
  const S = {
    tab: 'alerts', ov: null, busy: false, scope: null, pop: null,
    alertId: null, asking: false, input: { metric: '', question: '' }, rec: null, edit: null, asks: [],
    dsel: null, jstatus: 'pending', jdata: null, dEdit: null, dFields: null, dError: '', objects: null, addingChoice: false,
    ideas: { metric: '', question: '', extra: [] }, ideasRec: null, ideasPast: [], ideasScope: null,
  }
  // Record times are the source's own clock: `2026-12-21 10:31:00` is shown as written.
  function recTime(s) {
    const m = /^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2}))?/.exec(String(s || ''))
    if (!m) return s || ''
    return `${Number(m[2])}/${Number(m[3])}` + (m[4] ? ` ${m[4]}:${m[5]}` : '')
  }
  const cellText = (v) => v == null ? '' : typeof v === 'number' ? fmtNum(v) : String(v)
  const docScopes = () => docs.S.ov?.scopes ?? []
  const scopeName = (sc) => sc.kind === 'vault' ? (sc.folder ? `${sc.vault} ${sc.folder}` : sc.vault || sc.name) : (sc.name || sc.id)
  const waitingFor = (r) => ['running', 'queued'].includes(r?.status)
  const working = (text) => h('div', { class: 'card' }, h('div', { class: 'row meta' }, dot('warn'), text))

  // ---------- data ----------
  async function refresh() {
    try {
      S.ov = await call('overview')
      if (!S.scope) S.scope = S.ov.scope
      if (!S.ideasScope) S.ideasScope = { ...S.ov.scope }
      if (S.tab === 'alerts') {
        S.asks = (await call('recs', { kind: 'recommend', limit: 100 })).recs.filter((r) => !r.source.alert)
        const list = alerts.S.list ?? []
        if (!S.alertId && !S.asking && list.length) await pick((list.find((a) => a.status === 'new') ?? list[0]).id)
      }
      if (S.tab === 'repeat') await loadJudgments()
      if (S.tab === 'ideas' && !S.ideasRec) await loadIdeas()
    } catch (err) {
      toast(errorText(err))
    }
    render()
  }
  async function act(fn) {
    if (S.busy) return
    S.busy = true
    render()
    try { await fn() } catch (err) { toast(errorText(err)) }
    S.busy = false
    render()
  }

  // ---------- alerts and what to do about them ----------
  /** Shows an alert with its latest recommendation. `start` makes one when there is none. */
  async function pick(id, start = false) {
    S.alertId = id
    S.asking = false
    S.edit = null
    S.rec = null
    try {
      const a = await alerts.find(id)
      if (alerts.watches(a.kind)) S.rec = await call('latest', { kind: 'recommend', alert: id })
      if (S.alertId !== id) return
      if (!S.rec && start && alerts.watches(a.kind)) return startRec()
    } catch (err) { toast(errorText(err)) }
    watchRec()
    render()
  }
  function openAsk(rec, input = { metric: '', question: '' }) {
    S.asking = true
    S.alertId = null
    S.edit = null
    S.rec = rec
    S.input = rec ? { metric: rec.source.metric, question: rec.source.question } : input
    watchRec()
    render()
  }
  async function startRec() {
    const args = { scope: S.scope }
    if (S.asking) {
      if (!S.input.metric && !S.input.question.trim()) return toast(t('error.need_input'), 'info')
      Object.assign(args, { metric: S.input.metric, question: S.input.question.trim() })
    } else args.alert = S.alertId
    S.edit = null
    await act(async () => {
      S.rec = await call('recommend', args)
      if (S.asking) S.asks = [S.rec, ...S.asks]
      watchRec()
    })
  }
  let pollTimer = null
  function watchRec() {
    clearTimeout(pollTimer)
    const target = S.tab === 'ideas' ? S.ideasRec : S.rec
    if (!waitingFor(target)) return
    pollTimer = setTimeout(async () => {
      try {
        const r = await call('rec', { id: target.id })
        if (S.rec?.id === r.id) S.rec = r
        if (S.ideasRec?.id === r.id) S.ideasRec = r
        S.asks = S.asks.map((x) => x.id === r.id ? r : x)
        S.ideasPast = S.ideasPast.map((x) => x.id === r.id ? r : x)
        if (!waitingFor(r)) render()
      } catch {}
      watchRec()
    }, 1500)
  }
  function setScope(next) {
    S.scope = next
    call('set_scope', { scope: next }).catch(() => {})
    render()
  }
  function docOn(sc, id) { return sc.docs_all || sc.docs.includes(id) }
  function toggleDoc(sc, id, on) {
    const all = docScopes().map((x) => x.id)
    let list = sc.docs_all ? all : sc.docs.filter((x) => all.includes(x))
    list = on ? [...new Set([...list, id])] : list.filter((x) => x !== id)
    return { ...sc, docs_all: list.length === all.length && all.length > 0, docs: list }
  }

  function viewList() {
    const list = alerts.S.list
    const item = (on, onclick, head, under, at) => h('button', { type: 'button', class: 'pick' + (on ? ' on' : ''), 'aria-pressed': String(on), onclick },
      h('div', { class: 'row t13 b' }, head), h('div', { class: 'between meta under' }, h('span', { class: 'ellipsis' }, under), h('span', { class: 'num', style: 'flex:none' }, at)))
    const rows = (list ?? []).map((a) => item(a.id === S.alertId, () => pick(a.id), [dot(a.status === 'new' ? 'danger' : '', a.status === 'new' ? t('ui.new_alert') : ''), h('span', { class: 'ellipsis' }, a.title)], alerts.brief(a), when(a.at, a.timezone)))
    const asks = S.asks.slice(0, 8).map((r) => item(S.asking && S.rec?.id === r.id, () => openAsk(r), h('span', { class: 'ellipsis', style: 'margin-left:16px' }, r.source.question || r.context?.title || alerts.metricName(r.source.metric)), '', when(r.at)))
    return h('div', { class: 'stack' },
      h('div', { class: 'between' },
        select(alerts.S.range, [['7', t('ui.days', { n: 7 })], ['30', t('ui.days', { n: 30 })], ['all', t('ui.all_time')]], async (v) => { alerts.S.range = v; await alerts.loadAlerts(); render() }, { class: 'sm auto', 'aria-label': t('ui.period') }),
        alerts.S.fresh.length > 1 ? btn('ghost sm', t('ui.ack_all'), alerts.ackAll) : null),
      list == null ? loading() : rows.length ? h('div', { class: 'card picks', style: 'padding:6px' }, rows)
        : empty(t('empty.no_alerts_title'), alerts.S.ov?.rules.length ? t('empty.no_alerts') : t('empty.no_rules'), alerts.S.ov?.rules.length ? null : btn('outline sm', t('ui.make_rule'), () => alerts.newRule())),
      h('div', { class: 'sec', style: 'margin-top:8px' }, h('h2', {}, t('ui.asked')), h('div', { class: 'r' }, btn('outline sm', t('ui.ask_new'), () => openAsk(null)))),
      asks.length ? h('div', { class: 'card picks', style: 'padding:6px' }, asks) : h('div', { class: 'meta' }, t('empty.no_asks')))
  }
  function scopeButton() {
    const sc = S.scope
    const row = (label, on, onchange, disabled) => h('label', { class: 'mi' + (disabled ? ' muted' : '') }, h('span', { class: 'ellipsis' }, label), h('input', { type: 'checkbox', checked: on && !disabled, disabled, onchange: (e) => onchange(e.target.checked) }))
    return h('div', { class: 'anchor' },
      btn('outline sm', t('ui.scope'), () => { S.pop = S.pop === 'scope' ? null : 'scope'; render() }, { 'aria-expanded': String(S.pop === 'scope') }),
      S.pop === 'scope' && sc ? h('div', { class: 'pop scroll', style: 'right:0;top:34px;width:260px' },
        row(t('ui.scope_metrics'), sc.metrics, (v) => setScope({ ...sc, metrics: v }), !alerts.metrics().length),
        row(t('ui.scope_knowledge'), sc.knowledge, (v) => setScope({ ...sc, knowledge: v })),
        docScopes().map((d) => row(t('ui.scope_doc', { name: scopeName(d) }), docOn(sc, d.id), (v) => setScope(toggleDoc(sc, d.id, v)))),
        docScopes().length ? null : h('button', { type: 'button', class: 'mi muted', onclick: () => { S.pop = null; app.open('doc', 'ask') } }, t('empty.no_doc_scopes'))) : null)
  }
  function evChip(e) {
    if (e.kind === 'metric') return h('span', { class: 'chip' }, h('span', { class: 'ellipsis' }, e.label), h('b', { class: 'num', style: 'flex:none' }, e.value ?? ''))
    if (e.source === 'memory') return h('span', { class: 'chip' }, t('ui.ev_knowledge', { title: e.label }))
    const name = e.path && e.label.startsWith(e.path) ? e.path.split('/').pop() + e.label.slice(e.path.length) : e.label
    return h('span', { class: 'chip', title: e.path || e.label }, h('span', { class: 'ellipsis' }, clipText(name, 40)))
  }
  function taskButton(r, x, slot, cls) {
    if (x.task != null) return h('div', { class: 'row' }, badge([dot('ok'), t('ui.task_made')]), x.task ? btn('outline sm', t('ui.open'), () => openTask(x.task)) : null)
    return btn('sm ' + cls, t('ui.make_task'), () => act(async () => { S[slot] = await call('make_task', { rec: r.id, n: x.n }); toast(t('ui.task_made'), 'ok') }), { disabled: S.busy })
  }
  function viewOption(r, o, first) {
    if (S.edit?.n === o.n) return viewOptionEdit(r, o)
    const made = o.task != null
    const toggle = (i, on) => {
      o.steps[i].on = on
      call('update_option', { rec: r.id, n: o.n, option: { steps: o.steps } }).then((x) => { S.rec = x }).catch((err) => toast(errorText(err)))
    }
    const note = (label, text) => text ? h('p', { class: 't13' }, h('span', { class: 'k' }, label + ' '), text) : null
    return h('div', { class: 'card opt stack' },
      h('div', { class: 'between', style: 'align-items:flex-start' }, h('h3', { class: 'grow' }, o.title), o.edited && !made ? badge(t('ui.edited')) : null,
        made ? null : btn('ghost sm', t('ui.edit'), () => { S.edit = { n: o.n, title: o.title, why: o.why, steps: o.steps.map((x) => ({ ...x })), effect: o.effect, risk: o.risk }; render() }),
        taskButton(r, o, 'rec', first ? '' : 'outline')),
      o.why ? h('p', { class: 't13 muted' }, o.why) : null,
      h('div', { class: 'chips' }, o.evidence.map((e) => evChip(e))),
      h('ul', { class: 'steps mt4' }, o.steps.map((st, i) => h('li', {}, h('label', { class: 'row', style: 'align-items:flex-start' }, h('input', { type: 'checkbox', checked: st.on, disabled: made, onchange: (e) => toggle(i, e.target.checked) }), h('span', {}, st.text))))),
      note(t('ui.effect'), o.effect), note(t('ui.risk'), o.risk))
  }
  function viewOptionEdit(r, o) {
    const e = S.edit
    return h('div', { class: 'card opt stack g12' },
      field(t('ui.title'), input(e.title, (v) => { e.title = v }, { 'data-k': 'title' })),
      field(t('ui.why'), h('textarea', { style: 'min-height:72px', oninput: (x) => { e.why = x.target.value } }, e.why)),
      field(t('ui.steps'), h('div', { class: 'stack' },
        e.steps.map((st, i) => h('div', { class: 'steprow' },
          h('input', { type: 'checkbox', checked: st.on, onchange: (x) => { st.on = x.target.checked } }),
          input(st.text, (v) => { st.text = v }, { 'data-k': 'step' + i }),
          btn('sm ghost', '×', () => { e.steps.splice(i, 1); render() }, { 'aria-label': t('ui.remove') }))),
        h('div', {}, btn('sm outline', t('ui.add_step'), () => { e.steps.push({ text: '', on: true }); render() })))),
      h('div', { class: 'cols2' },
        field(t('ui.effect'), input(e.effect, (v) => { e.effect = v })),
        field(t('ui.risk'), input(e.risk, (v) => { e.risk = v }))),
      h('div', { class: 'row', style: 'justify-content:flex-end' },
        btn('outline', t('ui.cancel'), () => { S.edit = null; render() }),
        btn('', t('ui.save'), () => act(async () => {
          S.rec = await call('update_option', { rec: r.id, n: o.n, option: { title: e.title, why: e.why, steps: e.steps.filter((x) => x.text.trim()), effect: e.effect, risk: e.risk } })
          S.edit = null
        }), { disabled: S.busy })))
  }
  function viewRec() {
    const r = S.rec
    const making = waitingFor(r)
    const done = r && !making && r.status !== 'error'
    const skipped = (r?.skipped ?? []).map((k) => badge(t('ui.skipped_' + k)))
    const top = sec(t('ui.recs'), r?.options?.length || null, scopeButton(), done ? btn('outline sm', t('ui.regenerate'), startRec, { disabled: S.busy }) : null)
    let body
    if (!r) body = S.asking ? null : empty(t('empty.no_recs_title'), t('empty.no_recs'), btn('sm', t('ui.get_recs'), startRec, { disabled: S.busy }))
    else if (making) body = working(t('ui.making'))
    else if (r.status === 'error') body = empty(errorText({ message: r.error }), null, btn('outline sm', t('ui.retry'), startRec))
    else if (r.status === 'empty') body = empty(t('empty.no_supported_title'), t('empty.no_supported'))
    else {
      const first = r.options.find((o) => o.task == null)
      body = r.options.map((o) => viewOption(r, o, o === first))
    }
    return h('div', {}, top, skipped.length ? h('div', { class: 'chips', style: 'margin-bottom:8px' }, skipped) : null, h('div', { class: 'stack g12' }, body))
  }
  function viewAskForm() {
    return h('div', { class: 'card stack g12' },
      h('h2', {}, t('ui.ask_title')),
      field(t('ui.metric'), select(S.input.metric, [['', t('ui.no_metric')], ...alerts.metrics().map((m) => [m.id, m.name])], (v) => { S.input.metric = v }, { 'data-k': 'metric' })),
      field(t('ui.question'), h('textarea', { 'data-k': 'question', placeholder: t('ui.question_placeholder'), oninput: (e) => { S.input.question = e.target.value } }, S.input.question)),
      h('div', { class: 'row end' }, btn('', t('ui.get_recs'), startRec, { disabled: S.busy || waitingFor(S.rec) })))
  }
  function viewAlerts() {
    const a = S.alertId ? [...(alerts.S.list ?? []), ...alerts.S.fresh].find((x) => x.id === S.alertId) : null
    let right
    if (S.asking) right = [viewAskForm(), S.rec ? viewRec() : null]
    else if (a) right = [alerts.viewAlert(a), alerts.watches(a.kind) ? viewRec() : null]
    else right = alerts.S.list?.length ? empty(t('empty.pick_alert')) : null
    return h('div', { class: 'two' }, viewList(), h('div', {}, right))
  }

  // ---------- repeat decisions ----------
  const decisions = () => S.ov?.decisions ?? []
  async function loadJudgments(scan = false) {
    if (!S.dsel || !decisions().some((d) => d.id === S.dsel)) S.dsel = decisions()[0]?.id ?? null
    if (!S.dsel) { S.jdata = null; return }
    try {
      if (scan) await call('scan', { decision: S.dsel })
      S.jdata = await call('judgments', { decision: S.dsel, status: S.jstatus })
    } catch (err) { toast(errorText(err)) }
    clearTimeout(jTimer)
    if (S.jdata?.running) jTimer = setTimeout(async () => { await loadJudgments(); render() }, 2000)
  }
  let jTimer = null
  async function judge(key, choice) {
    await act(async () => {
      await call('judge', { decision: S.dsel, key, choice })
      await refreshDecisions()
    })
  }
  async function refreshDecisions() {
    S.ov = await call('overview')
    await loadJudgments()
  }
  function pickChips(j) {
    const sg = j.suggested
    if (j.chosen) {
      const out = [h('span', { class: 'chip on' }, j.chosen)]
      if (sg && sg.choice !== j.chosen) out.push(h('button', { type: 'button', class: 'chip', onclick: () => judge(j.key, sg.choice) }, `${sg.choice} ${sg.confidence}%`))
      return h('div', { class: 'chips' }, out)
    }
    if (!sg) return null
    const low = sg.confidence < 70
    return h('div', { class: 'chips' },
      h('button', { type: 'button', class: 'chip rec', onclick: () => judge(j.key, sg.choice) }, `${sg.choice} ${sg.confidence}%`),
      sg.alts.map((x) => h('button', { type: 'button', class: 'chip', onclick: () => judge(j.key, x.choice) }, low ? `${x.choice} ${x.confidence}%` : x.choice)))
  }
  function viewRepeat() {
    if (!alerts.metrics().length) return board.noMetrics()
    if (!decisions().length) return empty(t('empty.no_decisions_title'), t('empty.no_decisions'), btn('', t('ui.add_decision'), () => openDecision(null)))
    const jd = S.jdata
    const d = jd?.decision ?? decisions().find((x) => x.id === S.dsel)
    if (!d) return null
    const counts = jd?.counts ?? { pending: 0, decided: 0 }
    const top = h('div', { class: 'toolbar' },
      h('div', { class: 'row wrap' },
        select(S.dsel, decisions().map((x) => [x.id, x.name]), async (v) => { S.dsel = v; S.jdata = null; S.addingChoice = false; await loadJudgments(true); render() }, { class: 'sm auto b', 'aria-label': t('ui.tab_repeat') }),
        badge(d.object_name), (d.filter_labels ?? []).map((l) => badge(l))),
      h('div', { class: 'row wrap' },
        jd?.running ? badge(t('ui.scanning')) : null,
        jd?.accuracy ? badge(t('ui.accuracy', { pct: jd.accuracy.pct }), 'solid') : null,
        jd?.accuracy ? badge(t('ui.recent_n', { n: jd.accuracy.n })) : null,
        seg(S.jstatus, [['pending', t('ui.pending_n', { n: counts.pending })], ['decided', t('ui.decided_n', { n: counts.decided })]], async (v) => { S.jstatus = v; await loadJudgments(); render() })))
    const choiceInput = S.addingChoice
      ? h('div', { class: 'row' }, input('', () => {}, { class: 'sm', style: 'width:160px', 'data-k': 'choice', onkeydown: (e) => { if (e.key === 'Enter') addChoice(e.target.value); if (e.key === 'Escape') { S.addingChoice = false; render() } } }),
          btn('sm outline', t('ui.add'), (e) => addChoice(e.target.closest('.row').querySelector('input').value)))
      : h('button', { type: 'button', class: 'chip add', onclick: () => { S.addingChoice = true; render(); setTimeout(() => app.focus('choice')) } }, t('ui.add_choice'))
    const choices = h('div', { class: 'mt12' }, h('div', { class: 'chips' }, h('span', { class: 'meta', style: 'margin-right:4px' }, t('ui.choices')), d.choices.map((c) => h('span', { class: 'chip' }, c)), choiceInput))
    const err = d.scan_error ? h('div', { class: 'msg mt12' }, h('span', {}, errorText({ message: d.scan_error })), h('div', {}, btn('sm outline', t('ui.retry'), async () => { await loadJudgments(true); render() }))) : null
    const items = jd?.items ?? []
    let table
    if (!items.length) table = h('div', { class: 'mt12' }, empty(S.jstatus === 'pending' ? (jd?.running ? t('ui.scanning') : t('empty.no_pending')) : t('empty.no_decided')))
    else {
      const showLabels = d.show.map((f, i) => d.show_labels?.[i] || f)
      const rows = items.map((j, idx) => {
        const row = j.row || {}
        return h('tr', {},
          h('td', { class: 'title' }, h('b', { class: 'ellipsis' }, cellText(row[d.title_field]) || j.key), h('div', { class: 'meta mono' }, `${j.key} ${recTime(j.at)}`)),
          d.show.map((f) => { const v = row[f]; return h('td', { class: typeof v === 'number' ? 'r' : '' }, h('div', { class: 'cell' }, cellText(v))) }),
          h('td', { class: 'reason' }, j.suggested?.why ?? ''),
          h('td', {}, pickChips(j)),
          h('td', { class: 'r' }, j.chosen ? badge(j.status === 'fixed' ? t('ui.fixed') : t('ui.picked'))
            : j.suggested ? btn('sm' + (idx === 0 ? '' : ' outline'), t('ui.pick'), () => judge(j.key, j.suggested.choice), { disabled: S.busy }) : null))
      })
      table = h('div', { class: 'card pad0 mt12 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, d.object_name), showLabels.map((l, i) => h('th', { class: items.some((j) => typeof j.row?.[d.show[i]] === 'number') ? 'r' : '' }, l)), h('th', {}, t('ui.reason')), h('th', {}, t('ui.choice')), h('th', {})),
        rows))
    }
    return [top, choices, err, table]
  }
  async function addChoice(v) {
    v = (v || '').trim()
    if (!v) { S.addingChoice = false; render(); return }
    await act(async () => { await call('add_choice', { decision: S.dsel, choice: v }); S.addingChoice = false; await refreshDecisions() })
  }
  async function openDecision(d) {
    S.dError = ''
    S.dEdit = d ? JSON.parse(JSON.stringify(d)) : { id: '', name: '', object: '', filters: [], filter_labels: [], title_field: '', show: [], show_labels: [], choices: [], guide: '' }
    S.dFields = null
    render()
    try {
      if (!S.objects) S.objects = (await scope('data').call('objects')).objects
      if (!S.dEdit.object && S.objects.length) S.dEdit.object = S.objects[0].id
      await loadFields()
    } catch (err) { S.dError = errorText(err) }
    render()
  }
  async function loadFields() {
    S.dFields = null
    if (!S.dEdit?.object) return
    S.dFields = await call('object_fields', { object: S.dEdit.object })
    const cols = S.dFields.columns
    if (!cols.some((c) => c.field === S.dEdit.title_field)) S.dEdit.title_field = (cols.find((c) => c.kind === 'text' && c.field !== S.dFields.key) || cols[0])?.field || ''
    S.dEdit.show = S.dEdit.show.filter((f) => cols.some((c) => c.field === f))
  }
  function viewDecision() {
    const e = S.dEdit
    const f = S.dFields
    const objOpts = (S.objects ?? []).map((o) => [o.id, o.name])
    const filterOpts = [['', t('ui.no_filter')]]
    for (const x of f?.filters ?? []) for (const v of x.values) filterOpts.push([JSON.stringify([x.field, v]), `${x.name} ${v}`])
    const curFilter = e.filters?.[0] ? JSON.stringify([e.filters[0].field, e.filters[0].values[0]]) : ''
    const cols = f?.columns ?? []
    const choiceRow = h('div', { class: 'stack' },
      h('div', { class: 'chips' }, e.choices.map((c, i) => h('span', { class: 'chip' }, c, h('button', { type: 'button', class: 'x', 'aria-label': t('ui.remove'), onclick: () => { e.choices.splice(i, 1); render() } }, '×')))),
      h('div', { class: 'row' }, input('', () => {}, { 'data-k': 'newchoice', onkeydown: (x) => { if (x.key === 'Enter' && x.target.value.trim()) { e.choices.push(x.target.value.trim()); render(); setTimeout(() => app.focus('newchoice')) } } }),
        btn('outline', t('ui.add'), (x) => { const i = x.target.closest('.row').querySelector('input'); if (i.value.trim()) { e.choices.push(i.value.trim()); render() } })))
    const save = () => act(async () => {
      const fl = f?.filters ?? []
      e.filter_labels = e.filters.map((x) => `${fl.find((y) => y.field === x.field)?.name ?? x.field} ${x.values.join(', ')}`)
      e.show_labels = e.show.map((s) => cols.find((c) => c.field === s)?.name ?? s)
      try {
        const saved = await call('save_decision', { decision: e })
        S.dsel = saved.id
        S.dEdit = null
        await call('scan', { decision: saved.id })
        await refreshDecisions()
      } catch (err) { S.dError = errorText(err) }
    })
    const del = async () => {
      if (!(await confirmAsk(t('ui.delete_decision_q', { name: e.name }), t('ui.delete')))) return
      await act(async () => { await call('delete_decision', { id: e.id }); S.dEdit = null; S.dsel = null; await refreshDecisions() })
    }
    return drawer(e.id ? t('ui.edit_decision') : t('ui.add_decision'), closeDecision, [
        field(t('ui.name'), input(e.name, (v) => { e.name = v }, { 'data-k': 'dname', placeholder: t('ui.name_placeholder') })),
        field(t('ui.object'), select(e.object, objOpts, async (v) => { e.object = v; e.filters = []; try { await loadFields() } catch (err) { S.dError = errorText(err) } render() })),
        field(t('ui.filter'), select(curFilter, filterOpts, (v) => { if (!v) e.filters = []; else { const [field, value] = JSON.parse(v); e.filters = [{ field, op: 'eq', values: [value] }] } render() })),
        field(t('ui.title_field'), select(e.title_field, cols.map((c) => [c.field, c.name]), (v) => { e.title_field = v })),
        field(t('ui.show_fields'), h('div', { class: 'chips' }, cols.filter((c) => c.field !== e.title_field).map((c) => {
          const on = e.show.includes(c.field)
          return h('button', { type: 'button', class: 'chip' + (on ? ' on' : ''), disabled: !on && e.show.length >= 3, onclick: () => { e.show = on ? e.show.filter((x) => x !== c.field) : [...e.show, c.field]; render() } }, c.name)
        }))),
        field(t('ui.choices'), choiceRow),
        field(t('ui.guide'), h('textarea', { oninput: (x) => { e.guide = x.target.value } }, e.guide)),
        S.dError ? h('div', { class: 'error' }, S.dError) : null,
    ], [e.id ? btn('danger', t('ui.delete'), del) : null, h('span', { class: 'grow' }), btn('outline', t('ui.cancel'), closeDecision), btn('', t('ui.save'), save, { disabled: S.busy || !f })])
  }
  function closeDecision() { S.dEdit = null; render() }

  // ---------- ideas ----------
  async function loadIdeas() {
    try {
      const r = await call('recs', { kind: 'ideas', limit: 20 })
      S.ideasPast = r.recs
      S.ideasRec = r.recs[0] ?? null
      if (S.ideasRec && !S.ideas.question && !S.ideas.metric) fillIdeas(S.ideasRec)
      watchRec()
    } catch {}
  }
  function fillIdeas(r) {
    S.ideas = { metric: r.source.metric, question: r.source.question, extra: r.source.extra_metrics ?? [] }
    S.ideasScope = { ...r.scope }
  }
  async function startIdeas() {
    const i = S.ideas
    await act(async () => { S.ideasRec = await call('ideas', { metric: i.metric, question: i.question, extra_metrics: i.extra, scope: S.ideasScope }); S.ideasPast = [S.ideasRec, ...S.ideasPast]; watchRec() })
  }
  function viewIdeas() {
    const i = S.ideas
    const sc = S.ideasScope || { metrics: true, knowledge: true, docs_all: true, docs: [] }
    const ms = alerts.metrics()
    const name = (id) => ms.find((m) => m.id === id || m.name === id)?.name ?? id
    const setSc = (n) => { S.ideasScope = n; render() }
    const chip = (label, onx) => h('span', { class: 'chip' }, label, h('button', { type: 'button', class: 'x', 'aria-label': t('ui.remove'), onclick: onx }, '×'))
    const chips = []
    const metricNames = [i.metric, ...i.extra].filter(Boolean).map(name)
    if (sc.metrics && metricNames.length && ms.length) chips.push(chip(t('ui.scope_metric_list', { names: metricNames.join(', ') }), () => { i.extra = []; setSc({ ...sc, metrics: false }) }))
    for (const d of docScopes()) if (docOn(sc, d.id)) chips.push(chip(t('ui.scope_doc', { name: scopeName(d) }), () => setSc(toggleDoc(sc, d.id, false))))
    if (sc.knowledge) chips.push(chip(t('ui.scope_knowledge'), () => setSc({ ...sc, knowledge: false })))
    const adds = []
    if (ms.length) {
      if (!sc.metrics && i.metric) adds.push([t('ui.scope_metric_list', { names: name(i.metric) }), () => setSc({ ...sc, metrics: true })])
      for (const m of ms) if (m.id !== i.metric && !i.extra.includes(m.id)) adds.push([t('ui.add_metric', { name: m.name }), () => { i.extra = [...i.extra, m.id]; setSc({ ...sc, metrics: true }) }])
    }
    for (const d of docScopes()) if (!docOn(sc, d.id)) adds.push([t('ui.scope_doc', { name: scopeName(d) }), () => setSc(toggleDoc(sc, d.id, true))])
    if (!sc.knowledge) adds.push([t('ui.scope_knowledge'), () => setSc({ ...sc, knowledge: true })])
    const addChip = h('span', { class: 'anchor' },
      h('button', { type: 'button', class: 'chip add', disabled: !adds.length, onclick: () => { S.pop = S.pop === 'ideas' ? null : 'ideas'; render() } }, t('ui.add_scope')),
      S.pop === 'ideas' && adds.length ? h('div', { class: 'pop scroll', style: 'top:30px;left:0;width:240px' }, adds.map(([label, fn]) => h('button', { type: 'button', class: 'mi', onclick: () => { S.pop = null; fn() } }, label))) : null)
    const r = S.ideasRec
    const past = S.ideasPast.length > 1 ? select(r?.id, S.ideasPast.map((x) => [x.id, clipText(`${when(x.at)} ${x.source.question || name(x.source.metric)}`, 40)]), (id) => { S.ideasRec = S.ideasPast.find((x) => x.id === id); fillIdeas(S.ideasRec); render() }, { class: 'sm auto', 'aria-label': t('ui.past') }) : null
    let result
    if (!r) result = h('div', { class: 'mt16' }, empty(t('empty.no_ideas_title'), t('empty.no_ideas')))
    else if (waitingFor(r)) result = h('div', { class: 'mt16' }, working(t('ui.making_ideas')))
    else if (r.status === 'error') result = h('div', { class: 'mt16' }, empty(errorText({ message: r.error }), null, btn('outline sm', t('ui.retry'), startIdeas)))
    else if (r.status === 'empty') result = h('div', { class: 'mt16' }, empty(t('empty.no_supported_title'), t('empty.no_supported')))
    else result = [sec(t('ui.ideas'), r.ideas.length, past),
      h('div', { class: 'list' }, r.ideas.map((x) => h('div', { class: 'li top' },
        h('div', { class: 'grow' }, h('div', { class: 'b' }, x.idea), h('div', { class: 'chips mt8' }, x.evidence.map((e) => evChip(e)))),
        taskButton(r, x, 'ideasRec', 'outline'))))]
    return [
      h('div', { class: 'row wrap' },
        select(i.metric, [['', t('ui.no_metric')], ...ms.map((m) => [m.id, m.name])], (v) => { i.metric = v; i.extra = i.extra.filter((x) => x !== v); render() }, { class: 'auto', 'data-k': 'imetric', 'aria-label': t('ui.metric') }),
        input(i.question, (v) => { i.question = v }, { class: 'grow', style: 'width:auto', 'data-k': 'iquestion', placeholder: t('ui.goal_placeholder'), onkeydown: (e) => { if (e.key === 'Enter' && !e.isComposing) startIdeas() } }),
        btn('', t('ui.get_ideas'), () => i.metric || i.question.trim() ? startIdeas() : toast(t('error.need_input'), 'info'), { disabled: S.busy || waitingFor(S.ideasRec) })),
      h('div', { class: 'chips mt8' }, h('span', { class: 'meta', style: 'margin-right:4px' }, t('ui.scope')), chips, addChip),
      result]
  }

  // ---------- the tab ----------
  function open(tab) {
    S.tab = tab
    S.pop = null
    if (tab === 'repeat') { S.jdata = null; loadJudgments(true).then(render) }
    if (tab === 'ideas') loadIdeas().then(render)
    if (tab === 'alerts') watchRec()
    if (tab === 'tasks') cx.refreshTasks()
  }
  /** Asks about a metric from another tab. */
  function about(metric) {
    app.open('act', 'alerts')
    openAsk(null, { metric, question: '' })
  }
  function view() {
    if (!S.ov || !alerts.S.ov) return { body: loading() }
    const d = decisions().find((x) => x.id === S.dsel)
    return {
      subs: [['alerts', [t('ui.tab_alerts'), alerts.S.fresh.length ? count(alerts.S.fresh.length) : null]], ['tasks', cx.tasksLabel()], ['repeat', t('ui.tab_repeat')], ['ideas', t('ui.tab_ideas')]],
      sub: S.tab,
      actions: S.tab === 'repeat' ? [d ? btn('outline', t('ui.edit_decision'), () => openDecision(d)) : null, decisions().length ? btn('', t('ui.add_decision'), () => openDecision(null)) : null]
        : S.tab === 'alerts' ? [btn('outline', [t('ui.rules'), count(alerts.S.ov.rules.length)], () => alerts.openRules())] : [],
      body: S.tab === 'tasks' ? cx.viewTasks() : S.tab === 'repeat' ? viewRepeat() : S.tab === 'ideas' ? viewIdeas() : viewAlerts(),
      over: S.dEdit ? viewDecision() : null,
    }
  }
  document.addEventListener('click', (e) => { if (S.pop && !e.target.closest('.anchor')) { S.pop = null; render() } })
  function escape() {
    if (S.pop) S.pop = null
    else if (S.dEdit) S.dEdit = null
    else if (S.edit) S.edit = null
    else return
    render()
  }
  const editing = () => S.edit || S.dEdit || S.pop
  return { view, open, refresh, pick, about, escape, editing }
})()
