// Data: sources, objects with their relations, AI properties, metrics and approvals.
const data = (() => {
  const { t, errorText, call } = scope('data')
  const render = () => app.render('data')
  const S = {
    tab: 'sources', ov: null, busy: false,
    adding: false, srcSel: null, srcTable: null, preview: null, addKind: 'csv_file', form: {}, formError: '', peek: null, editSource: null,
    objSel: null, objEdit: null, objError: '',
    aiSel: null, aiDraft: null, aiResults: null, aiFilter: 'all', aiError: '', fixing: {},
    mSel: null, mDraft: null, mPreview: null, mError: '',
    apStatus: 'pending', apList: [], apSel: null,
    drawer: null,
  }
  function size(b) {
    if (b == null) return ''
    if (b < 1024) return b + 'B'
    if (b < 1024 * 1024) return (b / 1024).toFixed(1) + 'KB'
    return (b / 1024 / 1024).toFixed(1) + 'MB'
  }
  function statusLine(s) {
    const line = (cls, text) => h('div', { class: 'row', style: 'gap:6px' }, dot(cls), h('span', {}, text))
    if (s.status === 'syncing') return line('warn', s.progress ? t('ui.syncing_pct', { pct: s.progress }) : t('ui.syncing'))
    if (s.status === 'error') return line('danger', errorText({ message: s.error || 'error.fetch' }))
    return line('ok', t('ui.connected'))
  }

  // ---------- data ----------
  async function refresh() {
    try {
      S.ov = await call('overview')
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
  const objects = () => S.ov?.objects ?? []
  const objectById = (id) => objects().find((o) => o.id === id)
  const fieldsOf = (o) => {
    if (!o) return []
    const src = S.ov?.sources.find((s) => s.id === o.source)
    const table = src?.tables.find((x) => x.name === o.table)
    const cols = (table?.columns ?? []).map((c) => {
      const p = o.properties?.find((p) => p.column === c.name)
      return { field: c.name, name: p?.name || c.name, kind: p?.kind || c.kind }
    })
    const ai = (S.ov?.ai_properties ?? []).filter((p) => p.object === o.id).map((p) => ({ field: 'ai:' + p.id, name: p.name, kind: ['summary', 'translate'].includes(p.kind) ? 'text' : 'category', ai: true }))
    return [...cols, ...ai]
  }
  const fieldName = (o, f) => fieldsOf(o).find((x) => x.field === f)?.name ?? f

  // ---------- sources ----------
  function sourceMeta(s) {
    if (s.kind === 'csv_url' || s.kind === 'postgres') return h('div', { class: 'meta mono ellipsis', style: 'max-width:300px' }, s.url || '')
    if (s.kind === 'xlsx') return h('div', { class: 'meta' }, t('ui.sheets_n', { n: s.tables.length }))
    if (s.kind === 'manual') return h('div', { class: 'meta' }, t('ui.columns_n', { n: s.tables[0]?.columns.length ?? 0 }))
    return h('div', { class: 'meta' }, size(s.file_size))
  }
  function syncText(s) {
    if (s.schedule === 'daily') return t('ui.daily_at', { time: s.time })
    if (s.schedule === 'query') return t('ui.on_query')
    if (s.schedule === 'none') return t('ui.none')
    return t('ui.manual')
  }
  function viewSources() {
    const list = S.ov.sources
    if (!S.srcSel && list.length) S.srcSel = list[0].id
    const rows = list.map((s) => {
      const err = s.status === 'error'
      const action = s.status === 'syncing' ? null
        : err ? btn('sm outline', t('ui.refetch'), (e) => { e.stopPropagation(); act(() => call('refresh_source', { id: s.id })) })
        : btn('sm ghost', t('ui.edit'), (e) => { e.stopPropagation(); editSource(s) })
      return h('tr', { class: ['click', S.srcSel === s.id ? 'sel' : '', err ? 'err' : ''].join(' '), onclick: () => selectSource(s.id) },
        h('td', {}, h('b', {}, s.name), sourceMeta(s)),
        h('td', {}, t('kind.' + s.kind)),
        h('td', { class: 'r' }, s.kind === 'postgres' ? t('ui.tables_n', { n: s.tables.length }) : fmtNum(s.rows)),
        h('td', {}, syncText(s)),
        h('td', { class: 'num' }, when(s.synced_at)),
        h('td', {}, statusLine(s), err ? h('div', { class: 'meta', style: 'margin-top:2px' }, t(s.kind === 'csv_url' ? 'ui.check_url' : s.kind === 'postgres' ? 'ui.check_pg' : 'ui.check_file')) : null),
        h('td', { class: 'r' }, action))
    })
    if (!list.length) return h('div', { class: 'first' }, empty(t('ui.no_sources_title'), t('ui.no_sources')), h('div', { class: 'card mt12' }, viewAddSource(), sourceButtons()))
    return h('div', {},
      h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('ui.col_name')), h('th', {}, t('ui.col_kind')), h('th', { class: 'r' }, t('ui.col_rows')), h('th', {}, t('ui.col_sync')), h('th', {}, t('ui.col_last_sync')), h('th', {}, t('ui.col_status')), h('th', {})),
        rows)),
      viewPreview())
  }

  async function selectSource(id) {
    S.srcSel = id
    S.srcTable = null
    S.preview = null
    render()
    await loadPreview()
  }
  async function loadPreview() {
    const s = S.ov?.sources.find((x) => x.id === S.srcSel)
    if (!s || !s.tables.length) { S.preview = null; render(); return }
    const table = S.srcTable || s.tables[0].name
    try {
      S.preview = await call('preview', { source: s.id, table, limit: 20 })
    } catch (err) {
      S.preview = { error: errorText(err) }
    }
    render()
  }
  function previewTable(p) {
    const cols = p.columns || []
    const shown = (p.rows || []).slice(0, 10)
    return h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
      h('tr', {}, cols.map((c) => h('th', { class: c.kind === 'number' ? 'r' : '' }, c.name, h('div', { class: 'meta' }, t('ckind.' + c.kind))))),
      shown.map((r) => h('tr', {}, r.map((v, i) => {
        const c = cols[i] || {}
        if (c.kind === 'number') return h('td', { class: 'r' }, v == null ? '' : fmtNum(v))
        const text = v == null ? '' : c.kind === 'date' ? String(v).slice(5, 16).replace('-', '/') : String(v)
        return h('td', { class: /id$|번호|code/i.test(c.name) ? 'mono' : '' }, h('div', { class: 'cell' }, text))
      })))))
  }
  function viewPreview() {
    const s = S.ov.sources.find((x) => x.id === S.srcSel)
    if (!s) return null
    const tables = s.tables
    const table = tables.find((x) => x.name === (S.srcTable || tables[0]?.name))
    const head = h('div', { class: 'sec' }, h('h2', {}, s.name),
      tables.length > 1 ? h('select', { class: 'chip', onchange: (e) => { S.srcTable = e.target.value; loadPreview() } }, tables.map((x) => h('option', { value: x.name, selected: x.name === table?.name ? 'selected' : null }, x.name))) : null,
      table ? badge(t('ui.columns_n', { n: table.columns.length })) : null,
      table && s.kind !== 'postgres' ? badge(t('ui.rows_n', { n: table.rows })) : null)
    if (!S.preview || S.preview.source !== s.id) {
      if (!S.preview?.error) setTimeout(() => { if (!S.preview && S.srcSel === s.id) loadPreview() }, 0)
      return h('div', {}, head, S.preview?.error ? h('div', { class: 'empty' }, S.preview.error) : null)
    }
    const total = S.preview.total || S.preview.rows.length
    return h('div', {}, head, previewTable(S.preview),
      h('div', { class: 'meta mt8' }, t('ui.shown_of', { shown: Math.min(S.preview.rows.length, 10), total: fmtNum(Math.max(total, S.preview.rows.length)) })))
  }

  function addingSource() { S.adding = true; S.editSource = null; S.form = {}; S.formError = ''; S.peek = null; render() }
  function closeSource() { S.adding = false; S.editSource = null; S.form = {}; S.formError = ''; S.peek = null; render() }
  function editSource(s) {
    S.adding = true
    S.peek = null
    S.editSource = s.id
    S.addKind = s.kind
    S.formError = ''
    S.form = { name: s.name, url: s.kind === 'csv_url' ? s.url : '', schedule: s.schedule, time: s.time, header: s.header, schema: s.schema || '' }
    if (s.kind === 'manual') {
      const tb = s.tables[0]
      S.form.columns = (tb?.columns || []).map((c) => ({ ...c }))
      S.form.rows = null
      call('preview', { source: s.id, limit: 200 }).then((p) => { S.form.rows = p.rows.map((r) => r.map((v) => v == null ? '' : String(v))); render() }).catch(() => { S.form.rows = []; render() })
    }
    render()
  }

  async function useFile(item) {
    if (!item) return
    const xlsx = /\.(xlsx|xlsm|xls|ods)$/i.test(item.name)
    S.addKind = xlsx ? 'xlsx' : 'csv_file'
    S.editSource = null
    S.formError = ''
    S.form = { ...S.form, path: item.path, file_name: item.name, name: S.form.name || item.name.replace(/\.[^.]+$/, ''), sheets: null, chosen: null }
    if (xlsx) {
      try {
        const r = await call('xlsx_sheets', { path: item.path })
        S.form.sheets = r.sheets
        S.form.chosen = [...r.sheets]
      } catch (err) {
        S.formError = errorText(err)
      }
    }
    S.tab = 'sources'
    S.adding = true
    render()
  }

  function viewAddSource() {
    const f = S.form
    const set = (k) => (v) => { f[k] = v }
    const kinds = [['csv_file', t('kind.csv_file')], ['csv_url', t('kind.csv_url')], ['postgres', t('kind.postgres')], ['xlsx', t('kind.xlsx_short')], ['manual', t('kind.manual')]]
    const header = field(t('ui.first_row'), select(f.header === false ? 'no' : 'yes', [['yes', t('ui.header_yes')], ['no', t('ui.header_no')]], (v) => { f.header = v === 'yes' }))
    const editing = S.ov.sources.find((s) => s.id === S.editSource)
    const kind = editing ? editing.kind : S.addKind
    const body = []
    body.push(field(t('ui.name'), input(f.name, set('name'), { 'data-k': 'src-name' })))
    if (kind === 'csv_file' || kind === 'xlsx') {
      if (!editing) {
        body.push(field(t('ui.file'), h('div', { class: 'stack' },
          h('div', { class: 'drop' }, f.file_name ? h('span', { class: 'mono' }, f.file_name) : t(kind === 'xlsx' ? 'ui.drop_xlsx' : 'ui.drop_csv')),
          h('div', {}, btn('sm outline', t('ui.choose_file'), () => pickFiles(kind === 'xlsx' ? '.xlsx,.xlsm,.xls,.ods' : '.csv,.tsv,.txt').then((r) => useFile(r[0]), (err) => toast(errorText(err)))))))
        )
      }
      if (kind === 'xlsx' && f.sheets) {
        body.push(field(t('ui.sheets'), h('div', { class: 'stack' }, f.sheets.map((name) => h('label', { class: 'row' },
          h('input', { type: 'checkbox', checked: f.chosen?.includes(name), onchange: (e) => { f.chosen = e.target.checked ? [...(f.chosen || []), name] : (f.chosen || []).filter((x) => x !== name) } }), h('span', {}, name))))))
      }
      body.push(header)
    } else if (kind === 'csv_url') {
      body.push(field(t('ui.url'), input(f.url, set('url'), { class: 'mono', 'data-k': 'src-url', placeholder: 'https://' })))
      body.push(h('div', { class: 'cols2' },
        field(t('ui.sync'), select(f.schedule || 'daily', [['daily', t('ui.daily')], ['manual', t('ui.manual')]], (v) => { f.schedule = v; render() })),
        field(t('ui.time'), h('input', { type: 'time', value: f.time || '06:00', disabled: (f.schedule || 'daily') !== 'daily', onchange: (e) => { f.time = e.target.value } }))))
      body.push(header)
    } else if (kind === 'postgres') {
      body.push(field(t('ui.schema'), input(f.schema, set('schema'), { placeholder: 'public', 'data-k': 'src-schema' })))
      const set = S.ov.postgres_url_set
      if (set === false || (!editing && !S.ov.sources.some((s) => s.kind === 'postgres'))) {
        body.push(h('div', { class: 'meta' }, t('ui.pg_secret')))
      }
    } else if (kind === 'manual') {
      body.push(viewGrid(f))
    }
    if (S.formError) body.push(h('div', { class: 'error' }, S.formError))
    if (S.peek) body.push(h('div', { class: 'stack' }, h('div', { class: 'row wrap' }, badge(t('ui.columns_n', { n: S.peek.columns.length })), badge(t('ui.rows_n', { n: S.peek.total }))), previewTable(S.peek)))
    return h('div', { class: 'stack g12' },
      editing ? null : seg(S.addKind, kinds, (k) => { S.addKind = k; S.formError = ''; S.peek = null; if (k === 'manual' && !f.columns) { f.columns = [{ name: '', kind: 'text' }, { name: '', kind: 'number' }]; f.rows = [['', '']] } render() }, 'full'),
      body)
  }
  function sourceButtons() {
    const editing = S.ov.sources.find((s) => s.id === S.editSource)
    if (editing) return [btn('danger', t('ui.delete'), () => removeSource(editing)), h('span', { class: 'grow' }), btn('outline', t('ui.cancel'), closeSource), btn('', t('ui.save'), saveSource, { disabled: S.busy })]
    const kind = S.addKind
    return h('div', { class: 'row end mt12' }, kind === 'csv_url' ? btn('outline', t('ui.preview'), peek, { disabled: S.busy }) : null, btn('', kind === 'postgres' ? t('ui.connect') : t('ui.add'), addSource, { disabled: S.busy }))
  }

  function viewGrid(f) {
    if (!f.columns) { f.columns = [{ name: '', kind: 'text' }]; f.rows = [['']] }
    if (!f.rows) return h('div', { class: 'meta' }, '…')
    const kinds = [['text', t('ckind.text')], ['number', t('ckind.number')], ['date', t('ckind.date')]]
    const head = h('tr', {}, f.columns.map((c, i) => h('th', {},
      h('div', { class: 'stack', style: 'gap:4px;min-width:110px' },
        h('input', { class: 'sm', value: c.name, placeholder: t('ui.column'), 'data-k': `gc${i}`, oninput: (e) => { c.name = e.target.value } }),
        h('div', { class: 'row', style: 'gap:4px' },
          h('select', { class: 'sm', onchange: (e) => { c.kind = e.target.value } }, kinds.map(([v, l]) => h('option', { value: v, selected: v === c.kind ? 'selected' : null }, l))),
          h('button', { class: 'btn sm ghost', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { f.columns.splice(i, 1); f.rows.forEach((r) => r.splice(i, 1)); render() } }, '×'))))),
      h('th', {}))
    const rows = f.rows.map((r, ri) => h('tr', {}, f.columns.map((c, ci) => h('td', {}, h('input', { class: 'sm', value: r[ci] ?? '', 'data-k': `g${ri}_${ci}`, oninput: (e) => { r[ci] = e.target.value } }))),
      h('td', {}, h('button', { class: 'btn sm ghost', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { f.rows.splice(ri, 1); render() } }, '×'))))
    return h('div', { class: 'stack' },
      h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' }, head, rows)),
      h('div', { class: 'row' },
        btn('sm ghost', t('ui.add_column'), () => { f.columns.push({ name: '', kind: 'text' }); f.rows.forEach((r) => r.push('')); render() }),
        btn('sm ghost', t('ui.add_row'), () => { f.rows.push(f.columns.map(() => '')); render() })))
  }

  function sourceArgs() {
    const f = S.form
    const kind = S.addKind
    const a = { kind, name: (f.name || '').trim(), header: f.header !== false }
    if (kind === 'csv_file') { a.path = f.path; a.file_name = f.file_name }
    if (kind === 'xlsx') { a.path = f.path; a.sheets = f.chosen && f.sheets && f.chosen.length < f.sheets.length ? f.chosen : [] }
    if (kind === 'csv_url') { a.url = (f.url || '').trim(); a.schedule = f.schedule || 'daily'; a.time = f.time || '06:00' }
    if (kind === 'postgres') a.schema = (f.schema || '').trim()
    if (kind === 'manual') { a.columns = f.columns.map((c, i) => ({ name: c.name.trim() || `column ${i + 1}`, kind: c.kind })); a.rows = f.rows }
    return a
  }
  async function addSource() {
    S.formError = ''
    const a = sourceArgs()
    if ((a.kind === 'csv_file' || a.kind === 'xlsx') && !a.path) { S.formError = t('ui.need_file'); render(); return }
    S.busy = true
    render()
    try {
      const s = await call('add_source', a)
      S.adding = false
      S.form = {}
      S.peek = null
      S.srcSel = s.id
      S.preview = null
    } catch (err) {
      S.formError = errorText(err)
    } finally {
      S.busy = false
      await refresh()
    }
  }
  async function peek() {
    S.formError = ''
    try {
      S.peek = await call('peek', { url: (S.form.url || '').trim(), header: S.form.header !== false })
    } catch (err) {
      S.formError = errorText(err)
    }
    render()
  }
  async function saveSource() {
    const s = S.ov.sources.find((x) => x.id === S.editSource)
    if (!s) return
    const f = S.form
    S.formError = ''
    try {
      if (s.kind === 'manual') {
        await call('save_manual', { id: s.id, name: f.name, columns: f.columns.map((c, i) => ({ name: c.name.trim() || `column ${i + 1}`, kind: c.kind })), rows: f.rows || [] })
      } else {
        await call('update_source', { id: s.id, name: f.name, url: f.url, schedule: f.schedule, time: f.time, header: f.header, schema: f.schema })
      }
      S.adding = false
      S.editSource = null
      S.form = {}
      S.preview = null
    } catch (err) {
      S.formError = errorText(err)
    }
    await refresh()
  }
  async function removeSource(s) {
    if (!(await confirmAsk(t('ui.remove_source_q', { name: s.name }), t('ui.delete')))) return
    await act(() => call('remove_source', { id: s.id }), () => { S.adding = false; S.editSource = null; S.form = {}; S.srcSel = null; S.preview = null })
  }

  // ---------- ontology ----------
  async function startObject() {
    const s = S.ov.sources.find((x) => x.id === S.srcSel) || S.ov.sources[0]
    S.tab = 'ontology'
    S.objSel = null
    S.objError = ''
    try {
      S.objEdit = await call('draft_object', { source: s.id, table: s.tables[0]?.name })
    } catch (err) {
      toast(errorText(err))
    }
    render()
  }
  async function changeDraftTable(source, table) {
    const name = S.objEdit?.name
    try {
      S.objEdit = await call('draft_object', { source, table })
      if (name && S.objEdit.id === '') S.objEdit.name = S.objEdit.name || name
    } catch (err) { toast(errorText(err)) }
    render()
  }
  function viewOntology() {
    const list = objects()
    if (!S.objSel && !S.objEdit && list.length) S.objSel = list[0].id
    const left = h('div', {},
      list.length ? h('div', { class: 'list' }, list.map((o) => h('button', { class: 'li' + (S.objSel === o.id && !S.objEdit?.new ? ' sel' : ''), type: 'button', onclick: () => { S.objSel = o.id; S.objEdit = null; render() } },
        h('span', { class: 'grow ellipsis' }, o.name), h('span', { class: 'meta num' }, o.rows == null ? '' : fmtNum(o.rows)))))
        : h('div', { class: 'empty' }, t(S.ov.sources.length ? 'ui.no_objects' : 'ui.no_sources_first')))
    const o = S.objEdit || objectById(S.objSel)
    return h('div', { class: 'side-layout' }, left, o ? viewObject(o) : h('div', {}))
  }

  function viewObject(o) {
    const editing = !!S.objEdit
    const src = S.ov.sources.find((s) => s.id === o.source)
    const table = src?.tables.find((x) => x.name === o.table)
    const cols = table?.columns ?? []
    const ais = (S.ov.ai_properties ?? []).filter((p) => p.object === o.id)
    const kindOpts = [['text', t('pkind.text')], ['number', t('pkind.number')], ['date', t('pkind.date')], ['category', t('pkind.category')]]
    const header = h('div', { class: 'between wrap' },
      h('div', { class: 'row wrap' }, h('h2', {}, editing ? (o.name || t('ui.new_object')) : o.name), o.status_column ? badge(t('ui.stateful')) : null, src ? badge(src.name) : null),
      editing
        ? h('div', { class: 'row' }, o.id ? btn('sm danger', t('ui.delete'), () => deleteObject(o)) : null, btn('sm outline', t('ui.cancel'), () => { S.objEdit = null; render() }), btn('sm', t('ui.save'), saveObject))
        : h('div', { class: 'row' }, btn('sm outline', t('ui.add_ai'), () => newAi(o.id)), btn('sm outline', t('ui.add_relation'), () => { S.objEdit = JSON.parse(JSON.stringify(o)); S.objEdit.relations.push({ column: cols[0]?.name, to: objects().find((x) => x.id !== o.id)?.id || o.id }); render() }), btn('sm outline', t('ui.edit'), () => { S.objEdit = JSON.parse(JSON.stringify(o)); render() })))
    const parts = [header]
    if (S.objError) parts.push(h('div', { class: 'error' }, S.objError))
    if (editing) {
      const srcOpts = S.ov.sources.map((s) => [s.id, s.name])
      parts.push(h('div', { class: 'card stack g16' },
        h('div', { class: 'cols2' },
          field(t('ui.name'), input(o.name, (v) => { o.name = v }, { 'data-k': 'obj-name' })),
          field(t('ui.source'), o.id ? h('input', { value: src?.name ?? '', disabled: true }) : select(o.source, srcOpts, (v) => changeDraftTable(v, S.ov.sources.find((s) => s.id === v)?.tables[0]?.name)))),
        h('div', { class: 'cols2' },
          field(t('ui.table'), o.id ? h('input', { value: o.table, disabled: true }) : select(o.table, (src?.tables ?? []).map((x) => [x.name, x.name]), (v) => changeDraftTable(o.source, v))),
          field(t('ui.key'), select(o.key, cols.map((c) => [c.name, c.name]), (v) => { o.key = v }))),
        h('div', { class: 'cols2' },
          field(t('ui.time_column'), select(o.time || '', [['', t('ui.none')], ...cols.filter((c) => c.kind === 'date').map((c) => [c.name, c.name])], (v) => { o.time = v || null })),
          field(t('ui.state_column'), select(o.status_column || '', [['', t('ui.none')], ...cols.map((c) => [c.name, c.name])], (v) => { o.status_column = v || null; render() }))),
        o.status_column ? field(t('ui.states'), input((o.states || []).join(', '), (v) => { o.states = v.split(',').map((x) => x.trim()).filter(Boolean) }, { 'data-k': 'obj-states' })) : null))
    } else if (o.status_column) {
            parts.push(h('div', { class: 'card' }, h('div', { class: 'between' }, h('h3', {}, t('ui.state')), btn('sm ghost', t('ui.edit'), () => { S.objEdit = JSON.parse(JSON.stringify(o)); render() })),
        h('div', { class: 'row wrap mt12', style: 'gap:6px' },
          (o.states || []).flatMap((st, i) => [i ? h('span', { style: 'width:16px;height:1px;background:var(--ring)' }) : null, h('span', { class: 'chip' }, h('span', { class: 'dot' + (i === o.states.length - 1 ? ' done' : '') }), st)]),
          h('span', { class: 'meta', style: 'margin-left:auto' }, t('ui.state_column')), h('span', { class: 'chip mono' }, o.status_column))))
    }
    const props = (o.properties || []).map((p) => editing
      ? h('tr', {}, h('td', {}, h('input', { class: 'sm', value: p.name, 'data-k': 'pn' + p.column, oninput: (e) => { p.name = e.target.value } })),
          h('td', {}, h('select', { class: 'sm', onchange: (e) => { p.kind = e.target.value } }, kindOpts.map(([v, l]) => h('option', { value: v, selected: v === p.kind ? 'selected' : null }, l)))),
          h('td', { class: 'mono' }, p.column),
          h('td', {}, h('input', { class: 'sm', value: p.group, placeholder: t('ui.group_default'), 'data-k': 'pg' + p.column, oninput: (e) => { p.group = e.target.value } })))
      : h('tr', {}, h('td', {}, p.name), h('td', {}, badge(t('pkind.' + p.kind))), h('td', { class: 'mono' }, p.column), h('td', {}, p.group || t('ui.group_default'))))
    const aiRows = editing ? [] : ais.map((p) => h('tr', { class: 'click', onclick: () => { S.tab = 'ai'; loadAi(p.id) } }, h('td', {}, p.name), h('td', {}, badge(t('ui.ai'), 'solid')), h('td', { class: 'meta' }, p.inputs.map((i) => fieldName(o, i)).join(', ')), h('td', {}, p.group || t('ui.group_ai'))))
    const propTable = h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', {}, t('ui.property')), h('th', {}, t('ui.col_kind')), h('th', {}, t('ui.source_column')), h('th', {}, t('ui.group'))), props, aiRows))
    const side = h('div', { class: 'stack g16' }, viewRelations(o, editing, cols), editing ? null : h('div', { class: 'card' },
      h('div', { class: 'between' }, h('h3', {}, t('ui.tab_metrics')), h('span', { class: 'meta' }, (o.metrics || []).length)),
      (o.metrics || []).length ? h('div', { class: 'chips mt12' }, o.metrics.map((m) => h('button', { class: 'chip', type: 'button', onclick: () => { S.tab = 'metrics'; selectMetric(m.id) } }, m.name)))
        : h('div', { class: 'meta mt8' }, t('ui.no_metrics_short'))))
    parts.push(h('div', { class: 'split r360' }, propTable, side))
    return h('div', { class: 'stack g16' }, parts)
  }

  function viewRelations(o, editing, cols) {
    const rels = o.relations || []
    const others = objects().filter((x) => x.id !== o.id)
    const name = (id) => objectById(id)?.name ?? id
    const n = Math.max(rels.length, 1)
    const H = Math.max(80, n * 55)
    const svg = rels.length ? (() => {
      const ns = 'http://www.w3.org/2000/svg'
      const el = (tag, attrs, text) => { const e = document.createElementNS(ns, tag); for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v); if (text != null) e.textContent = text; return e }
      const s = el('svg', { viewBox: `0 0 346 ${H}`, width: '100%', height: H, class: 'mt12' })
      const cy = H / 2
      rels.forEach((r, i) => {
        const y = rels.length === 1 ? cy : 12 + i * ((H - 48) / (rels.length - 1)) + 18
        s.append(el('path', { d: `M124 ${cy} L210 ${y}`, style: 'stroke:var(--ring);fill:none' }))
        s.append(el('rect', { x: 210, y: y - 18, width: 116, height: 36, rx: 8, style: 'fill:var(--panel);stroke:var(--input)' }))
        s.append(el('text', { x: 268, y: y + 4, 'text-anchor': 'middle', style: 'fill:var(--ink);font-size:12px' }, name(r.to)))
      })
      s.append(el('rect', { x: 20, y: cy - 19, width: 104, height: 38, rx: 8, style: 'fill:var(--tertiary);stroke:var(--ink)' }))
      s.append(el('text', { x: 72, y: cy + 4, 'text-anchor': 'middle', style: 'fill:var(--ink);font-weight:600;font-size:12px' }, o.name))
      return s
    })() : null
    const rows = rels.map((r, i) => editing
      ? h('div', { class: 'li' },
          h('select', { class: 'sm grow', onchange: (e) => { r.to = e.target.value } }, [o, ...others].filter((x) => x.id).map((x) => h('option', { value: x.id, selected: x.id === r.to ? 'selected' : null }, x.name))),
          h('select', { class: 'sm', style: 'width:120px', onchange: (e) => { r.column = e.target.value } }, cols.map((c) => h('option', { value: c.name, selected: c.name === r.column ? 'selected' : null }, c.name))),
          h('button', { class: 'btn sm ghost', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { rels.splice(i, 1); render() } }, '×'))
      : h('div', { class: 'li' }, h('span', { class: 'grow' }, name(r.to)), badge('N:1'), h('span', { class: 'mono meta' }, r.column)))
    return h('div', { class: 'card' }, h('div', { class: 'between' }, h('h3', {}, t('ui.relations')),
      editing ? btn('sm ghost', t('ui.add_relation'), () => { rels.push({ column: cols[0]?.name, to: others[0]?.id || o.id }); o.relations = rels; render() }) : null),
      svg, rows.length ? h('div', { class: 'list mt12' }, rows) : h('div', { class: 'meta mt8' }, t('ui.no_relations')))
  }

  async function saveObject() {
    S.objError = ''
    try {
      const o = await call('save_object', { object: S.objEdit })
      S.objEdit = null
      S.objSel = o.id
    } catch (err) {
      S.objError = errorText(err)
    }
    await refresh()
  }
  async function deleteObject(o) {
    if (!(await confirmAsk(t('ui.remove_object_q', { name: o.name }), t('ui.delete')))) return
    await act(() => call('delete_object', { id: o.id }), () => { S.objEdit = null; S.objSel = null })
  }

  // ---------- AI properties ----------
  function newAi(objectId) {
    const o = objectById(typeof objectId === 'string' ? objectId : null) || objectById(S.objSel) || objects()[0]
    const text = fieldsOf(o).find((f) => f.kind === 'text' && !f.ai && f.field !== o.key)
    S.tab = 'ai'
    S.aiSel = null
    S.aiResults = null
    S.aiError = ''
    S.aiDraft = { id: '', name: '', object: o.id, kind: 'classify', inputs: text ? [text.field] : [], prompt: '', categories: [{ value: '', rule: '' }, { value: '', rule: '' }], model: 'auto', run: 'new', time: '07:00', group: '', threshold: 0.6, target_lang: lang }
    render()
  }
  async function loadAi(id) {
    S.aiSel = id
    S.aiError = ''
    S.fixing = {}
    try {
      const p = await call('ai_property', { id })
      S.aiDraft = JSON.parse(JSON.stringify(p.draft || p))
      S.aiDraft._view = p
      if (S.aiSel !== S.aiLimitFor) { S.aiLimit = 10; S.aiLimitFor = S.aiSel }
      S.aiResults = await call('ai_results', { id, filter: S.aiFilter === 'all' ? '' : S.aiFilter, limit: S.aiLimit })
    } catch (err) {
      S.aiError = errorText(err)
    }
    render()
  }
  function viewAi() {
    const list = S.ov.ai_properties ?? []
    if (!S.aiSel && !S.aiDraft && list.length) { setTimeout(() => loadAi(list[0].id), 0) }
    const left = h('div', {},
      list.length ? h('div', { class: 'list' }, list.map((p) => h('button', { class: 'li' + (S.aiSel === p.id ? ' sel' : ''), type: 'button', onclick: () => loadAi(p.id) },
        h('span', { class: 'grow ellipsis' }, p.name), p.pending ? badge(t('ui.pending'), 'accent') : p.running ? badge(t('ui.running'), 'warn') : h('span', { class: 'meta' }, p.object_name))))
        : h('div', { class: 'empty' }, t(objects().length ? 'ui.no_ai' : 'ui.no_objects_first')))
    return h('div', { class: 'side-layout' }, left, S.aiDraft ? viewAiEditor(S.aiDraft) : h('div', {}))
  }
  function viewAiEditor(p) {
    const v = p._view
    const o = objectById(p.object)
    const fields = fieldsOf(o).filter((f) => !f.ai)
    const isNew = !p.id
    const hasValues = (v?.values || 0) > 0
    const kinds = ['classify', 'sentiment', 'yesno', 'summary', 'translate'].map((k) => [k, t('aikind.' + k)])
    const head = h('div', { class: 'between wrap' },
      h('div', { class: 'row wrap' }, h('h2', {}, p.name || t('ui.new_ai')), badge(t('aikind.' + p.kind)), v?.pending ? badge(t('ui.pending'), 'accent') : null, v?.running ? badge(t('ui.running'), 'warn') : null),
      h('div', { class: 'row' },
        isNew ? null : btn('danger', t('ui.delete'), deleteAi),
        isNew ? null : btn('outline', t('ui.run'), () => act(() => call('run_ai_property', { id: p.id })), { disabled: v?.running }),
        isNew || !hasValues ? null : btn('outline', t('ui.test_run'), testAi, { disabled: v?.running }),
        btn('', isNew || !hasValues ? t('ui.save') : t('ui.request_approval'), saveAi)))
    const inputs = h('div', { class: 'chips' },
      p.inputs.map((f, i) => h('span', { class: 'chip' }, fieldName(o, f), h('button', { class: 'x', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { p.inputs.splice(i, 1); render() } }, '×'))),
      h('select', { class: 'chip add', onchange: (e) => { if (e.target.value) { p.inputs.push(e.target.value); render() } } },
        h('option', { value: '' }, t('ui.add_property')), fields.filter((f) => !p.inputs.includes(f.field)).map((f) => h('option', { value: f.field }, f.name))))
    const runs = [['new', t('ui.run_new')], ['daily', t('ui.run_daily', { time: p.time || '07:00' })], ['manual', t('ui.manual')]]
    const left = h('div', { class: 'card stack g16' },
      h('div', { class: 'cols2' },
        field(t('ui.name'), input(p.name, (x) => { p.name = x }, { 'data-k': 'ai-name' })),
        field(t('ui.col_kind'), isNew ? select(p.kind, kinds, (k) => { p.kind = k; render() }) : h('input', { value: t('aikind.' + p.kind), disabled: true }))),
      h('div', { class: 'cols2' },
        field(t('ui.object'), isNew ? select(p.object, objects().map((x) => [x.id, x.name]), (x) => { p.object = x; p.inputs = []; render() }) : h('input', { value: o?.name ?? '', disabled: true })),
        field(t('ui.model'), input(p.model || 'auto', (x) => { p.model = x }, { 'data-k': 'ai-model' }))),
      field(t('ui.inputs'), inputs),
      field(t('ui.run_when'), h('div', { class: 'row wrap' }, seg(p.run, runs, (r) => { p.run = r; render() }), p.run === 'daily' ? h('input', { type: 'time', value: p.time || '07:00', style: 'width:120px', onchange: (e) => { p.time = e.target.value; render() } }) : null)),
      p.kind === 'translate' ? field(t('ui.target_lang'), select(p.target_lang || lang, ['en', 'ja', 'zh-Hans', 'ko', 'es', 'fr', 'pt-BR'].map((l) => [l, t('lang.' + l.replace('-', '_'))]), (x) => { p.target_lang = x })) : null,
      field(t('ui.prompt'), h('textarea', { 'data-k': 'ai-prompt', oninput: (e) => { p.prompt = e.target.value } }, p.prompt || '')),
      S.aiError ? h('div', { class: 'error' }, S.aiError) : null)
    const counts = new Map((v?.counts_7d || []).map((c) => [c.value, c.count]))
    let right = null
    if (p.kind === 'classify') {
      right = h('div', { class: 'card pad0' },
        h('div', { class: 'between', style: 'padding:8px 12px' }, h('h3', {}, t('ui.criteria')), btn('sm ghost', t('ui.add_criterion'), () => { p.categories.push({ value: '', rule: '' }); render() })),
        h('table', { class: 'tbl' }, h('tr', {}, h('th', { style: 'width:120px' }, t('ui.value')), h('th', {}, t('ui.rule')), h('th', { class: 'r' }, t('ui.last_7d')), h('th', {})),
          p.categories.map((c, i) => h('tr', {},
            h('td', {}, h('input', { class: 'sm', value: c.value, 'data-k': 'cv' + i, oninput: (e) => { c.value = e.target.value } })),
            h('td', {}, h('input', { class: 'sm', value: c.rule, 'data-k': 'cr' + i, oninput: (e) => { c.rule = e.target.value } })),
            h('td', { class: 'r' }, counts.get(c.value) ?? 0),
            h('td', { class: 'r' }, h('button', { class: 'btn sm ghost', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { p.categories.splice(i, 1); render() } }, '×'))))))
    } else if (p.kind === 'sentiment' || p.kind === 'yesno') {
      const vals = p.kind === 'sentiment' ? ['positive', 'neutral', 'negative'] : ['yes', 'no']
      right = h('div', { class: 'card pad0' }, h('div', { style: 'padding:8px 12px' }, h('h3', {}, t('ui.values'))),
        h('table', { class: 'tbl' }, h('tr', {}, h('th', {}, t('ui.value')), h('th', { class: 'r' }, t('ui.last_7d'))), vals.map((x) => h('tr', {}, h('td', {}, t('aival.' + x)), h('td', { class: 'r' }, counts.get(x) ?? 0)))))
    }
    const test = v?.last_test
    const testCard = test && !isNew ? h('div', { class: 'card stack', style: 'gap:6px' },
      h('div', { class: 'between' }, h('h3', {}, t('ui.test_run')), h('span', { class: 'meta' }, test.error ? '' : t('ui.records_n', { n: test.count }))),
      test.error ? h('div', { class: 'error' }, errorText({ message: test.error })) : [
        h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.match_rate')), h('span', { class: 'num' }, test.before == null ? '-' : test.before + '%', h('span', { class: 'muted', style: 'margin:0 6px' }, '→'), h('b', {}, test.after == null ? '-' : test.after + '%'))),
        h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.changed_records')), h('span', { class: 'num' }, t('ui.records_n', { n: test.changed })))]) : null
    const body = [head, h('div', { class: 'split' }, left, h('div', { class: 'stack g16' }, right, testCard))]
    if (!isNew) body.push(viewAiResults(p, o))
    return h('div', { class: 'stack g16' }, body)
  }
  function aiLabel(p, value) {
    if (value == null) return ''
    return ['sentiment', 'yesno'].includes(p.kind) ? t('aival.' + value) : value
  }
  function viewAiResults(p, o) {
    const r = S.aiResults
    const v = p._view
    const filters = [['all', t('ui.all')], ['wrong', t('ui.wrong')], ['unchecked', t('ui.unchecked')]]
    const head = h('div', { class: 'between wrap' }, h('h2', {}, t('ui.result_feedback')),
      h('div', { class: 'row wrap' },
        r?.accuracy != null ? badge(t('ui.match_n', { pct: Math.round(r.accuracy) }), 'solid') : null,
        badge(t('ui.feedback_n', { n: r?.feedback ?? 0 })),
        seg(S.aiFilter, filters, (f) => { S.aiFilter = f; loadAi(p.id) })))
    if (!r || !r.rows.length) return h('div', {}, head, h('div', { class: 'empty mt8' }, t(v?.values ? 'ui.no_results_filter' : 'ui.no_results')))
    const allowed = r.allowed || []
    const rows = r.rows.map((x) => {
      const fixing = S.fixing[x.key] || x.feedback === 'fixed'
      const fixedCell = !fixing ? h('td', {}) : allowed.length
        ? h('td', {}, h('select', { class: 'sm', style: 'width:130px', onchange: (e) => fix(p, x, e.target.value) }, h('option', { value: '' }, ''), allowed.map((a) => h('option', { value: a, selected: a === x.fixed ? 'selected' : null }, aiLabel(p, a)))))
        : h('td', {}, h('input', { class: 'sm', value: x.fixed ?? '', 'data-k': 'fx' + x.key, onchange: (e) => fix(p, x, e.target.value) }))
      return h('tr', {},
        h('td', { class: 'mono' }, x.key),
        h('td', {}, h('div', { class: 'cell' }, (x.input || '').replace(/^[^:\n]+: /gm, '').replace(/\n/g, ' '))),
        h('td', {}, aiLabel(p, x.value), x.confidence != null && x.confidence < (p.threshold ?? 0.6) ? h('span', { class: 'meta', style: 'margin-left:6px' }, Math.round(x.confidence * 100) + '%') : null),
        h('td', {}, h('div', { class: 'row' },
          btn('sm ' + (x.feedback === 'ok' ? '' : 'outline'), t('ui.right'), () => act(() => call('feedback', { property: p.id, key: x.key, verdict: x.feedback === 'ok' ? 'clear' : 'ok' }), () => loadAi(p.id))),
          btn('sm ' + (fixing ? '' : 'outline'), t('ui.wrong_btn'), () => { if (x.feedback === 'fixed') act(() => call('feedback', { property: p.id, key: x.key, verdict: 'clear' }), () => loadAi(p.id)); else { S.fixing[x.key] = !S.fixing[x.key]; render() } }))),
        fixedCell)
    })
    return h('div', {}, head, h('div', { class: 'card pad0 mt8 tablewrap' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', { style: 'width:110px' }, o?.key ?? ''), h('th', {}, p.inputs.map((i) => fieldName(o, i)).join(', ')), h('th', { style: 'width:120px' }, t('ui.ai_result')), h('th', { style: 'width:150px' }, t('ui.feedback')), h('th', { style: 'width:140px' }, t('ui.fixed_value'))),
      rows)),
      r.total > r.rows.length ? h('div', { class: 'row mt8', style: 'justify-content:center' }, btn('sm ghost', t('ui.more'), () => { S.aiLimit += 20; loadAi(p.id) })) : null)
  }
  async function fix(p, x, value) {
    if (!value) return
    await act(() => call('feedback', { property: p.id, key: x.key, verdict: 'fixed', value }), () => { delete S.fixing[x.key]; return loadAi(p.id) })
  }
  async function saveAi() {
    const p = S.aiDraft
    S.aiError = ''
    const { _view, ...body } = p
    body.categories = (body.categories || []).filter((c) => c.value.trim())
    try {
      const r = await call('save_ai_property', { property: body })
      const id = r.property?.id || r.id
      await refresh()
      await loadAi(id)
    } catch (err) {
      S.aiError = errorText(err)
      render()
    }
  }
  async function testAi() {
    const p = S.aiDraft
    const { _view, ...body } = p
    body.categories = (body.categories || []).filter((c) => c.value.trim())
    await act(() => call('test_ai_property', { id: p.id, draft: body }))
    pollUntilIdle(() => loadAi(p.id))
  }
  async function deleteAi() {
    const p = S.aiDraft
    if (!(await confirmAsk(t('ui.remove_ai_q', { name: p.name }), t('ui.delete')))) return
    await act(() => call('delete_ai_property', { id: p.id }), () => { S.aiSel = null; S.aiDraft = null; S.aiResults = null })
  }

  // ---------- metrics ----------
  const aggs = () => [['count', t('agg.count')], ['sum', t('agg.sum')], ['avg', t('agg.avg')], ['count_distinct', t('agg.count_distinct')], ['percentile', t('agg.percentile')], ['sla', t('agg.sla')]]
  const kindLabel = (m) => m.kind === 'derived' ? t('agg.derived') : /^p\d+$/.test(m.kind) ? m.kind.toUpperCase() : t('agg.' + m.kind)
  function newMetric() {
    const o = objectById(S.objSel) || objects()[0]
    S.tab = 'metrics'
    S.mSel = null
    S.mError = ''
    S.mDraft = { id: '', name: '', calc: 'aggregate', object: o.id, agg: 'count', percentile: 90, field: null, filters: [], time: null, grain: 'day', by: [], unit: '', good_direction: 'up', target: null, sla: null, derived: null, description: '' }
    previewMetric()
    render()
  }
  function selectMetric(id) {
    const m = (S.ov.metrics || []).find((x) => x.id === id)
    if (!m) return
    S.mSel = id
    S.mError = ''
    S.mDraft = JSON.parse(JSON.stringify(m))
    if (m.derived) { S.mDraft.derived.a = m.derived.a; S.mDraft.derived.b = m.derived.b }
    previewMetric()
    render()
  }
  let previewTimer = null
  function previewMetric() {
    clearTimeout(previewTimer)
    previewTimer = setTimeout(async () => {
      const m = S.mDraft
      if (!m) return
      const to = new Date()
      const from = new Date(to.getTime() - 13 * 864e5)
      const d = (x) => x.toISOString().slice(0, 10)
      const def = { ...m, name: m.name || 'preview' }
      if (def.calc === 'derived' && !(def.derived?.a && def.derived?.b)) { S.mPreview = null; render(); return }
      try {
        S.mPreview = await call('query', { definition: def, from: d(from), to: d(to), grain: m.grain === 'hour' ? 'day' : m.grain || 'day' })
      } catch (err) {
        S.mPreview = { error: errorText(err) }
      }
      render()
    }, 250)
  }
  function viewMetrics() {
    const list = S.ov.metrics ?? []
    if (!S.mDraft && list.length) { S.mSel = list[0].id; S.mDraft = JSON.parse(JSON.stringify(list[0])); previewMetric() }
    const groups = []
    for (const o of objects()) {
      const ms = list.filter((m) => m.object === o.id)
      if (ms.length) groups.push(h('div', { class: 'li head' }, o.name), ms.map((m) => h('button', { class: 'li' + (S.mSel === m.id ? ' sel' : ''), type: 'button', onclick: () => selectMetric(m.id) }, h('span', { class: 'grow ellipsis' }, m.name), h('span', { class: 'meta' }, kindLabel(m)))))
    }
    const left = h('div', {}, list.length ? h('div', { class: 'list' }, groups) : h('div', { class: 'empty' }, t(objects().length ? 'ui.no_metrics' : 'ui.no_objects_first')))
    return h('div', { class: 'side-layout' }, left, S.mDraft ? viewMetricEditor(S.mDraft) : h('div', {}))
  }
  function viewMetricEditor(m) {
    const o = objectById(m.object)
    const fields = fieldsOf(o)
    const upd = (fn) => (v) => { fn(v); previewMetric(); render() }
    const isNew = !m.id
    const head = h('div', { class: 'between wrap' },
      h('div', { class: 'row wrap' }, h('h2', {}, m.name || t('ui.new_metric')), o ? badge(o.name) : null),
      h('div', { class: 'row' },
        isNew ? null : btn('outline', t('ui.duplicate'), () => { S.mDraft = { ...JSON.parse(JSON.stringify(m)), id: '', name: t('ui.copy_of', { name: m.name }) }; S.mSel = null; render() }),
        isNew ? null : btn('danger', t('ui.delete'), deleteMetric),
        btn('', t('ui.save'), saveMetric)))
    const calc = field(t('ui.calc'), seg(m.calc, [['aggregate', t('ui.aggregate')], ['derived', t('agg.derived')]], (c) => {
      m.calc = c
      if (c === 'derived' && !m.derived) m.derived = { op: 'ratio', a: '', b: '', scale: 1 }
      previewMetric(); render()
    }))
    const left = [field(t('ui.name'), input(m.name, (v) => { m.name = v }, { 'data-k': 'm-name' })), calc]
    if (m.calc === 'derived') {
      const others = (S.ov.metrics || []).filter((x) => x.id !== m.id).map((x) => [x.id, x.name])
      const d = m.derived
      left.push(field(t('ui.formula'), h('div', { class: 'row wrap', style: 'gap:6px' },
        select(d.a, [['', ''], ...others], upd((v) => { d.a = v }), { class: 'chip' }),
        select(d.op, [['ratio', '/'], ['diff', '-'], ['sum', '+']], upd((v) => { d.op = v }), { class: 'chip mono' }),
        select(d.b, [['', ''], ...others], upd((v) => { d.b = v }), { class: 'chip' }),
        h('span', { class: 'mono' }, '×'),
        h('input', { class: 'sm num', type: 'number', style: 'width:80px', value: d.scale ?? 1, onchange: (e) => { d.scale = Number(e.target.value) || 1; previewMetric() } }))))
      left.push(h('div', { class: 'cols2' },
        field(t('ui.unit'), input(m.unit, (v) => { m.unit = v }, { 'data-k': 'm-unit' })),
        field(t('ui.grain'), select(m.grain, [['hour', t('grain.hour')], ['day', t('grain.day')], ['week', t('grain.week')], ['month', t('grain.month')]], upd((v) => { m.grain = v })))))
    } else {
      const numeric = fields.filter((f) => f.kind === 'number')
      const valueFields = m.agg === 'count' || m.agg === 'count_distinct' ? fields : numeric
      left.push(field(t('ui.object'), select(m.object, objects().map((x) => [x.id, x.name]), upd((v) => { m.object = v; m.field = null; m.filters = []; m.by = []; m.time = null }))))
      left.push(h('div', { class: m.agg === 'percentile' ? 'cols3' : 'cols2' },
        field(t('ui.agg'), select(m.agg, aggs(), upd((v) => { m.agg = v; if (v === 'sla' && !m.sla) m.sla = { start: '', end: '', minutes: 60, goal: 95 } }))),
        m.agg === 'sla' ? h('div') : field(t('ui.agg_field'), select(m.field || '', [['', m.agg === 'count' ? t('ui.all_rows') : ''], ...valueFields.map((f) => [f.field, f.name])], upd((v) => { m.field = v || null }))),
        m.agg === 'percentile' ? field(t('ui.percentile'), select(m.percentile || 90, [[50, '50'], [90, '90'], [95, '95'], [99, '99']], upd((v) => { m.percentile = Number(v) }))) : null))
      left.push(h('div', { class: 'cols2' },
        field(t('ui.time_property'), select(m.time || '', [['', o?.time ? fieldName(o, o.time) : t('ui.none')], ...fields.filter((f) => f.kind === 'date').map((f) => [f.field, f.name])], upd((v) => { m.time = v || null }))),
        field(t('ui.unit'), input(m.unit, (v) => { m.unit = v }, { 'data-k': 'm-unit' }))))
      left.push(field(t('ui.filters'), viewFilters(m, fields)))
      left.push(field(t('ui.grain'), seg(m.grain || 'day', [['hour', t('grain.hour')], ['day', t('grain.day')], ['week', t('grain.week')], ['month', t('grain.month')]], upd((v) => { m.grain = v }))))
      left.push(field(t('ui.split_by'), h('div', { class: 'chips' },
        m.by.map((b, i) => h('span', { class: 'chip' }, fieldName(o, b), h('button', { class: 'x', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { m.by.splice(i, 1); render() } }, '×'))),
        h('select', { class: 'chip add', onchange: (e) => { if (e.target.value) { m.by.push(e.target.value); render() } } },
          h('option', { value: '' }, t('ui.add_property')), fields.filter((f) => (f.kind === 'category' || f.kind === 'text') && !m.by.includes(f.field)).map((f) => h('option', { value: f.field }, f.name))))))
    }
    left.push(field(t('ui.description'), input(m.description, (v) => { m.description = v }, { 'data-k': 'm-desc' })))
    if (S.mError) left.push(h('div', { class: 'error' }, S.mError))
    const unitSuffix = m.unit ? ` (${m.unit})` : ''
    const goal = h('div', { class: 'card stack g16' }, h('h3', {}, t('ui.goal')), h('div', { class: 'cols2' },
      field(t('ui.good_direction'), select(m.good_direction || 'up', [['up', t('ui.up_good')], ['down', t('ui.down_good')]], (v) => { m.good_direction = v })),
      field(t('ui.target') + unitSuffix, h('input', { class: 'num', type: 'number', value: m.target ?? '', onchange: (e) => { m.target = e.target.value === '' ? null : Number(e.target.value); previewMetric() } }))))
    const dates = fields.filter((f) => f.kind === 'date')
    const slaOn = m.calc === 'aggregate' && m.agg === 'sla'
    const sla = m.calc === 'derived' ? null : h('div', { class: 'card stack g16' },
      h('div', { class: 'between' }, h('h3', {}, t('agg.sla')), sw(slaOn, () => {
        if (slaOn) { m.agg = 'count'; m.sla = null } else { m.agg = 'sla'; m.sla = m.sla || { start: o?.time || dates[0]?.field || '', end: dates.find((d) => d.field !== (o?.time || dates[0]?.field))?.field || '', minutes: 60, goal: 95 }; if (!m.unit) m.unit = '%' }
        previewMetric(); render()
      })),
      slaOn ? [
        h('div', { class: 'cols2' },
          field(t('ui.sla_start'), select(m.sla.start, dates.map((f) => [f.field, f.name]), upd((v) => { m.sla.start = v }))),
          field(t('ui.sla_end'), select(m.sla.end, [['', ''], ...dates.map((f) => [f.field, f.name])], upd((v) => { m.sla.end = v })))),
        h('div', { class: 'cols2' },
          field(t('ui.sla_minutes'), h('input', { class: 'num', type: 'number', value: m.sla.minutes ?? 60, onchange: (e) => { m.sla.minutes = Number(e.target.value) || 0; previewMetric() } })),
          field(t('ui.sla_goal'), h('input', { class: 'num', type: 'number', value: m.sla.goal ?? '', onchange: (e) => { m.sla.goal = e.target.value === '' ? null : Number(e.target.value) } })))] : null)
    const pv = S.mPreview
    const last = pv?.series?.length ? pv.series[pv.series.length - 1].value : null
    const preview = h('div', { class: 'card' },
      h('div', { class: 'between' }, h('h3', {}, t('ui.preview')), h('div', { class: 'row' }, pv && !pv.error ? badge(fmtNum(pv.total ?? last, m.unit), 'solid num') : null, h('span', { class: 'meta' }, t('ui.last_14d')))),
      pv?.error ? h('div', { class: 'meta mt12' }, pv.error) : pv?.series ? h('div', { class: 'mt12' }, board.chartBox((w, hh) => board.chart({ w, h: hh, label: m.name, labels: pv.series.map((p) => p.t), series: [{ name: m.name, values: pv.series.map((p) => p.value) }], kind: 'line', target: m.target, showTarget: m.target != null, targetLabel: t('ui.target_short', { value: fmtNum(m.target, m.unit) }) }), 170)) : null)
    return h('div', { class: 'stack g16' }, head, h('div', { class: 'split' }, h('div', { class: 'card stack g16' }, left), h('div', { class: 'stack g16' }, goal, sla, preview)))
  }
  function viewFilters(m, fields) {
    const o = objectById(m.object)
    const ops = [['in', t('op.in')], ['not_in', t('op.not_in')], ['eq', t('op.eq')], ['ne', t('op.ne')], ['gt', t('op.gt')], ['gte', t('op.gte')], ['lt', t('op.lt')], ['lte', t('op.lte')], ['contains', t('op.contains')], ['empty', t('op.empty')], ['not_empty', t('op.not_empty')]]
    return h('div', { class: 'stack' },
      m.filters.map((f, i) => h('div', { class: 'frow' },
        h('select', { onchange: (e) => { f.field = e.target.value; f.values = []; previewMetric(); render() } }, fields.map((x) => h('option', { value: x.field, selected: x.field === f.field ? 'selected' : null }, x.name))),
        h('select', { onchange: (e) => { f.op = e.target.value; previewMetric(); render() } }, ops.map(([v, l]) => h('option', { value: v, selected: v === f.op ? 'selected' : null }, l))),
        ['empty', 'not_empty'].includes(f.op) ? h('div') : h('div', { class: 'chips', style: 'min-height:36px' },
          f.values.map((v, j) => h('span', { class: 'chip' }, String(v), h('button', { class: 'x', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { f.values.splice(j, 1); previewMetric(); render() } }, '×'))),
          h('input', { class: 'sm', style: 'width:90px', placeholder: t('ui.value'), onkeydown: (e) => { if (e.key === 'Enter' && e.target.value.trim()) { f.values.push(e.target.value.trim()); previewMetric(); render() } } })),
        h('button', { class: 'btn sm ghost', type: 'button', 'aria-label': t('ui.delete'), onclick: () => { m.filters.splice(i, 1); previewMetric(); render() } }, '×'))),
      h('div', {}, btn('sm ghost', t('ui.add_filter'), () => { m.filters.push({ field: fields[0]?.field, op: 'in', values: [] }); render() })))
  }
  async function saveMetric() {
    S.mError = ''
    try {
      const m = await call('save_metric', { metric: S.mDraft })
      S.mSel = m.id
      await refresh()
      selectMetric(m.id)
    } catch (err) {
      S.mError = errorText(err)
      render()
    }
  }
  async function deleteMetric() {
    const m = S.mDraft
    if (!(await confirmAsk(t('ui.remove_metric_q', { name: m.name }), t('ui.delete')))) return
    await act(() => call('delete_metric', { id: m.id }), () => { S.mSel = null; S.mDraft = null })
  }

  // ---------- AI metric suggestions ----------
  function openSuggest() {
    S.drawer = { objects: objects().map((o) => o.id), candidates: null, picked: [], loading: false, error: '' }
    render()
    makeSuggestions()
  }
  async function makeSuggestions() {
    const d = S.drawer
    d.loading = true
    d.error = ''
    render()
    try {
      const r = await call('suggest_metrics', { objects: d.objects })
      d.candidates = r.candidates
      d.picked = r.candidates.slice(0, 3).map((_, i) => i)
    } catch (err) {
      d.error = errorText(err)
    }
    d.loading = false
    render()
  }
  function viewDrawer() {
    const d = S.drawer
    const close = () => { S.drawer = null; render() }
    const objPick = h('div', { class: 'chips grow' }, objects().map((o) => h('label', { class: 'chip' },
      h('input', { type: 'checkbox', checked: d.objects.includes(o.id), onchange: (e) => { d.objects = e.target.checked ? [...d.objects, o.id] : d.objects.filter((x) => x !== o.id) } }), o.name)))
    const cands = d.candidates || []
    const list = d.loading ? h('div', { class: 'empty' }, t('ui.making')) : d.error ? h('div', { class: 'empty' }, d.error) : cands.length ? h('div', { class: 'list' }, cands.map((c, i) => h('label', { class: 'li top' },
      h('input', { type: 'checkbox', style: 'margin-top:3px', checked: d.picked.includes(i), onchange: (e) => { d.picked = e.target.checked ? [...d.picked, i] : d.picked.filter((x) => x !== i); render() } }),
      h('div', { class: 'grow' }, h('b', {}, c.name), h('div', { class: 'meta' }, c.description),
        h('div', { class: 'row wrap mt8', style: 'gap:6px' }, badge(kindLabel(c)), c.object_name ? badge(c.object_name) : null, c.preview_text ? badge(c.preview_text, 'solid num') : null))))) : d.candidates ? h('div', { class: 'empty' }, t('ui.no_candidates')) : null
    return drawer(t('ui.ai_metrics'), close, [
      h('div', { class: 'row' }, objPick, btn('sm outline', t('ui.remake'), makeSuggestions, { disabled: d.loading || !d.objects.length })),
      d.candidates ? h('div', { class: 'row' }, badge(t('ui.candidates_n', { n: cands.length })), badge(t('ui.picked_n', { n: d.picked.length }))) : null,
      list,
    ], [btn('outline', t('ui.cancel'), close), btn('', t('ui.add_n_metrics', { n: d.picked.length }), addPicked, { disabled: !d.picked.length || S.busy })])
  }
  async function addPicked() {
    const d = S.drawer
    const picked = d.picked.map((i) => d.candidates[i])
    // Plain metrics first, so derived ones can name them.
    const order = [...picked.filter((c) => c.calc !== 'derived'), ...picked.filter((c) => c.calc === 'derived')]
    let last = null
    S.busy = true
    for (const c of order) {
      try {
        last = await call('save_metric', { metric: c })
      } catch (err) {
        toast(`${c.name}: ${errorText(err)}`)
      }
    }
    S.busy = false
    S.drawer = null
    await refresh()
    if (last) selectMetric(last.id)
  }

  // ---------- approvals ----------
  async function loadApprovals() {
    try {
      const r = await call('approvals', { status: S.apStatus })
      S.apList = r.approvals
      S.apCounts = r.counts
      if (!S.apList.some((a) => a.id === S.apSel)) S.apSel = S.apList[0]?.id ?? null
    } catch (err) {
      toast(errorText(err))
    }
    render()
  }
  function requester(a) { return t('req.' + (a.requested_by || 'me')) }
  function viewApprovals() {
    const c = S.apCounts || S.ov.approvals
    const tabs = seg(S.apStatus, [['pending', t('ui.ap_pending_n', { n: c.pending })], ['approved', t('ui.ap_approved_n', { n: c.approved })], ['rejected', t('ui.ap_rejected_n', { n: c.rejected })]], (s) => { S.apStatus = s; loadApprovals() })
    const statusBadgeAp = (a) => a.status === 'pending' ? badge(t('ui.pending'), 'accent') : a.status === 'approved' ? badge(t('ui.approved')) : badge(t('ui.rejected'), 'danger')
    const list = S.apList.length ? h('div', { class: 'card pad0 tablewrap' }, h('table', { class: 'tbl' },
      h('tr', {}, h('th', {}, t('ui.col_kind')), h('th', {}, t('ui.target_col')), h('th', {}, t('ui.requested_by')), h('th', {}, t('ui.at')), h('th', {}, t('ui.col_status'))),
      S.apList.map((a) => h('tr', { class: 'click' + (a.id === S.apSel ? ' sel' : ''), onclick: () => { S.apSel = a.id; render() } },
        h('td', {}, t('apkind.' + a.kind)),
        h('td', {}, h('b', {}, a.target_name), h('div', { class: 'meta' }, a.items?.length ? t('ui.object_records', { name: a.object_name, n: a.items.length }) : a.object_name)),
        h('td', {}, requester(a)), h('td', { class: 'num' }, when(a.at)), h('td', {}, statusBadgeAp(a))))))
      : h('div', { class: 'empty' }, t('ui.no_approvals'))
    const sel = S.apList.find((a) => a.id === S.apSel)
    return h('div', {}, h('div', { class: 'row' }, tabs), h('div', { class: 'split mt12' }, list, sel ? viewApproval(sel) : h('div')))
  }
  function diffRows(before, after) {
    const rows = []
    const b = before || {}, a = after || {}
    if (a.categories || b.categories) {
      const map = new Map()
      for (const c of b.categories || []) map.set(c.value, [c.rule, null])
      for (const c of a.categories || []) map.set(c.value, [map.get(c.value)?.[0] ?? null, c.rule])
      for (const [k, [x, y]] of map) if (x !== y) rows.push([k, x, y])
    }
    const keys = ['name', 'prompt', 'inputs', 'kind', 'agg', 'percentile', 'field', 'filters', 'time', 'grain', 'by', 'unit', 'good_direction', 'target', 'sla', 'derived', 'description']
    for (const k of keys) {
      if (!(k in a) && !(k in b)) continue
      const x = JSON.stringify(b[k] ?? null), y = JSON.stringify(a[k] ?? null)
      if (x !== y) rows.push([t('field.' + k), b[k] == null ? null : typeof b[k] === 'object' ? x : String(b[k]), a[k] == null ? null : typeof a[k] === 'object' ? y : String(a[k])])
    }
    return rows
  }
  function viewApproval(a) {
    const parts = [h('div', { class: 'between' }, h('div', { class: 'row wrap' }, h('h2', {}, a.target_name), badge(t('apkind.' + a.kind))))]
    if (a.kind === 'criteria_change' || a.kind === 'metric_change') {
      const rows = diffRows(a.before, a.after)
      parts.push(h('div', { class: 'list' }, h('div', { class: 'li head' }, h('span', { style: 'width:90px' }, t('ui.item')), h('span', { class: 'grow' }, t('ui.before')), h('span', { class: 'grow' }, t('ui.after'))),
        rows.map(([k, x, y]) => h('div', { class: 'li top' }, h('span', { style: 'width:90px' }, k), h('span', { class: 'grow ' + (x == null ? 'meta' : 'muted'), style: 'word-break:break-all' }, x ?? t('ui.none')), h('span', { class: 'grow', style: 'word-break:break-all' }, y ?? t('ui.none'))))))
    }
    if (a.kind === 'criteria_change') {
      const tr = a.test
      parts.push(h('div', { class: 'stack', style: 'gap:6px' },
        h('div', { class: 'between' }, h('span', { class: 'label', style: 'margin:0' }, t('ui.test_run')),
          tr && !tr.error ? h('span', { class: 'meta' }, t('ui.records_n', { n: tr.count })) : a.status === 'pending' ? btn('sm outline', t('ui.test_run'), () => act(() => call('test_ai_property', { id: a.target }), () => pollUntilIdle(loadApprovals))) : null),
        tr?.error ? h('div', { class: 'error' }, errorText({ message: tr.error })) : tr ? [
          h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.match_rate')), h('span', { class: 'num' }, h('span', { class: 'muted' }, tr.before == null ? '-' : tr.before + '%'), h('span', { class: 'muted', style: 'margin:0 6px' }, '→'), h('b', {}, tr.after == null ? '-' : tr.after + '%'))),
          h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.changed_records')), h('span', { class: 'num' }, t('ui.records_n', { n: tr.changed }))),
          h('div', { class: 'between' }, h('span', { class: 'muted' }, t('ui.rerun_records')), h('span', { class: 'num' }, t('ui.records_n', { n: tr.rerun })))] : null))
    }
    if (a.items?.length) {
      const p = (S.ov.ai_properties || []).find((x) => x.id === a.target) || {}
      const low = a.kind === 'low_confidence'
      parts.push(h('div', { class: 'card pad0 tablewrap', style: 'max-height:440px;overflow-y:auto' }, h('table', { class: 'tbl' },
        h('tr', {}, h('th', {}, t('ui.key')), h('th', {}, t('ui.input')), h('th', {}, low ? t('ui.ai_result') : t('ui.before')), h('th', { class: low ? 'r' : '' }, low ? t('ui.confidence') : t('ui.after'))),
        a.items.slice(0, 200).map((it) => h('tr', {}, h('td', { class: 'mono' }, it.key), h('td', {}, h('div', { class: 'cell', style: 'max-width:140px' }, (it.input || '').replace(/^[^:\n]+: /gm, ''))),
          low ? [h('td', {}, aiLabel(p, it.after)), h('td', { class: 'r' }, it.confidence != null ? Math.round(it.confidence * 100) + '%' : '')]
            : [h('td', { class: 'muted' }, aiLabel(p, it.before)), h('td', {}, aiLabel(p, it.after))])))))
    }
    if (a.status === 'pending') {
      parts.push(field(t('ui.note'), input(a._note, (v) => { a._note = v }, { 'data-k': 'ap-note' })))
      parts.push(h('div', { class: 'row', style: 'justify-content:flex-end' },
        btn('danger', t('ui.reject'), () => act(() => call('reject', { id: a.id, note: a._note || '' }), loadApprovals)),
        btn('', t('ui.approve'), () => act(() => call('approve', { id: a.id, note: a._note || '' }), loadApprovals))))
    } else if (a.note) {
      parts.push(h('div', { class: 'meta' }, a.note))
    }
    return h('div', { class: 'card stack g16' }, parts)
  }

  function pollUntilIdle(after) {
    const tick = async () => {
      await refresh()
      if (S.ov?.jobs?.length) setTimeout(tick, 2000)
      else after?.()
    }
    setTimeout(tick, 1500)
  }

  // ---------- the tab ----------
  function open(k) {
    S.tab = k
    if (!S.ov) return
    if (k === 'approvals') loadApprovals()
    if (k === 'ai' && S.aiSel) loadAi(S.aiSel)
    if (k === 'metrics' && S.mDraft) previewMetric()
  }
  function view() {
    if (!S.ov) return { body: loading() }
    const none = !objects().length
    const pending = S.ov.approvals.pending
    const subs = [['connect', t('ui.tab_connect')], ['template', t('ui.tab_template')], ['sources', t('ui.tab_sources')], ['ontology', t('ui.objects')], ['ai', t('ui.tab_ai')], ['metrics', t('ui.tab_metrics')], ['approvals', [t('ui.tab_approvals'), pending ? count(pending) : null]]]
    if (S.tab === 'connect' || S.tab === 'template') return { subs, sub: S.tab, ...cx.dataSub(S.tab) }
    return {
      subs: [['connect', t('ui.tab_connect')], ['template', t('ui.tab_template')], ['sources', t('ui.tab_sources')], ['ontology', t('ui.objects')], ['ai', t('ui.tab_ai')], ['metrics', t('ui.tab_metrics')], ['approvals', [t('ui.tab_approvals'), pending ? count(pending) : null]]],
      sub: S.tab,
      actions: {
        sources: S.ov.sources.length ? [btn('outline', t('ui.sync_all'), () => act(() => call('refresh_source'))), btn('', t('ui.add_source'), addingSource)] : [],
        ontology: [btn('', t('ui.add_object'), startObject, { disabled: !S.ov.sources.length })],
        ai: [btn('', t('ui.add_ai'), newAi, { disabled: none })],
        metrics: [btn('outline', t('ui.ai_metrics'), openSuggest, { disabled: none }), btn('', t('ui.add_metric'), newMetric, { disabled: none })],
      }[S.tab],
      body: { sources: viewSources, ontology: viewOntology, ai: viewAi, metrics: viewMetrics, approvals: viewApprovals }[S.tab](),
      over: S.drawer ? viewDrawer()
        : S.adding && S.ov.sources.length ? drawer(S.editSource ? t('ui.edit_source') : t('ui.add_source'), closeSource, viewAddSource(), sourceButtons()) : null,
    }
  }
  function escape() {
    if (S.drawer) S.drawer = null
    else if (S.adding) return closeSource()
    else return
    render()
  }
  const busy = () => S.ov?.jobs?.length || S.ov?.sources.some((s) => s.status === 'syncing')
  return { S, view, open, refresh, escape, busy, useFile }
})()
