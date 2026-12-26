// The pool: products, stock by SKU, suppliers.
const SKU = { ok: '', low: 'warn', out: 'danger', end: 'danger' }
const skuBadge = (s) => badge(t('pool.sku.' + s), SKU[s])
/** One badge for all of a product's options. */
function stockBadge(p) {
  const n = (s) => p.skus.filter((k) => k.state === s).length, gone = n('out') + n('end')
  if (gone === p.skus.length) return skuBadge(n('end') === gone ? 'end' : 'out')
  return gone ? badge(t('pool.sku.some'), 'warn') : n('low') ? skuBadge('low') : null
}
const hereOf = (p) => p.skus.reduce((s, k) => s + k.stock, 0)
/** What suppliers and shops say in codes of their own. */
const wayRead = (v) => t('suppliers.ways.' + v)

function offersPop(id) {
  let list = product(id).offers.map((x) => x.id)
  const move = (i, d) => { const [x] = list.splice(i, 1); list.splice(i + d, 0, x); draw() }
  async function save() {
    if (!await send('pool.offers_save', { id, offers: list })) return
    closePop()
    toast(t('common.saved'))
  }
  popup(`${t('pool.supplier')} · ${product(id).name}`, () => {
    const p = product(id), offers = list.map((x) => by(p?.offers, x)).filter(Boolean)
    return [hint(t('pool.offers_hint')), plainTable([t('pool.order'), t('pool.supplier'), t('pool.offer_no'), t('pool.price'), t('pool.form.one'), t('pool.moq'), t('pool.stock'), ''], offers.map((x, i) => [i + 1,
      [x.url ? link(supplierName(x.supplier_id), () => openUrl(x.url)) : supplierName(x.supplier_id), x.id === p.offer_id ? [' ', badge(t('pool.now'), 'solid')] : null, x.error ? h('div', { class: 'sub danger' }, said(x.error) ?? x.error) : x.read_at ? sub(t('pool.read_at', { at: x.read_at })) : null], x.no || '-', num(priceLines(x)), num(money(x.cost)), num(comma(x.moq)),
      num(x.state === 'ok' ? stockText(x.stock) : badge(t('pool.sku.' + (x.state === 'ended' ? 'end' : 'out')), 'danger')),
      h('div', { class: 'line nowrap' }, icoBtn('chevron-up', t('common.up'), () => move(i, -1), { disabled: i === 0 }), icoBtn('chevron-down', t('common.down'), () => move(i, 1), { disabled: i === offers.length - 1 }), btn(t('common.drop'), () => { list.splice(i, 1); draw() }, '', { disabled: offers.length === 1 }))]))]
  }, { w: 900, needs: ['products'], foot: () => [workBtn('pool.offers_save', t('common.save'), save, 'accent'), btn(t('common.close'), () => closePop())] })
}

SCREENS.products = (() => {
  async function reread(rows, clear) {
    const r = await send('pool.reread', { ids: idsOf(rows) })
    if (!r || r.running) return
    clear()
    draw()
    if (r.error) toast(said(r.error) ?? t('error.failed'), 'error')
    else toast(r.read ? t('pool.reread_done', { n: r.read, price: r.price, out: r.out }) : t('pool.reread_none'), r.read ? 'ok' : 'info')
  }
  async function remove(rows, clear) {
    if (await confirmAsk(t('pool.remove_ask', { n: rows.length }), t('pool.remove_text'), t('common.remove'), true) && await send('pool.remove', { ids: idsOf(rows) })) { clear(); toast(t('common.removed')); draw() }
  }
  async function write(rows, clear) {
    const r = await send('pool.write_text', { ids: idsOf(rows) })
    if (!r || r.running) return
    clear()
    toast(r.n ? t('pool.wrote', { n: r.n }) : t('pool.form.not_wrote'), r.n ? 'ok' : 'info')
    draw()
  }
  const spec = () => ({
    rows: L.products, dates: [['at', t('pool.added_at')]],
    picks: [{ k: 'cat', name: t('pool.all_categories'), opts: M.cats.map((c) => [c, c]), test: (r, v) => r.cat === v }, { k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => r.offers.some((x) => x.supplier_id === v) }, { k: 'ch', name: t('sell.all_channels'), opts: shopOpts(), test: (r, v) => r.listed.includes(v) }],
    sorts: [['at', t('pool.added_at'), (r) => r.at + r.no], ['name', t('pool.name'), (r) => r.name], ['cost', t('pool.cost'), (r) => r.cost]],
    flags: [{ k: 'img', name: t('pool.image_use'), opts: imgOpts(), test: (r, v) => r.img === v }, { k: 'sell', name: t('pool.on_sale'), opts: [['y', t('pool.listed')], ['n', t('pool.not_listed')]], test: (r, v) => (r.listed.length > 0) === (v === 'y') }],
    find: [['name', t('pool.name'), (r) => r.name], ['no', t('pool.no'), (r) => r.no], ['sku', 'SKU', (r) => r.skus.map((k) => k.code).join(' ')], ['raw', t('pool.raw'), (r) => r.raw]],
    empty: [t('pool.empty'), ' ', btn(nameOf('new'), () => open('new')), ' ', btn(nameOf('finds'), () => open('finds'))],
    tools: (rows, clear) => [btn(t('sell.list'), need(rows, () => listPop(idsOf(rows), clear)), 'accent'), btn(t('pool.image_ok'), need(rows, async () => { if (await send('pool.image_ok', { ids: idsOf(rows) })) { clear(); draw() } })),
      workBtn('pool.reread', t('pool.reread'), need(rows, () => reread(rows, clear))), workBtn('pool.write_text', t('pool.form.write'), need(rows, () => write(rows, clear))), btn(t('common.remove'), need(rows, () => remove(rows, clear)), 'danger')],
    right: [btn(nameOf('new'), () => open('new'))],
    sheet: [nameOf('products'), [[t('pool.no'), (r) => r.no], [t('pool.added_at'), (r) => r.at], [t('pool.name'), (r) => r.name], [t('pool.category'), (r) => r.cat], [t('pool.option'), (r) => r.skus.map((k) => optionName(k.name)).join(' / ')], ['SKU', (r) => r.skus.map((k) => k.code).join(' / ')], [t('pool.here'), hereOf], [t('pool.there'), (r) => offerOf(r)?.stock],
      [t('pool.supplier'), (r) => supplierName(offerOf(r)?.supplier_id)], [t('pool.offer_no'), (r) => offerOf(r)?.no], [t('pool.price'), (r) => offerOf(r)?.price], [t('pool.currency'), (r) => curOf(offerOf(r) ?? {})], [`${t('pool.cost')} (${M.base})`, (r) => r.cost], [t('sell.channel'), (r) => r.listed.map(shopName).join(' / ')]]],
    cols: [
      { h: [t('pool.no'), t('pool.added_at')], cell: (r) => [r.no, sub(r.at.slice(0, 10))] },
      { h: [t('pool.name'), t('pool.raw')], cls: 'wide', cell: (r) => h('div', { class: 'goods' }, thumb(pictureOf(r)), h('div', {}, link(r.name, () => open('edit', r.id), { class: 'link b' }), r.raw && r.raw !== r.name ? sub(r.raw) : null)) },
      { h: [t('pool.option'), 'SKU'], cell: (r) => [r.skus.slice(0, 4).map((k) => h('div', {}, optionName(k.name), ' ', h('span', { class: 'sub' }, k.code))), r.skus.length > 4 ? sub(t('common.and_more', { n: r.skus.length - 4 })) : null] },
      { h: [t('pool.here'), t('pool.there')], cls: 'r', cell: (r) => [comma(hereOf(r)), sub(stockText(offerOf(r)?.stock))] },
      { h: [t('pool.supplier'), t('pool.offer_no')], cls: 'some', cell: (r) => { const x = offerOf(r); return x ? [link(supplierName(x.supplier_id), () => offersPop(r.id)), sub(x.no || '-', r.offers.length > 1 ? ' ' + t('common.and_more', { n: r.offers.length - 1 }) : '')] : '-' } },
      { h: [t('pool.price'), t('fx.by_today')], cls: 'r', cell: (r) => offerOf(r) ? priceLines(offerOf(r)) : '-' },
      { h: t('pool.cost'), cls: 'r', cell: (r) => { const x = offerOf(r), d = x?.was ? x.price - x.was : 0; return [money(r.cost), d ? h('div', { class: 'sub ' + (d > 0 ? 'up' : 'down') }, `${d > 0 ? '▲' : '▼'} ${money(Math.abs(d), curOf(x))}`) : null] } },
      { h: t('pool.listed_in'), cell: (r) => r.listed.length ? r.listed.map((c) => h('div', {}, shopName(c))) : h('span', { class: 'meta' }, t('pool.not_listed')) },
      { h: [t('pool.image'), t('pool.stock')], cls: 'c', cell: (r) => { const s = stockBadge(r); return [h('div', {}, imgBadge(r.img)), s && h('div', { class: 'mt2' }, s)] } },
      { h: t('grid.work'), cls: 'c', cell: (r) => btn(t('common.edit'), () => open('edit', r.id)) },
    ],
  })
  return { needs: ['products'], view: () => grid('products', spec()), preset: gridPreset('products') }
})()

SCREENS.stock = (() => {
  const daysLeft = (k) => k.sold && k.stock ? Math.floor(k.stock / k.sold * 14) : null
  const rows = () => L.products.flatMap((p) => p.skus.map((k) => ({ id: k.id, p, k })))
  async function put(r, v) {
    if (v.trim() === '' || parse(v) === r.k.stock) return draw()
    if (await sendRow(r.id, 'pool.stock_set', { sku_id: r.id, n: parse(v) })) toast(t('stock.set', { name: `${r.p.name} ${r.k.name}`.trim(), n: Math.max(0, parse(v)) }))
  }
  const worth = (r) => r.k.cost == null ? null : r.k.cost * r.k.stock
  const spec = () => ({
    rows: rows(),
    picks: [{ k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => offerOf(r.p)?.supplier_id === v }],
    sorts: [['sold', t('stock.sold'), (r) => r.k.sold], ['n', t('pool.here'), (r) => r.k.stock], ['name', t('pool.name'), (r) => r.p.name]],
    find: [['name', t('pool.name'), (r) => r.p.name], ['sku', 'SKU', (r) => r.k.code]],
    steps: { list: Object.keys(SKU).map((k) => [k, t('pool.sku.' + k)]), of: (r) => r.k.state },
    empty: [t('pool.empty'), ' ', btn(nameOf('new'), () => open('new'))],
    tools: (list, clear) => [btn(t('stock.buy'), need(list, () => stockPop(list, clear)), 'accent')],
    sheet: [nameOf('stock'), [['SKU', (r) => r.k.code], [t('pool.name'), (r) => r.p.name], [t('pool.option'), (r) => optionName(r.k.name)], [t('pool.here'), (r) => r.k.stock], [t('stock.sold'), (r) => r.k.sold], [t('stock.days'), (r) => daysLeft(r.k)], [t('pool.supplier'), (r) => supplierName(offerOf(r.p)?.supplier_id)], [t('pool.there'), (r) => r.k.there], [`${t('pool.cost')} (${M.base})`, (r) => r.k.cost], [`${t('stock.worth')} (${M.base})`, worth], [t('grid.state'), (r) => t('pool.sku.' + r.k.state)]]],
    sums: (list) => [[t('pool.here'), comma(list.reduce((s, r) => s + r.k.stock, 0))], [t('stock.worth'), money(list.reduce((s, r) => s + (worth(r) ?? 0), 0))]],
    cols: [
      { h: 'SKU', cell: (r) => r.k.code }, { h: [t('pool.name'), t('pool.option')], cls: 'wide', cell: (r) => [link(r.p.name, () => open('edit', r.p.id), { class: 'link b' }), sub(optionName(r.k.name))] },
      { h: t('pool.here'), cls: 'r', cell: (r) => keepInput(r.k.stock, (v) => put(r, v), { class: 'money short', inputmode: 'numeric', 'data-k': 'here' + r.id, 'aria-label': `${r.p.name} ${optionName(r.k.name)} ${t('pool.here')}` }) },
      { h: t('stock.sold'), cls: 'r', cell: (r) => comma(r.k.sold) }, { h: t('stock.days'), cls: 'r', cell: (r) => { const d = daysLeft(r.k); return d == null ? '-' : t('common.days', { n: d }) } },
      { h: [t('pool.supplier'), t('pool.there')], cell: (r) => [supplierName(offerOf(r.p)?.supplier_id), sub(stockText(r.k.there))] },
      { h: [t('pool.cost'), t('stock.worth')], cls: 'r', cell: (r) => [money(r.k.cost), sub(money(worth(r)))] },
      { h: t('grid.state'), cls: 'c', cell: (r) => skuBadge(r.k.state) },
    ],
  })
  function stockPop(list, clear) {
    const n = Object.fromEntries(list.map((r) => [r.id, String(Math.max(offerOf(r.p)?.moq ?? 1, r.k.sold * 2))]))
    async function save() {
      const items = list.map((r) => ({ sku_id: r.id, qty: parse(n[r.id]) })).filter((x) => x.qty > 0)
      if (!items.length) return toast(t('error.need_qty'), 'info')
      if (!await send('sell.buy_add', { items })) return
      clear()
      open('buys', { step: 'buy' })
      toast(t('stock.bought', { n: items.length }))
    }
    popup(t('stock.buy'), () => [hint(t('stock.buy_hint', { day: M.fx.day || M.today })), plainTable([t('stock.goods'), t('pool.supplier'), t('pool.price'), t('sell.qty'), t('buys.foreign'), M.base], list.map((r) => {
      const x = offerOf(r.p), q = parse(n[r.id]), cur = curOf(x ?? {}), foreign = x ? (x.price + (x.local ?? 0)) * q : null
      return [[h('b', {}, r.p.name), sub(optionName(r.k.name))], supplierName(x?.supplier_id), num(x ? money(x.price, cur) : '-'), num(input(n[r.id], (v) => { n[r.id] = v; draw() }, { class: 'money short', inputmode: 'numeric', 'aria-label': `${r.p.name} ${optionName(r.k.name)} ${t('sell.qty')}`, 'data-k': 'st' + r.id })), num(cur === M.base || foreign == null ? '-' : money(foreign, cur)), num(h('b', {}, money(r.k.cost == null ? null : r.k.cost * q)))]
    }))], { w: 820, foot: () => [workBtn('sell.buy_add', t('stock.to_buys'), save, 'accent'), btn(t('common.close'), () => closePop())] })
  }
  return { needs: ['products'], view: () => grid('stock', spec()), preset: gridPreset('stock') }
})()

/** Adds a supplier, or changes one. `then` gets its id. */
function supplierPop(v, then) {
  const n = { id: v?.id, name: v?.name ?? '', cur: v?.cur ?? M.base, way: v?.way ?? 'hand', local: typed(v?.local, v?.cur), intl: typed(v?.intl, M.base), send: v?.send ?? 'direct', how: v?.how ?? 'sheet', tel: v?.tel ?? '', key: '' }
  const label = (k) => t('suppliers.' + k)
  const pick = (k, group, list) => select(n[k], list.map((x) => [x, t(`suppliers.${group}.${x}`)]), (x) => { n[k] = x; draw() }, { 'aria-label': label(k) })
  const field = (k, extra) => input(n[k], (x) => { n[k] = x }, { 'aria-label': label(k), 'data-k': 'sup' + k, ...extra })
  async function save() {
    if (!n.name.trim()) return toast(t('error.need_name'), 'info')
    const r = await send('pool.supplier_save', { id: n.id, name: n.name.trim(), cur: n.cur, way: n.way, local: parse(n.local), intl: parse(n.intl), send: n.send, how: n.how, tel: n.tel.trim(), key: n.key.trim() })
    if (!r) return
    closePop()
    toast(t('common.saved'))
    then?.(r.id)
  }
  async function remove() {
    if (!await confirmAsk(t('suppliers.remove_ask', { name: v.name }), t('suppliers.remove_text'), t('common.remove'), true) || !await send('pool.supplier_remove', { id: n.id })) return
    closePop()
    toast(t('common.removed'))
  }
  popup(n.id ? `${t('suppliers.edit')} · ${v.name}` : t('suppliers.add'), () => formTable([
    [[label('name'), field('name', { class: 'long' }), true]],
    [[t('pool.currency'), [select(n.cur, curOpts(), (x) => { n.cur = x; draw() }, { 'aria-label': t('pool.currency') }), n.cur === M.base ? null : hint(rateOf(n.cur) == null ? t('suppliers.rate_later') : rateText(n.cur))], true]],
    [[label('way'), pick('way', 'ways', ['hand', 'page', 'file', 'api'])]],
    n.way === 'api' ? [[t('sources.key'), field('key', { type: 'password', class: 'long', autocomplete: 'off', placeholder: v?.way === 'api' ? t('common.kept') : '' })]] : null,
    [[label('send'), pick('send', 'sends', ['direct', 'ours'])]], [[label('how'), pick('how', 'hows', ['sheet', 'site'])]],
    [[t('pool.local'), unit(field('local', { class: 'money', inputmode: 'decimal' }), unitOf(n.cur))]],
    [[t('pool.intl'), unit(field('intl', { class: 'money', inputmode: 'decimal' }), unitOf(M.base))]],
    [[label('tel'), field('tel')]],
  ]), { foot: () => [workBtn('pool.supplier_save', t('common.save'), save, 'accent'), n.id && !then ? btn(t('common.remove'), remove, 'danger') : null, btn(t('common.close'), () => closePop())] })
}

SCREENS.suppliers = (() => {
  const spec = () => ({
    rows: M.suppliers, picks: [{ k: 'cur', name: t('collect.all_currencies'), opts: [...new Set(M.suppliers.map((v) => v.cur))].map((c) => [c, c]), test: (r, v) => r.cur === v }], sorts: [['no', t('suppliers.no'), (r) => r.no], ['use', t('suppliers.using'), (r) => r.using]], desc: false, find: [['name', t('suppliers.name'), (r) => r.name]],
    empty: [t('suppliers.empty'), ' ', btn(t('suppliers.add'), () => supplierPop())],
    right: [btn(t('suppliers.add'), () => supplierPop())],
    sheet: [nameOf('suppliers'), [[t('suppliers.no'), (r) => r.no], [t('suppliers.name'), (r) => r.name], [t('suppliers.tel'), (r) => r.tel], [t('pool.currency'), (r) => r.cur], [t('pool.local'), (r) => r.local], [`${t('pool.intl')} (${M.base})`, (r) => r.intl], [t('suppliers.way'), (r) => wayRead(r.way)], [t('suppliers.send'), (r) => t('suppliers.sends.' + r.send)], [t('suppliers.how'), (r) => t('suppliers.hows.' + r.how)], [t('suppliers.using'), (r) => r.using]]],
    cols: [{ h: t('suppliers.no'), cell: (r) => r.no }, { h: [t('suppliers.name'), t('suppliers.tel')], cls: 'wide', cell: (r) => [link(r.name, () => supplierPop(r), { class: 'link b' }), sub(r.tel || '-')] }, { h: [t('pool.currency'), t('fx.today')], cell: (r) => [r.cur, r.cur === M.base ? null : sub(rateText(r.cur))] }, { h: [t('pool.local'), t('pool.intl')], cls: 'r', cell: (r) => [r.local ? money(r.local, r.cur) : '-', sub(r.intl ? money(r.intl) : '-')] },
      { h: t('suppliers.way'), cell: (r) => wayRead(r.way) }, { h: t('suppliers.send'), cell: (r) => t('suppliers.sends.' + r.send) }, { h: t('suppliers.how'), cell: (r) => t('suppliers.hows.' + r.how) }, { h: t('suppliers.using'), cls: 'r', cell: (r) => link(comma(r.using), () => open('products', { v: r.id })) }, { h: t('grid.work'), cls: 'c', cell: (r) => btn(t('common.edit'), () => supplierPop(r)) }],
  })
  return { needs: [], view: () => grid('suppliers', spec()) }
})()
