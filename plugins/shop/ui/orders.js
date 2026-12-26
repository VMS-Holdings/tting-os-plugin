// Orders: reading them from shops, joining them to products, and buying what they need.
const OSTATE = { link: 'danger', buy: 'warn', ship: 'warn' }
const orderBadge = (s) => badge(t('orders.state.' + s), OSTATE[s])
const goodsOf = (o) => o.name || o.given
const NOT_SENT = ['link', 'buy', 'bought', 'ship']

/** Reads new orders now, or from the shop's file. */
function collectPop() {
  async function api(c) {
    const r = await act('collect' + c.id, () => call('sell.collect', { channel_id: c.id }))
    if (r && !r.running) toast(r.n ? t('orders.got', { n: r.n }) : t('orders.got_none'), r.n ? 'ok' : 'info')
  }
  async function file(c) {
    const r = await readSheet('collect' + c.id, (path, password) => call('sell.orders_file', { channel_id: c.id, path, password }))
    if (r?.new != null) toast([r.new ? t('orders.got', { n: r.new }) : t('orders.got_none'), r.known && t('orders.known', { n: r.known }), r.link && t('orders.to_link', { n: r.link })].filter(Boolean).join(' '), r.new ? 'ok' : 'info')
  }
  popup(t('orders.collect'), () => {
    const list = shops().filter((c) => c.on)
    if (!list.length) return h('div', { class: 'none' }, t('sell.no_shop'), ' ', btn(nameOf('channels'), () => open('channels')))
    return plainTable([t('sell.channel'), t('sell.how'), t('orders.last'), ''], list.map((c) => [h('b', {}, c.name), t('sell.ways.' + c.way), [c.last_at ?? '-', c.error ? h('div', { class: 'sub danger' }, said(c.error) ?? c.error) : null],
      c.way === 'api' ? workBtn('collect' + c.id, t('orders.now'), () => api(c), 'accent') : workBtn('collect' + c.id, [svg('upload', 13), t('orders.by_file')], () => file(c))]))
  }, { w: 640, foot: () => [btn(nameOf('orders'), () => open('orders')), btn(t('common.close'), () => closePop())] })
}

/** Joins an order's words to a product. The same words are joined by themselves from then on. */
function linkPop(o) {
  const n = { q: '', p: '', k: '' }
  const words = flat(o.given)
  const near = (p) => { const w = flat(p.name); let s = 0; for (let i = 0; i + 1 < w.length; i++) if (words.includes(w.slice(i, i + 2))) s++; return w.length > 1 ? s / (w.length - 1) : 0 }
  const best = () => [...L.products].sort((a, b) => near(b) - near(a))
  const found = () => { const q = flat(n.q); return (q ? L.products.filter((p) => flat([p.name, p.raw, p.no, ...p.skus.map((k) => k.code)].join(' ')).includes(q)) : best()).slice(0, 200) }
  const pick = (id) => { n.p = id; const p = product(id), w = flat(o.given_option); n.k = (p?.skus.find((k) => w && flat(k.name) && (w.includes(flat(k.name)) || flat(k.name).includes(w))) ?? p?.skus[0])?.id ?? '' }
  async function go() {
    if (!n.p) return toast(t('error.need_product_id'), 'info')
    const r = await send('sell.link', { id: o.id, product_id: n.p, sku_id: n.k })
    if (!r) return
    closePop()
    toast(t('orders.linked', { n: r.n }))
  }
  popup(t('orders.link'), () => {
    if (!L.products.length) return h('div', { class: 'none' }, t('pool.empty'), ' ', btn(nameOf('new'), () => open('new')))
    const list = found()
    if (!list.some((p) => p.id === n.p)) pick(list[0]?.id ?? '')
    const p = product(n.p)
    return [infoTable([[[t('orders.order'), `${shopName(o.channel_id)} ${o.no}`]], [[t('orders.given'), [h('b', {}, o.given), o.given_option ? ` ${o.given_option}` : '']]]]),
      formTable([[[t('orders.find_product'), input(n.q, (v) => { n.q = v; draw() }, { class: 'long', 'data-k': 'linkq', 'aria-label': t('orders.find_product'), placeholder: t('orders.find_hint') })]],
        [[t('sell.goods'), list.length ? select(n.p, list.map((x) => [x.id, `${x.name} (${x.no})`]), (v) => { pick(v); draw() }, { class: 'long', 'aria-label': t('sell.goods') }) : hint(t('grid.none')), true]],
        [[t('pool.option'), p ? select(n.k, p.skus.map((k) => [k.id, `${optionName(k.name)} (${k.code})`]), (v) => { n.k = v }, { class: 'long', 'aria-label': t('pool.option') }) : '-', true]]]), hint(t('orders.link_hint'))]
  }, { w: 620, needs: ['products'], foot: () => [workBtn('sell.link', t('orders.link_do'), go, 'accent'), btn(t('common.close'), () => closePop())] })
}

/** Everything about one order line. */
function orderPop(id) {
  const s = { tel: '' }
  async function phone(o) {
    if (s.tel) { s.tel = ''; return draw() }
    const r = await act('contact', () => call('buyers.contact', { id: o.buyer_id }))
    if (r) { s.tel = r.tel || r.email || t('common.none'); draw() }
  }
  async function cancel(o) { if (await confirmAsk(t('orders.cancel_ask', { no: o.no }), t('orders.cancel_text'), t('orders.cancel'), true) && await send('sell.cancel', { ids: [o.id] })) toast(t('orders.canceled')) }
  popup(t('orders.order'), () => {
    const o = X.orders.get(id)
    if (!o) return h('div', { class: 'none' }, t('error.gone'))
    const k = L.buys.find((b) => b.line_id === o.id), asks = L.asks.filter((q) => q.line_id === o.id)
    return [infoTable([
      [[t('orders.no'), `${shopName(o.channel_id)} ${o.no}`], [t('orders.at'), o.at]],
      [[t('sell.goods'), [h('b', {}, goodsOf(o)), o.option || o.given_option ? ` ${o.option || o.given_option}` : '']], [t('sell.qty'), comma(o.qty)]],
      [[t('orders.buyer'), [link(o.who || '-', () => buyerPop(o.buyer_id)), s.tel ? ` ${s.tel} ` : ' ', workBtn('contact', s.tel ? t('orders.hide_tel') : t('orders.show_tel'), () => phone(o))]], [t('orders.place'), [o.area || '-', o.far ? [' ', badge(t('orders.far'))] : null]]],
      [[t('orders.amount'), money(o.amount)], [t('sell.net'), money(o.net)]],
      [[t('orders.step'), orderBadge(o.state)], [t('sell.way'), o.way_id ? wayName(o.way_id) : '-']],
      k ? [[t('buys.buy'), `${k.no} · ${t('buys.state.' + k.state)}`], [t('buys.total'), k.cur === M.base ? money(k.base) : `${money(k.foreign, k.cur)} · ${money(k.base)}`]] : null,
      [[t('ship.carrier'), o.carrier ? carrierName(o.carrier) : '-'], [t('ship.track'), o.track ? [o.track, ' ', btn(t('common.copy'), () => copyText(o.track))] : '-']],
      o.detail ? [[t('ship.problem'), h('span', { class: 'danger' }, said(o.detail) ?? o.detail)]] : null,
    ]), h('h3', { class: 'mt12' }, t('part.inquiries')), plainTable([t('ask.at'), t('ask.kind'), t('ask.text'), ''], asks.map((q) => [q.at, t('kind.' + q.kind), h('td', { class: 'wide' }, q.talk.filter((m) => !m.me).at(-1)?.text.slice(0, 200) ?? ''), btn(nameOf('asks'), () => open('asks', { id: q.id, step: q.state }))]), '', t('ask.empty'))]
  }, { w: 760, needs: ['orders', 'buys', 'asks'], foot: () => { const o = X.orders?.get(id); return [o && NOT_SENT.includes(o.state) ? btn(t('orders.cancel'), () => cancel(o), 'danger') : null, btn(t('common.close'), () => closePop())] } })
}

/** The purchase order, one for each supplier. The rate can be typed and stays as it is once ordered. */
function buyPop(ids, clear) {
  const rates = {}
  const groups = () => {
    const m = new Map()
    for (const id of ids) { const k = X.buys.get(id); if (k?.state === 'buy') { if (!m.has(k.supplier_id)) m.set(k.supplier_id, []); m.get(k.supplier_id).push(k) } }
    return [...m].map(([v, list]) => ({ v: supplier(v), id: v, list }))
  }
  const rate = (g) => g.v.cur === M.base ? 1 : rates[g.id] == null ? rateOf(g.v.cur) : parse(rates[g.id]) / per(g.v.cur) || null
  const line = (g, k) => rate(g) == null ? null : k.foreign * rate(g) + (k.intl ?? 0) * k.qty
  const total = (g) => g.list.reduce((s, k) => { const v = line(g, k); return s == null || v == null ? null : s + v }, 0)
  const sheet = async (g) => keepFile(await act('sheet' + g.id, () => call('sell.buy_sheet', { supplier_id: g.id, ids: idsOf(g.list) })))
  async function copy(g) { const r = await act('sheet' + g.id, () => call('sell.buy_sheet', { supplier_id: g.id, ids: idsOf(g.list), as: 'text' })); if (r?.text) copyText(r.text) }
  async function done() {
    const list = groups()
    if (list.some((g) => rate(g) == null)) return toast(t('error.no_rate'), 'info')
    const r = await send('sell.buy_done', { groups: list.map((g) => ({ supplier_id: g.id, rate: rate(g), ids: idsOf(g.list) })) })
    if (!r) return
    clear?.()
    closePop()
    toast(t('buys.done', { n: r.n }))
  }
  popup(t('buys.sheet'), () => {
    const list = groups(), all = list.reduce((s, g) => s == null || total(g) == null ? null : s + total(g), 0)
    if (!list.length) return h('div', { class: 'none' }, t('buys.none'))
    return [list.map((g) => {
      const cur = g.v.cur, f = cur !== M.base, people = g.list.filter((k) => k.line_id && g.v.send === 'direct').length
      return h('section', { class: 'sect' }, h('div', { class: 'secthead' }, h('h2', {}, g.v.name), h('div', { class: 'line end' },
        f ? [h('span', { class: 'unit' }, `${per(cur)} ${cur} =`, input(rates[g.id] ?? rateTyped(cur), (v) => { rates[g.id] = v; draw() }, { class: 'money', inputmode: 'decimal', 'data-k': 'br' + g.id, 'aria-label': `${g.v.name} ${t('fx.rate')}` }), h('em', {}, unitOf(M.base))), rates[g.id] == null ? badge(`${t('fx.today')} · ${M.fx.day || '-'}`) : btn(t('fx.use_today'), () => { delete rates[g.id]; draw() })] : null,
        workBtn('sheet' + g.id, [svg('download', 13), t('buys.save_sheet')], () => sheet(g), 'green'), workBtn('sheet' + g.id, t('buys.copy'), () => copy(g)))),
      plainTable([t('stock.goods'), t('pool.offer_no'), t('sell.qty'), t('pool.price'), t('buys.local'), f ? cur : null, t('buys.intl'), M.base].filter(Boolean), g.list.map((k) => [h('td', { class: 'wide' }, h('b', {}, k.name), sub(optionName(k.option))), k.offer_no || '-', num(comma(k.qty)), num(money(k.price, cur)), num(k.local ? money(k.local * k.qty, cur) : '-'), f ? num(money(k.foreign, cur)) : null, num(k.intl ? money(k.intl * k.qty) : '-'), num(money(line(g, k)))].filter((c) => c != null))),
      h('div', { class: 'sum end' }, f ? h('span', {}, `${t('buys.sum_of', { cur })} `, h('b', {}, money(g.list.reduce((s, k) => s + k.foreign, 0), cur))) : null, h('span', {}, `${t('buys.sum_of', { cur: M.base })} `, h('b', {}, money(total(g))))),
      people ? hint(t('buys.people', { n: people })) : null)
    }), h('div', { class: 'grand' }, t('buys.all') + ' ', h('b', {}, money(all)))]
  }, { w: 920, needs: ['buys'], foot: () => [workBtn('sell.buy_done', t('buys.mark', { n: groups().reduce((s, g) => s + g.list.length, 0) }), done, 'accent'), btn(t('common.close'), () => closePop())] })
}

SCREENS.orders = (() => {
  async function buy(rows, clear) {
    const list = rows.filter((o) => o.state === 'buy').map((o) => o.id)
    if (!list.length) return toast(t('buys.none_picked'), 'info')
    if (!L.buys) await load(['orders', 'buys'])
    const ids = L.buys.filter((k) => k.state === 'buy' && list.includes(k.line_id)).map((k) => k.id)
    ids.length ? buyPop(ids, clear) : toast(t('buys.none_picked'), 'info')
  }
  async function ways(rows, clear, v) {
    const list = rows.filter((o) => ['buy', 'ship'].includes(o.state))
    if (!list.length) { toast(t(rows.length ? 'orders.way_late' : 'grid.pick_first'), 'info'); return draw() }
    if (await send('sell.way_set', { ids: idsOf(list), way_id: v })) { clear(); toast(t('orders.way_changed', { n: list.length })); draw() }
  }
  async function done(rows, clear) {
    const r = await send('sell.done', { ids: idsOf(rows.filter((o) => o.state === 'moving')) })
    if (r) { clear(); draw(); toast(r.n ? t('orders.marked_done', { n: r.n }) : t('orders.none_moving'), r.n ? 'ok' : 'info') }
  }
  const spec = () => ({
    rows: L.orders, dates: [['at', t('orders.at')]],
    /** Older orders are not read until someone asks for them. */
    reach: (a) => { const first = UI.since || shift(-91); if (a.from && a.from < first) { UI.since = a.from; load() } },
    picks: [{ k: 'ch', name: t('sell.all_channels'), opts: shopOpts(), test: (r, v) => r.channel_id === v }, { k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => r.supplier_id === v }, { k: 'way', name: t('orders.all_ways'), opts: wayOpts(), test: (r, v) => r.way_id === v }],
    sorts: [['at', t('orders.at'), (r) => r.at], ['total', t('orders.amount'), (r) => r.amount], ['net', t('sell.net'), (r) => r.net ?? -Infinity]],
    flags: [{ k: 'track', name: t('orders.has_track'), opts: [['y', t('common.yes')], ['n', t('common.no')]], test: (r, v) => !!r.track === (v === 'y') }, { k: 'wait', name: t('orders.sent'), opts: [['y', t('orders.not_yet')], ['n', t('orders.already')]], test: (r, v) => r.state !== 'cancel' && NOT_SENT.includes(r.state) === (v === 'y') }],
    find: [['no', t('orders.no'), (r) => r.no], ['name', t('orders.goods_name'), goodsOf], ['track', t('ship.track'), (r) => r.track], ['buyer', t('buyers.no'), (r) => r.buyer_no]],
    steps: { list: ORDER_STEPS.map((k) => [k, t('orders.state.' + k)]), of: (r) => r.state },
    empty: [t('orders.empty'), ' ', btn(t('orders.collect'), collectPop)],
    tools: (rows, clear) => [btn(t('buys.buy'), need(rows, () => buy(rows, clear)), 'accent'), btn(nameOf('invoices'), () => open('invoices')), btn(t('orders.mark_done'), need(rows, () => done(rows, clear))),
      select('', [['', t('orders.change_way')], ...wayOpts()], (v) => ways(rows, clear, v), { 'aria-label': t('orders.change_way') })],
    right: [btn(t('orders.collect'), collectPop)],
    sheet: [nameOf('orders'), [[t('orders.at'), (r) => r.at], [t('sell.channel'), (r) => shopName(r.channel_id)], [t('orders.no'), (r) => r.no], [t('pool.name'), goodsOf], [t('pool.option'), (r) => r.option || r.given_option], [t('sell.qty'), (r) => r.qty], [`${t('orders.amount')} (${M.base})`, (r) => r.amount], [`${t('pool.cost')} (${M.base})`, (r) => r.cost], [`${t('sell.fee')} (${M.base})`, (r) => r.fee], [`${t('sell.net')} (${M.base})`, (r) => r.net], [t('sell.way'), (r) => r.way_id ? wayName(r.way_id) : ''], [t('orders.step'), (r) => t('orders.state.' + r.state)], [t('ship.carrier'), (r) => carrierName(r.carrier)], [t('ship.track'), (r) => r.track]]],
    sums: (rows) => [[t('orders.amount'), money(rows.reduce((s, o) => s + (o.state === 'cancel' ? 0 : o.amount), 0))], [t('sell.net'), money(rows.reduce((s, o) => s + (o.state === 'cancel' ? 0 : o.net ?? 0), 0))]],
    tone: (r) => r.state === 'cancel' ? 'gone' : '',
    cols: [
      { h: [t('orders.at'), t('orders.time')], cell: (r) => [r.at.slice(0, 10), sub(r.at.slice(11))] },
      { h: [t('sell.channel'), t('orders.no')], cell: (r) => [h('b', {}, shopName(r.channel_id)), h('div', {}, link(r.no, () => orderPop(r.id)))] },
      { h: [t('pool.name'), t('pool.option')], cls: 'wide', cell: (r) => r.state !== 'link' ? [h('div', { class: 'b' }, goodsOf(r)), sub(r.option || r.given_option || optionName(''))] : [h('div', { class: 'hot' }, t('orders.no_product')), sub([r.given, r.given_option].filter(Boolean).join(' · ')), h('div', { class: 'mt2' }, btn(t('orders.link'), () => linkPop(r)))] },
      { h: [t('orders.buyer'), t('orders.place')], cell: (r) => [r.buyer_id ? link(r.who || '-', () => buyerPop(r.buyer_id)) : r.who || '-', sub(r.area || '-', r.far ? ` · ${t('orders.far')}` : '')] },
      { h: [t('sell.qty'), t('pool.here')], cls: 'r', cell: (r) => [comma(r.qty), sub(r.stock == null ? '-' : comma(r.stock))] },
      { h: [t('orders.amount'), t('pool.cost')], cls: 'r', cell: (r) => [money(r.amount), sub(money(r.cost))] },
      { h: [t('sell.gross'), t('sell.fee'), t('sell.net')], cls: 'r', cell: (r) => r.net == null || r.state === 'cancel' ? '-' : [h('div', {}, money(r.amount - r.cost)), h('div', { class: 'fee' }, money(r.fee)), h('div', { class: 'net' }, money(r.net))] },
      { h: t('sell.way'), cell: (r) => ['buy', 'ship'].includes(r.state) ? select(r.way_id ?? '', [...r.way_id ? [] : [['', '-']], ...wayOpts()], (v) => sendRow(r.id, 'sell.way_set', { ids: [r.id], way_id: v }), { 'aria-label': `${r.no} ${t('sell.way')}` }) : r.way_id ? wayName(r.way_id) : '-' },
      { h: t('orders.step'), cls: 'c', cell: (r) => [orderBadge(r.state), r.detail ? h('div', { class: 'sub danger' }, said(r.detail) ?? r.detail) : null] },
      { h: [t('ship.carrier'), t('ship.track')], cell: (r) => r.track ? [carrierName(r.carrier), sub(r.track)] : '-' },
    ],
  })
  return { needs: ['orders'], view: () => grid('orders', spec()), preset: gridPreset('orders') }
})()

SCREENS.buys = (() => {
  const FLOW = ['buy', 'bought', 'in']
  function trackPop(k) {
    const n = { carrier: supplier(k.supplier_id)?.cur === M.base ? M.carriers[0] ?? '' : '', track: '' }
    const go = async () => { if (!n.track.trim()) return toast(t('error.need_track'), 'info'); if (await send('sell.track', { id: k.id, carrier: n.carrier, track: n.track.trim() })) { closePop(); toast(t('buys.to_invoices')) } }
    popup(t('buys.supplier_track'), () => formTable([[[t('ship.carrier'), carrierInput(n, 'carrier')]], [[t('ship.track'), input(n.track, (v) => { n.track = v }, { 'data-k': 'btrack', 'aria-label': t('ship.track'), onkeydown: (e) => e.key === 'Enter' && go() }), true]]]),
      { w: 480, foot: () => [workBtn('sell.track', t('common.save'), go, 'accent'), btn(t('common.close'), () => closePop())] })
  }
  async function stockIn(rows, clear) {
    const r = await send('sell.stock_in', { ids: idsOf(rows) })
    if (r) { clear?.(); draw(); toast(r.n ? t('buys.stocked', { n: r.n }) : t('buys.none_stock'), r.n ? 'ok' : 'info') }
  }
  const spec = () => ({
    rows: L.buys, dates: [['day', t('buys.day')]],
    picks: [{ k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => r.supplier_id === v }, { k: 'cur', name: t('collect.all_currencies'), opts: [...new Set(M.suppliers.map((v) => v.cur))].map((c) => [c, c]), test: (r, v) => r.cur === v }],
    sorts: [['no', t('buys.no'), (r) => r.no], ['base', t('buys.total'), (r) => r.base]],
    flags: [{ k: 'to', name: t('buys.to'), opts: [['o', t('orders.buyer')], ['w', t('buys.here')]], test: (r, v) => !!r.line_id === (v === 'o') }],
    find: [['no', t('buys.no'), (r) => r.no], ['goods', t('pool.name'), (r) => r.name], ['order', t('orders.no'), (r) => r.order_no]],
    steps: { list: FLOW.map((k) => [k, t('buys.state.' + k)]), of: (r) => r.state },
    empty: t('buys.empty'),
    tools: (rows, clear) => [btn(t('buys.picked'), need(rows, () => { const list = rows.filter((k) => k.state === 'buy'); list.length ? buyPop(idsOf(list), clear) : toast(t('buys.none_picked'), 'info') }), 'accent'), btn(t('buys.stock_in'), need(rows, () => stockIn(rows, clear))),
      btn(t('buys.drop'), need(rows, async () => { const list = rows.filter((k) => k.state === 'buy' && !k.line_id); if (!list.length) return toast(t('buys.none_drop'), 'info'); if (await send('sell.buy_drop', { ids: idsOf(list) })) { clear(); draw() } }))],
    right: [btn(t('stock.buy'), () => open('stock', { step: 'low' }))],
    sheet: [nameOf('buys'), [[t('buys.no'), (r) => r.no], [t('buys.day'), (r) => r.at], [t('pool.supplier'), (r) => supplierName(r.supplier_id)], [t('pool.offer_no'), (r) => r.offer_no], [t('pool.name'), (r) => r.name], [t('pool.option'), (r) => optionName(r.option)], [t('sell.qty'), (r) => r.qty], [t('pool.currency'), (r) => r.cur], [t('pool.price'), (r) => r.price], [t('buys.foreign'), (r) => r.foreign], [t('fx.rate'), (r) => r.rate], [`${t('buys.total')} (${M.base})`, (r) => r.base], [t('orders.no'), (r) => r.order_no], [t('grid.state'), (r) => t('buys.state.' + r.state)]]],
    sums: (rows) => { const m = {}; rows.forEach((k) => { if (k.cur && k.cur !== M.base) m[k.cur] = (m[k.cur] ?? 0) + (k.foreign ?? 0) }); return [...Object.entries(m).map(([c, v]) => [t('buys.sum_of', { cur: c }), money(v, c)]), [t('buys.sum_of', { cur: M.base }), money(rows.reduce((s, k) => s + (k.base ?? 0), 0))]] },
    cols: [
      { h: [t('buys.no'), t('buys.day')], cell: (r) => [r.no, sub(r.at ?? t('buys.not_yet'))] },
      { h: [t('pool.supplier'), t('pool.offer_no')], cls: 'some', cell: (r) => [supplierName(r.supplier_id), sub(r.offer_no || '-')] },
      { h: [t('pool.name'), t('pool.option')], cls: 'wide', cell: (r) => [h('div', { class: 'b' }, r.name), sub(optionName(r.option))] },
      { h: t('sell.qty'), cls: 'r', cell: (r) => comma(r.qty) },
      { h: [t('pool.price'), t('pool.local')], cls: 'r', cell: (r) => [money(r.price, r.cur), sub(r.local ? money(r.local, r.cur) : '-')] },
      { h: t('buys.foreign'), cls: 'r', cell: (r) => r.cur === M.base ? '-' : h('b', {}, money(r.foreign, r.cur)) },
      { h: [t('fx.rate'), t('fx.day')], cls: 'r', cell: (r) => r.cur === M.base ? '-' : [r.rate == null ? '-' : rateNum(r.rate * per(r.cur)), sub(r.state === 'buy' ? `${t('fx.today')} ${M.fx.day.slice(5)}` : t('buys.fixed', { day: (r.at ?? '').slice(5, 10) }))] },
      { h: [t('buys.total'), t('pool.with_fees')], cls: 'r', cell: (r) => h('b', { class: 'net' }, money(r.base)) },
      { h: [t('buys.to'), t('orders.no')], cell: (r) => r.line_id ? [t('orders.buyer'), h('div', {}, link(r.order_no, () => orderPop(r.line_id)))] : t('buys.here') },
      { h: t('grid.work'), cls: 'c', cell: (r) => r.state === 'buy' ? btn(t('buys.buy'), () => buyPop([r.id])) : r.state === 'bought' ? r.line_id ? btn(t('buys.put_track'), () => trackPop(r)) : workBtn('sell.stock_in', t('buys.stock_in'), () => stockIn([r])) : badge(t('buys.state.in')) },
    ],
  })
  return { needs: ['buys'], view: () => grid('buys', spec()), preset: gridPreset('buys') }
})()
