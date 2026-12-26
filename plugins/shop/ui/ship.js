// Shipping: invoice numbers, ways to ship, and the rules that choose one.
/** A courier's name: one of the list, or any other typed in. */
const carrierInput = (n, k, extra = {}) => { const id = 'carriers-' + k; return [input(n[k] === 'self' ? carrierName('self') : n[k], (v) => { n[k] = v.trim() === carrierName('self') ? 'self' : v.trim() }, { list: id, 'data-k': id, 'aria-label': t('ship.carrier'), ...extra }), h('datalist', { id }, carrierOpts().map(([, name]) => h('option', { value: name })))] }

SCREENS.invoices = (() => {
  const FLOW = ['none', 'ready', 'sent']
  const wayCarrier = (o) => by(M.ways, o.way_id)?.carrier ?? ''
  const carrierOf = (o) => o.carrier || wayCarrier(o)
  const step = (o) => o.state !== 'ship' ? 'sent' : carrierOf(o) === 'self' || (carrierOf(o) && o.track) ? 'ready' : 'none'
  async function sendAll(rows, clear) {
    const ready = rows.filter((o) => step(o) === 'ready')
    if (!ready.length) return toast(t('ship.track_first'), 'info')
    const r = await send('sell.send', { ids: idsOf(ready) })
    if (!r) return
    clear()
    draw()
    const file = (r.file ?? []).reduce((s, x) => s + x.n, 0)
    if (r.running) return
    if (r.failed) toast(`${t('ship.failed', { n: r.failed })} ${said(r.error) ?? ''}`.trim(), 'error')
    else if (r.sent || file) toast([r.sent && t('ship.sent', { n: r.sent }), file && t('ship.by_file', { n: file })].filter(Boolean).join(' '))
    const left = rows.filter((o) => step(o) === 'none').length + r.skipped
    if (left) toast(t('ship.skipped', { n: left }), 'info')
    if (file) shopFiles()
  }
  function shopFiles() {
    const list = shops().filter((c) => c.way === 'file').map((c) => [c, L.orders.filter((o) => o.channel_id === c.id && o.in_file).length]).filter((x) => x[1])
    if (!list.length) return toast(t('ship.no_file'), 'info')
    shopFilePop(t('ship.shop_file'), t('ship.shop_file_hint'), list, async (c) => keepFile(await act('file' + c.id, () => call('sell.sent_file', { channel_id: c.id }))))
  }
  async function read(file) {
    const r = await readSheet('sell.invoice_file', (path, password) => call('sell.invoice_file', { path, password }), file?.path)
    if (r?.n == null) return
    if (r.n) { ST.invoices && Object.assign(ST.invoices, { sel: new Set(), a: { ...ST.invoices.a, step: 'ready' } }); draw() }
    toast([r.n ? t('ship.read', { n: r.n }) : t('ship.read_none'), r.known && t('ship.known', { n: r.known }), r.missed && t('ship.missed', { n: r.missed })].filter(Boolean).join(' '), r.n ? 'ok' : 'info')
  }
  const track = async (o, v) => v.trim() === o.track ? draw() : sendRow(o.id, 'sell.track_set', { ids: [o.id], carrier: carrierOf(o), track: v.trim() })
  async function carriers(rows, clear, v) {
    const list = rows.filter((o) => o.state === 'ship')
    if (!list.length) { toast(t('grid.pick_first'), 'info'); return draw() }
    if (await send('sell.track_set', { ids: idsOf(list), carrier: v })) { clear(); draw() }
  }
  const spec = () => ({
    rows: L.orders.filter((o) => ['ship', 'moving', 'done'].includes(o.state)), dates: [['at', t('orders.at')]],
    picks: [{ k: 'ch', name: t('sell.all_channels'), opts: shopOpts(), test: (r, v) => r.channel_id === v }, { k: 'by', name: t('ship.all_carriers'), opts: carrierOpts(), test: (r, v) => carrierOf(r) === v }], sorts: [['at', t('orders.at'), (r) => r.at], ['due', t('ship.due'), (r) => r.due]], desc: false,
    find: [['no', t('orders.no'), (r) => r.no], ['name', t('pool.name'), goodsOf], ['track', t('ship.track'), (r) => r.track]],
    steps: { list: FLOW.map((k) => [k, t('ship.step.' + k)]), of: step }, init: { step: 'none' },
    empty: t('ship.empty'),
    tools: (rows, clear) => [workBtn('sell.send', t('ship.send'), need(rows, () => sendAll(rows, clear)), 'accent'), select('', [['', t('ship.change_carrier')], ...carrierOpts()], (v) => carriers(rows, clear, v), { 'aria-label': t('ship.change_carrier') })],
    right: [workBtn('sell.invoice_file', [svg('upload', 13), t('ship.read_file')], () => read()), workBtn('sell.courier_file', [svg('download', 13), t('ship.courier_file')], async () => keepFile(await act('sell.courier_file', () => call('sell.courier_file', { ids: [...ST.invoices.sel] }))), 'green'), btn([svg('download', 13), t('ship.shop_file')], shopFiles, 'green')],
    cols: [
      { h: [t('sell.channel'), t('orders.no')], cell: (r) => [h('b', {}, shopName(r.channel_id)), h('div', {}, link(r.no, () => orderPop(r.id)))] },
      { h: [t('pool.name'), t('pool.option')], cls: 'wide', cell: (r) => [h('div', { class: 'b' }, goodsOf(r)), sub(`${r.option || optionName('')} · ${comma(r.qty)}`)] },
      { h: [t('orders.buyer'), t('orders.place')], cell: (r) => [r.who || '-', sub(r.area || '-')] },
      { h: [t('sell.way'), t('ship.due')], cell: (r) => [r.way_id ? wayName(r.way_id) : '-', r.due ? h('div', { class: 'sub' + (r.state === 'ship' && r.due < M.today ? ' danger' : '') }, r.due) : null] },
      { h: t('ship.carrier'), cell: (r) => r.state === 'ship' ? select(carrierOf(r), [...carrierOf(r) ? [] : [['', t('common.pick')]], ...carrierOpts(carrierOf(r))], (v) => sendRow(r.id, 'sell.track_set', { ids: [r.id], carrier: v }), { 'aria-label': `${r.no} ${t('ship.carrier')}` }) : r.carrier ? carrierName(r.carrier) : '-' },
      { h: t('ship.track'), cell: (r) => r.state === 'ship' ? keepInput(r.track, (v) => track(r, v), { class: 'track', 'data-k': 'track' + r.id, 'aria-label': `${r.no} ${t('ship.track')}`, placeholder: carrierOf(r) === 'self' ? t('ship.no_need') : '' }) : r.track || '-' },
      { h: [t('ship.state'), t('sell.how')], cls: 'c', cell: (r) => [badge(t(step(r) === 'none' && r.track ? 'ship.no_carrier' : 'ship.step.' + step(r)), step(r) === 'none' ? 'warn' : ''), r.in_file ? h('div', { class: 'sub hot' }, t('sell.in_file')) : sub(t('sell.ways.' + (shop(r.channel_id)?.way ?? 'file'))), r.detail ? h('div', { class: 'sub danger' }, said(r.detail) ?? r.detail) : null] },
    ],
  })
  return { needs: ['orders'], view: () => grid('invoices', spec()), preset: gridPreset('invoices'), files: ([f]) => read(f) }
})()

SCREENS.ways = (() => {
  function edit(w) {
    const n = w ? { ...w, fee: typed(w.fee, M.base), free: typed(w.free, M.base), far: w.far == null ? '' : String(w.far), days: String(w.days) } : { name: '', sender: 'ours', carrier: M.carriers[0] ?? '', fee: '', free: '', far: '', days: '1', pack: true }
    const field = (k) => unit(input(n[k], (v) => { n[k] = v }, { class: 'money', inputmode: 'decimal', 'aria-label': t('ways.' + k) }), unitOf(M.base))
    async function save() {
      if (!n.name.trim()) return toast(t('error.need_name'), 'info')
      const opt = (v) => String(v).trim() === '' ? null : parse(v)
      if (await send('sell.way_save', { id: w?.id, name: n.name.trim(), sender: n.sender, carrier: n.carrier, fee: parse(n.fee), free: opt(n.free), far: opt(n.far), days: Math.max(0, parse(n.days)), pack: n.pack })) { closePop(); toast(t('common.saved')) }
    }
    async function remove() { if (await confirmAsk(t('ways.remove_ask', { name: w.name }), t('ways.remove_text'), t('common.remove'), true) && await send('sell.way_remove', { id: w.id })) { closePop(); toast(t('common.removed')) } }
    popup(w ? `${t('ways.edit')} · ${w.name}` : t('ways.add'), () => formTable([[[t('ways.name'), input(n.name, (v) => { n.name = v }, { class: 'long', 'aria-label': t('ways.name') }), true]], [[t('ways.sender'), radios('sender', n.sender, ['supplier', 'ours'].map((k) => [k, t('ways.senders.' + k)]), (v) => { n.sender = v; draw() }, t('ways.sender'))]],
      [[t('ship.carrier'), [carrierInput(n, 'carrier'), n.sender === 'supplier' ? hint(t('ways.carrier_hint')) : null]]], [[t('ways.fee'), field('fee')]], [[t('ways.free'), [field('free'), hint(t('ways.free_hint'))]]], [[t('ways.far'), [field('far'), hint(t('ways.far_hint'))]]],
      [[t('ways.days'), unit(input(n.days, (v) => { n.days = v }, { class: 'money short', inputmode: 'numeric', 'aria-label': t('ways.days') }), t('ways.days_unit'))]], [[t('ways.pack'), check(n.pack, (v) => { n.pack = v }, t('ways.pack_text'))]]]),
    { foot: () => [workBtn('sell.way_save', t('common.save'), save, 'accent'), w ? btn(t('common.remove'), remove, 'danger') : null, btn(t('common.close'), () => closePop())] })
  }
  const spec = () => ({ rows: M.ways, right: [btn(t('ways.add'), () => edit())],
    cols: [{ h: t('ways.name'), cls: 'wide', cell: (r) => link(r.name, () => edit(r), { class: 'link b' }) }, { h: t('ways.sender'), cell: (r) => t('ways.senders.' + r.sender) }, { h: t('ship.carrier'), cell: (r) => r.carrier ? carrierName(r.carrier) : t('ways.any_carrier') }, { h: [t('ways.fee'), t('ways.free')], cls: 'r', cell: (r) => [money(r.fee), sub(r.free ? t('ways.free_from', { price: money(r.free) }) : t('common.none'))] }, { h: t('ways.far'), cls: 'r', cell: (r) => r.far == null ? t('ways.no_far') : `+${money(r.far)}` }, { h: t('ways.days'), cls: 'c', cell: (r) => t('ways.within', { n: r.days }) }, { h: t('ways.pack'), cls: 'c', cell: (r) => r.pack ? t('ways.packed') : t('ways.apart') },
      { h: t('ways.wait'), cls: 'r', cell: (r) => link(comma(r.wait), () => open('orders', { way: r.id, wait: 'y' })) }, { h: t('grid.work'), cls: 'c', cell: (r) => btn(t('common.edit'), () => edit(r)) }] })
  return { needs: [], view: () => grid('ways', spec()) }
})()

SCREENS.rules = (() => {
  const TERMS = () => ({ stock: [['y', t('rules.stock.y')], ['n', t('rules.stock.n')]], send: [['direct', t('suppliers.sends.direct')], ['ours', t('suppliers.sends.ours')]], place: [['far', t('orders.far')], ['home', t('rules.place.home')]], channel: shopOpts(), amount: null })
  const valueText = (r) => r.term === 'amount' ? t('rules.from_amount', { price: money(parse(r.value)) }) : TERMS()[r.term]?.find((x) => x[0] === r.value)?.[1] ?? '-'
  function edit(r) {
    const n = r ? { ...r } : { term: 'place', value: 'far', way_id: M.ways[0]?.id }
    async function save() {
      if (n.term === 'amount' && !parse(n.value)) return toast(t('error.need_term'), 'info')
      if (await send('sell.rule_save', { id: r?.id, term: n.term, value: n.term === 'amount' ? String(parse(n.value)) : n.value, way_id: n.way_id })) { closePop(); toast(t('common.saved')) }
    }
    popup(r ? t('rules.edit') : t('rules.add'), () => formTable([[[t('rules.term'), [select(n.term, Object.keys(TERMS()).filter((k) => k !== 'channel' || shops().length).map((k) => [k, t('rules.terms.' + k)]), (v) => { n.term = v; n.value = TERMS()[v]?.[0][0] ?? ''; draw() }, { 'aria-label': t('rules.term') }),
      n.term === 'amount' ? unit(input(n.value, (v) => { n.value = v }, { class: 'money', inputmode: 'decimal', 'aria-label': t('rules.value') }), `${unitOf(M.base)} ${t('sources.or_more')}`) : select(n.value, TERMS()[n.term], (v) => { n.value = v }, { 'aria-label': t('rules.value') })]]], [[t('sell.way'), select(n.way_id, wayOpts(), (v) => { n.way_id = v }, { 'aria-label': t('sell.way') })]]]),
      { foot: () => [workBtn('sell.rule_save', t('common.save'), save, 'accent'), btn(t('common.close'), () => closePop())] })
  }
  async function apply() { const r = await send('sell.rules_apply'); if (r) toast(r.n ? t('rules.applied', { n: r.n }) : t('rules.applied_none'), r.n ? 'ok' : 'info') }
  const spec = () => ({ rows: M.rules, note: hint(t('rules.hint')),
    right: [workBtn('sell.rules_apply', t('rules.apply'), apply), btn(t('rules.add'), () => edit())],
    cols: [{ h: t('pool.order'), cls: 'c', cell: (r) => { const i = M.rules.indexOf(r); return r.term ? h('div', { class: 'line nowrap mid' }, icoBtn('chevron-up', t('common.up'), () => send('sell.rule_move', { id: r.id, by: -1 }), { disabled: i === 0 }), icoBtn('chevron-down', t('common.down'), () => send('sell.rule_move', { id: r.id, by: 1 }), { disabled: i >= M.rules.length - 2 })) : t('rules.last') } }, { h: t('rules.term'), cls: 'wide', cell: (r) => r.term ? [`${t('rules.terms.' + r.term)} `, h('b', {}, valueText(r))] : t('rules.rest') }, { h: t('sell.way'), cell: (r) => r.term ? wayName(r.way_id) : select(r.way_id, wayOpts(), (v) => send('sell.rule_save', { id: r.id, way_id: v }), { 'aria-label': t('rules.rest') }) },
      { h: t('rules.hits'), cls: 'r', cell: (r) => comma(r.hits) }, { h: t('common.use'), cls: 'c', cell: (r) => r.term ? sw(r.on, () => send('sell.rule_on', { id: r.id, on: !r.on }), t('common.use_of', { name: valueText(r) })) : t('rules.always') }, { h: t('grid.work'), cls: 'c', cell: (r) => r.term ? h('div', { class: 'line nowrap mid' }, btn(t('common.edit'), () => edit(r)), btn(t('common.remove'), () => send('sell.rule_remove', { id: r.id }), 'danger')) : '-' }] })
  return { needs: [], view: () => grid('rules', spec()) }
})()
