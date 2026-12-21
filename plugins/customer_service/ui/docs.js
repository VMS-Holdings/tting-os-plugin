// Document search with cited answers, and FAQ entries and scripts made from records.
const docs = (() => {
  const { t, errorText, call } = scope('docs')
  const render = () => app.render('docs')
  const S = {
    tab: 'ask', ov: null, busy: false,
    q: '', asking: false, answer: null, sel: null, pick: null,
    kms: null, src: null, form: { object: '', q: '', scope: '', faq: true, script: true }, filter: 'all', edit: {}, open: {},
  }
  const toggles = (options) => h('div', { class: 'seg', style: 'min-height:32px' }, options.map(([on, label, onclick]) => h('button', { type: 'button', class: on ? 'on' : '', 'aria-pressed': String(on), onclick }, label)))
  function locText(c) {
    if (c.kind === 'memory') return t('ui.memory')
    const l = c.loc || ''
    if (l.startsWith('p:')) return t('loc.page', { n: l.slice(2) })
    if (l.startsWith('r:')) { const [from, to] = l.slice(2).split('-'); return t('loc.rows', { from, to: to ?? from }) }
    return l
  }

  function marked(text, terms) {
    if (!terms?.length) return [text]
    const esc = terms.filter((x) => x.length > 1).map((x) => x.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'))
    if (!esc.length) return [text]
    const re = new RegExp('(' + esc.join('|') + ')', 'gi')
    return text.split(re).map((part, i) => i % 2 ? h('mark', {}, part) : part)
  }
  function citeChip(n, on, onclick) { return h('button', { type: 'button', class: 'cite' + (on ? ' on' : ''), onclick }, String(n)) }

  // ---------- data ----------
  async function refresh() {
    try {
      S.ov = await call('overview')
      if (S.tab === 'kms') await loadKms(false)
    } catch (err) { toast(errorText(err)) }
    render()
  }
  async function act(fn) {
    if (S.busy) return
    S.busy = true
    try { await fn() } catch (err) { toast(errorText(err)) } finally { S.busy = false; await refresh() }
  }
  async function loadKms(sources) {
    try {
      if (sources || !S.src) S.src = await call('kms_sources')
      S.kms = await call('kms_items')
      if (!S.form.object && S.src?.objects?.length) S.form.object = S.src.objects[0].id
    } catch (err) { toast(errorText(err)) }
  }

  // ---------- ask ----------
  function scopeRow(s) {
    const name = h('span', { class: 'grow ellipsis', title: s.kind === 'vault' ? `${s.vault}/${s.folder}` : s.name }, s.name)
    const right = s.kind === 'vault'
      ? (s.status === 'indexing' ? state('warn', t('ui.status_indexing')) : s.status === 'error' ? state('danger', errorText({ message: s.error || 'error.read' })) : h('span', { class: 'meta num' }, fmtNum(s.files)))
      : fileBadge(s)
    return h('div', { class: 'li', style: 'padding-right:12px' },
      h('input', { type: 'checkbox', 'aria-label': s.name, checked: s.enabled, onchange: (e) => act(() => call('set_scope', { id: s.id, enabled: e.target.checked })) }),
      name, right, removeX(t('ui.remove'), () => removeScope(s)))
  }
  const state = (cls, text) => h('span', { class: 'row meta', style: 'gap:6px;flex:none' }, dot(cls), text)
  function fileBadge(s) {
    if (s.status === 'ok') return state('ok', t('ui.status_ok'))
    if (s.status === 'empty') return state('danger', t('ui.status_empty'))
    if (s.status === 'error') return state('danger', ['error.pdf', 'error.read', 'error.too_big'].includes(s.error) ? errorText({ message: s.error }) : t('ui.status_error'))
    return state('warn', t('ui.status_indexing'))
  }
  async function removeScope(s) {
    if (!(await confirmAsk(t('ui.remove_title', { name: s.name }), t('ui.remove')))) return
    act(() => call('remove_scope', { id: s.id }))
  }
  function viewScopes() {
    const scopes = S.ov.scopes
    const vaults = scopes.filter((s) => s.kind === 'vault')
    const files = scopes.filter((s) => s.kind === 'file')
    return h('div', { class: 'stack' },
      S.pick ? viewPicker() : null,
      scopes.length ? h('div', { class: 'list' },
        vaults.length ? [h('div', { class: 'li head' }, t('ui.group_vault')), vaults.map(scopeRow)] : null,
        files.length ? [h('div', { class: 'li head' }, t('ui.group_files')), files.map(scopeRow)] : null)
        : S.pick ? null : empty(t('ui.empty_scopes'), t('ui.empty_scopes_next')))
  }
  async function openPicker(vault) {
    try {
      const r = await call('vault_folders', typeof vault === 'string' ? { vault } : {})
      S.pick = { vault: r.vault, vaults: r.vaults, folders: r.folders, folder: r.folders[0]?.path ?? '' }
    } catch (err) { toast(errorText(err)) }
    render()
  }
  function viewPicker() {
    const p = S.pick
    return h('div', { class: 'card stack' },
      h('div', { class: 'stack' },
        field(t('ui.vault'), select(p.vault, p.vaults.map((v) => [v, v]), (v) => openPicker(v))),
        field(t('ui.folder'), select(p.folder, [['', t('ui.whole_vault')], ...p.folders.map((f) => [f.path, `${f.path} (${fmtNum(f.files)})`])], (v) => { p.folder = v }))),
      h('div', { class: 'row', style: 'justify-content:flex-end' },
        btn('sm ghost', t('ui.cancel'), () => { S.pick = null; render() }),
        btn('sm', t('ui.add'), () => act(async () => { await call('add_scope', { kind: 'vault', vault: p.vault, folder: p.folder }); S.pick = null }), { disabled: S.busy })))
  }
  function viewIndex() {
    const ix = S.ov.index
    const pct = ix.total ? Math.round((ix.done / ix.total) * 100) : 0
    return h('div', { class: 'card stack t13' },
      h('div', { class: 'between' }, h('h3', {}, t('ui.index')), ix.changed ? state('warn', t('ui.changed_n', { n: ix.changed })) : null),
      h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.docs')), h('span', { class: 'num' }, fmtNum(ix.docs))),
      h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.paras')), h('span', { class: 'num' }, fmtNum(ix.paras))),
      h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.last_index')), h('span', { class: 'num' }, when(ix.indexed_at))),
      ix.running ? h('div', { class: 'bar-track on mt8' }, h('div', { class: 'bar-fill', style: `width:${Math.max(4, pct)}%` })) : null,
      h('div', { class: 'row mt8' }, btn('outline full sm', ix.running ? t('ui.status_indexing') : t('ui.reindex'), () => act(() => call('reindex', {})), { disabled: ix.running || !S.ov.scopes.length })),
      h('div', { class: 'between mt8' }, h('span', {}, t('ui.use_knowledge')),
        sw(S.ov.use_knowledge, () => act(() => call('set_option', { use_knowledge: !S.ov.use_knowledge })))))
  }
  async function ask(question) {
    const q = (question ?? S.q).trim()
    if (!q || S.asking) return
    S.q = q
    S.asking = true
    S.sel = null
    render()
    try {
      S.answer = await call('ask', { question: q })
      S.sel = S.answer.citations?.[0]?.n ?? null
    } catch (err) { toast(errorText(err)) }
    S.asking = false
    await refresh()
  }
  async function openQuestion(id) {
    try {
      S.answer = await call('question', { id })
      S.q = S.answer.question
      S.sel = S.answer.citations?.[0]?.n ?? null
    } catch (err) { toast(errorText(err)) }
    render()
  }
  function answerText(a) {
    const body = a.paragraphs.map((p) => p.map((s) => s.text + s.cites.map((n) => `[${n}]`).join('')).join(' ')).join('\n\n')
    const refs = a.citations.map((c) => `[${c.n}] ${c.rel}${locText(c) ? ' (' + locText(c) + ')' : ''}`).join('\n')
    return body + '\n\n' + refs
  }
  function viewPassage(c, terms) {
    return h('div', { class: 'passage' },
      h('div', { class: 'between' },
        h('div', { class: 'row' }, citeChip(c.n, true), h('span', { class: 't13 b ellipsis', title: c.path || c.rel }, c.rel || t('ui.memory')), h('span', { class: 'meta ellipsis' }, locText(c)))),
      h('p', {}, marked(c.text, terms)))
  }
  function viewAnswer() {
    const a = S.answer
    if (S.asking) return h('div', { class: 'card' }, h('div', { class: 'row meta' }, dot('warn'), t('ui.asking')))
    if (!a) return null
    if (!a.found) {
      return empty(t('ui.not_found'), S.ov.scopes.length ? t('ui.not_found_next') : t('ui.empty_scopes_next'))
    }
    return h('div', { class: 'card' }, answerBody(a))
  }
  function answerBody(a) {
    const sel = a.citations.find((c) => c.n === S.sel)
    const pick = (n) => { S.sel = S.sel === n ? null : n; render() }
    return h('div', { class: 'stack g12' },
      h('div', { class: 'between' }, h('span', { class: 'meta' }, t('ui.searched', { n: a.searched, c: a.citations.length })),
        h('div', { class: 'row' }, btn('sm ghost', t('ui.copy'), () => copyText(answerText(a))))),
      h('div', { class: 'answer' }, a.paragraphs.map((p) => h('p', {}, p.map((s) => [s.text, s.cites.map((n) => citeChip(n, n === S.sel, () => pick(n))), ' '])))),
      sel ? viewPassage(sel, a.terms) : null,
      h('div', { class: 'list' }, a.citations.map((c) => h('button', { type: 'button', class: 'li' + (c.n === S.sel ? ' sel' : ''), onclick: () => pick(c.n) },
        h('span', { class: 'cite' + (c.n === S.sel ? ' on' : '') }, String(c.n)),
        h('span', { class: 'grow ellipsis', title: c.path || c.rel }, c.rel || t('ui.memory')),
        h('span', { class: 'meta ellipsis', style: 'max-width:40%' }, locText(c))))))
  }
  function viewHistory() {
    const qs = (S.ov.questions || []).filter((q) => q.id !== S.answer?.id).slice(0, 8)
    if (!qs.length) return null
    return h('div', { class: 'list' },
      h('div', { class: 'li head' }, t('ui.history')),
      qs.map((q) => h('button', { type: 'button', class: 'li', onclick: () => openQuestion(q.id) },
        h('span', { class: 'grow ellipsis' }, q.question),
        q.found ? h('span', { class: 'meta' }, t('ui.cites_n', { n: q.citations.length })) : badge(t('ui.not_found_badge')))))
  }
  function viewAsk() {
    if (!S.ov.scopes.length) return h('div', { class: 'stack' }, S.pick ? viewPicker() : null, empty(t('ui.empty_scopes'), t('ui.empty_scopes_next'), h('div', { class: 'row' }, btn('', t('ui.add_files'), addFiles), btn('outline', t('ui.add_folder'), () => openPicker()))))
    const box = input(S.q, (v) => { S.q = v }, { class: 'grow', 'data-k': 'docq', 'aria-label': t('ui.question'), placeholder: t('ui.question'), onkeydown: (e) => { if (e.key === 'Enter' && !e.isComposing) ask() } })
    return h('div', { class: 'two' },
      h('div', { class: 'stack g12' }, viewScopes(), S.ov.scopes.length ? viewIndex() : null),
      h('div', { class: 'stack g12' },
        h('div', { class: 'row' }, box, btn('', S.asking ? t('ui.asking') : t('ui.ask'), () => ask(), { disabled: S.asking })),
        viewAnswer(), viewHistory()))
  }

  // ---------- FAQ and scripts ----------
  function viewKms() {
    const toData = btn('', t('ui.open_data'), () => app.open('data', S.src?.available ? 'ontology' : 'sources'))
    if (!S.src) return loading()
    if (!S.src.available || !S.src.objects.length) return empty(t('ui.no_objects'), t('ui.no_objects_next'), toData)
    const f = S.form
    const objects = S.src.objects
    const running = S.kms?.job?.running
    const enabled = S.ov.scopes.filter((s) => s.enabled)
    const form = h('div', { class: 'card' }, h('div', { class: 'form' },
      field(t('ui.records'), select(f.object, objects.map((o) => [o.id, t('ui.records_opt', { name: o.name, n: o.rows ?? 0 })]), (v) => { f.object = v })),
      field(t('ui.query'), h('input', { value: f.q, 'data-k': 'kmsq', placeholder: t('ui.query_placeholder'), 'aria-label': t('ui.query'), oninput: (e) => { f.q = e.target.value } })),
      field(t('ui.sources'), select(f.scope, [['', t('ui.sources_all', { n: S.ov.index.docs })], ...enabled.map((s) => [s.id, `${s.name} (${fmtNum(s.files)})`])], (v) => { f.scope = v })),
      field(t('ui.kind'), toggles([[f.faq, t('ui.faq'), () => { if (f.script || !f.faq) { f.faq = !f.faq; render() } }], [f.script, t('ui.script'), () => { if (f.faq || !f.script) { f.script = !f.script; render() } }]])),
      btn('', running ? t('ui.making') : t('ui.make'), generate, { disabled: running || !objects.length })))
    const k = S.kms || { items: [], counts: {} }
    const shown = k.items.filter((i) => S.filter === 'all' || i.status === S.filter)
    const head = h('div', { class: 'between wrap mt16' },
      h('div', { class: 'row' }, h('h2', {}, t('ui.results')), badge(t('ui.faq_n', { n: k.counts.faq ?? 0 })), badge(t('ui.script_n', { n: k.counts.script ?? 0 }))),
      h('div', { class: 'row' },
        seg(S.filter, [['all', t('ui.all')], ['draft', t('ui.draft_n', { n: k.counts.draft ?? 0 })], ['saved', t('ui.saved_n', { n: k.counts.saved ?? 0 })]], (v) => { S.filter = v; render() }),
        btn('outline sm', t('ui.save_vault'), () => save(), { disabled: !k.counts.draft || S.busy })))
    const err = k.job?.error ? h('div', { class: 'mt8' }, empty(errorText({ message: k.job.error }), t('ui.retry_next'))) : null
    const body = shown.length
      ? h('div', { class: 'split mt8' },
        h('div', { class: 'stack g12' }, shown.filter((i) => i.kind === 'faq').map(kmsCard)),
        h('div', { class: 'stack g12' }, shown.filter((i) => i.kind === 'script').map(kmsCard)))
      : h('div', { class: 'mt8' }, running ? h('div', { class: 'card' }, h('div', { class: 'row meta' }, dot('warn'), t('ui.making'))) : empty(t('ui.no_items'), t('ui.no_items_next')))
    return h('div', {}, form, head, err, body)
  }
  async function generate() {
    const f = S.form
    const kinds = [f.faq && 'faq', f.script && 'script'].filter(Boolean)
    await act(async () => {
      await call('kms_generate', { object: f.object, q: f.q.trim() || undefined, kinds, scopes: f.scope ? [f.scope] : undefined })
      S.kms = await call('kms_items')
    })
  }
  async function save(id) {
    await act(async () => {
      const r = await call('kms_save', id ? { id } : {})
      if (r.saved) toast(t('ui.saved_to', { path: r.folder }), 'ok')
    })
  }
  function statusBadge(i) {
    if (i.status === 'no_evidence') return badge(t('ui.status_no_evidence'), 'warn')
    return badge(i.status === 'saved' ? t('ui.status_saved') : t('ui.status_draft'))
  }
  function evidence(i) {
    return h('div', { class: 'row', style: 'gap:6px;flex-wrap:wrap' },
      h('span', { class: 'chip' }, t('ui.record_count', { object: i.object_name, n: i.records })),
      i.citations[0] ? h('span', { class: 'chip', title: i.citations.map((c) => c.rel).join('\n') }, h('span', { class: 'ellipsis' }, i.citations[0].rel)) : null)
  }
  function citesOf(i, cites) {
    const open = S.open[i.id]
    return cites.map((n) => citeChip(n, open === n, () => { S.open[i.id] = open === n ? null : n; render() }))
  }
  function kmsCard(i) {
    const ed = S.edit[i.id]
    if (ed) return editCard(i, ed)
    const typeBadge = badge(i.kind === 'script' ? t('ui.script_short') : t('ui.faq'), 'solid')
    const title = h('div', { class: 'between' }, h('div', { class: 'row', style: 'align-items:flex-start' }, typeBadge, h('b', {}, i.title)), statusBadge(i))
    if (i.status === 'no_evidence') {
      return h('div', { class: 'card stack' }, title, h('p', { class: 'meta' }, t('ui.no_evidence_next')),
        h('div', { class: 'between wrap' }, evidence(i), h('div', { class: 'row' },
          btn('sm outline', t('ui.regenerate'), () => act(() => call('kms_regenerate', { id: i.id })), { disabled: S.kms?.job?.running }),
          btn('sm ghost', t('ui.remove'), () => act(() => call('kms_delete', { id: i.id }))))))
    }
    const open = i.citations.find((c) => c.n === S.open[i.id])
    const content = i.kind === 'script'
      ? h('div', { class: 'list script' }, i.steps.map((s) => h('div', { class: 'li' }, h('span', { class: 'lab' }, s.label), h('span', { class: 'grow', style: 'font-size:13px' }, s.text, citesOf(i, s.cites)))))
      : h('p', { class: 't13' }, i.answer.map((s) => [s.text, citesOf(i, s.cites), ' ']))
    return h('div', { class: 'card stack', style: i.kind === 'script' ? 'gap:10px' : null }, title, content,
      open ? viewPassage(open, []) : null,
      h('div', { class: 'between wrap' }, evidence(i), h('div', { class: 'row' },
        btn('sm ghost', t('ui.edit'), () => startEdit(i)),
        i.status !== 'saved' ? btn('sm outline', t('ui.save'), () => save(i.id), { disabled: S.busy }) : null,
        i.task_ref ? [badge([dot('ok'), t('ui.task_made')]), btn('sm outline', t('ui.open'), () => openTask(i.task_ref))] : btn('sm outline', t('ui.to_task'), () => act(() => call('kms_to_task', { id: i.id })), { disabled: S.busy }))))
  }
  function startEdit(i) {
    S.edit[i.id] = i.kind === 'script'
      ? { title: i.title, steps: i.steps.map((s) => ({ label: s.label, text: s.text + s.cites.map((n) => `[${n}]`).join('') })) }
      : { title: i.title, text: i.text }
    render()
  }
  function editCard(i, ed) {
    const titleIn = field(t('ui.title'), h('input', { value: ed.title, oninput: (e) => { ed.title = e.target.value } }))
    const body = i.kind === 'script'
      ? h('div', { class: 'stack' }, ed.steps.map((s, k) => h('div', { class: 'scriptrow' },
          h('input', { value: s.label, 'aria-label': t('ui.step_label'), oninput: (e) => { s.label = e.target.value } }),
          h('textarea', { 'aria-label': t('ui.step_text'), style: 'min-height:60px', oninput: (e) => { s.text = e.target.value } }, s.text),
          removeX(t('ui.remove'), () => { ed.steps.splice(k, 1); render() }))),
          h('div', {}, btn('sm ghost', t('ui.add_step'), () => { ed.steps.push({ label: '', text: '' }); render() })))
      : field(t('ui.answer'), h('textarea', { oninput: (e) => { ed.text = e.target.value } }, ed.text))
    return h('div', { class: 'card stack' }, titleIn, body,
      h('div', { class: 'row', style: 'justify-content:flex-end' },
        btn('sm ghost', t('ui.cancel'), () => { delete S.edit[i.id]; render() }),
        btn('sm', t('ui.save'), () => act(async () => {
          await call('kms_update', i.kind === 'script' ? { id: i.id, title: ed.title, steps: ed.steps } : { id: i.id, title: ed.title, text: ed.text })
          delete S.edit[i.id]
          S.kms = await call('kms_items')
        }), { disabled: S.busy })))
  }

  // ---------- files ----------
  const TYPES = '.md,.markdown,.txt,.csv,.tsv,.html,.htm,.pdf'
  function addFiles() { pickFiles(TYPES, true).then(useFiles, (err) => toast(errorText(err))) }
  async function useFiles(items) {
    if (!items.length) return
    for (const it of items) {
      try { await call('add_scope', { kind: 'file', path: it.path, name: it.name }) } catch (err) { toast(`${it.name}: ${errorText(err)}`) }
    }
    app.open('doc', 'ask')
  }

  // ---------- the tab ----------
  async function open(tab) {
    S.tab = tab
    if (tab === 'kms') { await loadKms(true); render() }
  }
  function view() {
    if (!S.ov) return { body: loading() }
    return {
      subs: [['ask', t('ui.tab_ask')], ['kms', t('ui.tab_kms')]],
      sub: S.tab,
      actions: S.tab === 'ask' && S.ov.scopes.length ? [btn('outline', t('ui.add_folder'), () => openPicker()), btn('outline', t('ui.add_files'), addFiles)] : [],
      body: S.tab === 'ask' ? viewAsk() : viewKms(),
    }
  }
  function escape() {
    if (!S.pick) return
    S.pick = null
    render()
  }
  const busy = () => S.ov?.index.running || S.ov?.scopes.some((s) => s.status === 'indexing' || s.status === 'pending') || S.kms?.job?.running
  const editing = () => Object.keys(S.edit).length > 0
  return { S, view, open, refresh, ask, answerBody, useFiles, escape, busy, editing }
})()
