// Selling: what is in each shop, and putting products there.
const LSTATE = { on: '', halt: 'warn', off: 'danger', check: 'danger', wait: 'warn' }
/** Says what happened to products or prices sent to shops. Shops without an API wait for a file. */
function tellSent(r, done) {
  if (!r || r.running) return
  if (r.failed) return toast(`${t('sell.failed', { n: r.failed })} ${said(r.error) ?? ''}`.trim(), 'error')
  toast([r.sent && t(done, { n: r.sent }), r.file && t('sell.by_file', { n: r.file })].filter(Boolean).join(' ') || t('sell.nothing'), r.sent || r.file ? 'ok' : 'info')
}

/** Puts products in shops: which shop, at what price. */
function listPop(ids, clear) {
  const list = ids.map(product).filter(Boolean), on = shops().filter((c) => c.on)
  const rows = list.flatMap((p) => on.filter((c) => !p.listed.includes(c.id)).map((c) => ({ p: p.id, ch: c.id, on: true, price: p.cost == null ? '' : typed(calc.priceFor(p.cost, M.price, c.fee), M.base) })))
  if (on.length && !rows.length) return toast(t('sell.all_listed'), 'info')
  const ask = () => list.map((p) => product(p.id)).filter((p) => p && p.img !== 'ok')
  async function go() {
    const items = rows.filter((r) => r.on && product(r.p)?.img === 'ok').map((r) => ({ product_id: r.p, channel_id: r.ch, price: parse(r.price) }))
    if (!items.length) return toast(t('sell.pick_shop'), 'info')
    if (items.some((x) => !(x.price > 0))) return toast(t('error.need_sell'), 'info')
    const r = await send('sell.list_add', { items })
    if (!r) return
    clear?.()
    open('listings')
    tellSent(r, 'sell.listed')
  }
  popup(t('sell.list'), () => {
    if (!on.length) return h('div', { class: 'none' }, t('sell.no_shop'), ' ', btn(nameOf('channels'), () => open('channels')))
    const bad = ask()
    return [
      bad.length ? h('div', { class: 'notice' }, h('span', {}, t('sell.image_first', { name: bad[0].name, n: bad.length })), workBtn('pool.image_ok', t('pool.image_ok'), () => send('pool.image_ok', { ids: idsOf(bad) }))) : null,
      plainTable(['', t('sell.goods'), t('sell.channel'), t('pool.cost'), t('sell.price'), t('sell.fee'), t('sell.net'), t('sell.way')], rows.map((r, i) => {
        const p = product(r.p), c = shop(r.ch), price = parse(r.price), net = p.cost == null ? null : calc.margin(price, p.cost, c.fee), ok = p.img === 'ok'
        return [h('input', { type: 'checkbox', checked: r.on && ok, disabled: !ok, 'aria-label': `${p.name} ${c.name}`, onchange: (e) => { r.on = e.target.checked; draw() } }), h('td', { class: 'wide' }, h('b', {}, p.name), sub(p.no)), [c.name, sub(t('sell.ways.' + c.way))], num(money(p.cost)),
          num(input(r.price, (v) => { r.price = v; draw() }, { class: 'money', inputmode: 'decimal', 'data-k': 'lp' + i, 'aria-label': `${p.name} ${c.name} ${t('sell.price')}` })), num(money(price * c.fee / 100)), num(h('b', { class: net != null && net < M.price.floor ? 'danger' : 'net' }, money(net))), p.way_id ? wayName(p.way_id) : t('sell.by_rules')]
      })),
    ]
  }, { w: 900, needs: ['products'], foot: () => [on.length ? workBtn('sell.list_add', t('sell.put'), go, 'accent') : null, btn(t('common.close'), () => closePop())] })
}

/** One button for each shop that takes a file. */
function shopFilePop(title, text, list, save) {
  popup(title, () => [hint(text), plainTable([t('sell.channel'), t('sell.count'), ''], list.map(([c, n]) => [h('b', {}, c.name), num(comma(n)), workBtn('file' + c.id, [svg('download', 13), t('common.save_file')], () => save(c), 'green')]))], { w: 520, foot: () => btn(t('common.close'), () => closePop()) })
}

SCREENS.listings = (() => {
  const p = (r) => product(r.product_id)
  const back = async (method, rows, clear, done) => { const r = await send(method, { ids: idsOf(rows) }); if (r) { clear?.(); draw(); tellSent(r, done) } }
  async function goods(rows) {
    const list = shops().filter((c) => c.way === 'file').map((c) => [c, (rows.length ? rows : L.listings).filter((r) => r.channel_id === c.id && (rows.length || r.in_file || r.state === 'wait')).length]).filter((x) => x[1])
    if (!list.length) return toast(t(shops().some((c) => c.way === 'file') ? 'error.nothing_to_save' : 'sell.no_file_shop'), 'info')
    const save = async (c) => keepFile(await act('file' + c.id, () => call('sell.goods_file', { channel_id: c.id, ids: idsOf(rows.filter((r) => r.channel_id === c.id)) })))
    list.length === 1 ? save(list[0][0]) : shopFilePop(t('sell.goods_file'), t('sell.goods_hint'), list, save)
  }
  function uploaded(rows, clear) {
    const list = rows.filter((r) => shop(r.channel_id)?.way === 'file')
    if (!list.length) return toast(t('sell.only_file'), 'info')
    let no = list.length === 1 ? list[0].no : ''
    const go = async () => { if (await send('sell.uploaded', { ids: idsOf(list), no: list.length === 1 ? no.trim() : '' })) { clear?.(); closePop(); toast(t('sell.uploaded_done', { n: list.length })) } }
    popup(t('sell.uploaded'), () => [hint(t('sell.uploaded_text', { n: list.length })), list.length === 1 ? formTable([[[t('sell.no'), input(no, (v) => { no = v }, { class: 'long', 'aria-label': t('sell.no') })]]]) : null], { w: 480, foot: () => [workBtn('sell.uploaded', t('sell.uploaded'), go, 'accent'), btn(t('common.close'), () => closePop())] })
  }
  async function price(r, v) {
    if (parse(v) === r.price) return draw()
    await sendRow(r.id, 'sell.price_set', { id: r.id, price: parse(v) })
  }
  const rate = (r) => r.price && r.net != null ? r.net / r.price : null
  const spec = () => ({
    rows: L.listings, dates: [['sent_at', t('sell.sent_day')], ['at', t('sell.added_day')]],
    picks: [{ k: 'ch', name: t('sell.all_channels'), opts: shopOpts(), test: (r, v) => r.channel_id === v }, { k: 'cat', name: t('pool.all_categories'), opts: M.cats.map((c) => [c, c]), test: (r, v) => p(r)?.cat === v }, { k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => offerOf(p(r))?.supplier_id === v }],
    sorts: [['sent', t('sell.last_sent'), (r) => r.sent_at ?? r.at], ['sold', t('stock.sold'), (r) => r.sold], ['rate', t('sell.net_rate'), rate]],
    flags: [{ k: 'price', name: t('sell.price'), opts: [['low', t('sell.below')], ['unsent', t('sell.unsent')]], test: (r, v) => v === 'low' ? r.calc != null && r.price < r.calc : r.sent_price !== r.price }],
    find: [['name', t('pool.name'), (r) => p(r)?.name], ['no', t('sell.no'), (r) => r.no], ['p', t('pool.no'), (r) => p(r)?.no]],
    steps: { list: Object.keys(LSTATE).map((k) => [k, t('sell.state.' + k)]), of: (r) => r.state },
    empty: [t('sell.empty'), ' ', btn(t('sell.pick_goods'), () => open('products', { sell: 'n' }))],
    tools: (rows, clear) => [workBtn('sell.price_send', t('sell.price_send'), need(rows, () => back('sell.price_send', rows, clear, 'sell.price_sent')), 'accent'), workBtn('sell.list_send', t('sell.send_again'), need(rows, () => back('sell.list_send', rows, clear, 'sell.listed'))),
      workBtn('sell.halt', t('sell.halt'), need(rows, () => back('sell.halt', rows, clear, 'sell.halted'))), workBtn('sell.resume', t('sell.resume'), need(rows, () => back('sell.resume', rows, clear, 'sell.resumed'))), btn(t('sell.uploaded'), need(rows, () => uploaded(rows, clear)))],
    right: [btn(t('sell.pick_goods'), () => open('products', { sell: 'n' })), btn([svg('download', 13), t('sell.goods_file')], () => goods(L.listings.filter((r) => ST.listings.sel.has(r.id))), 'green')],
    sheet: [nameOf('listings'), [[t('sell.channel'), (r) => shopName(r.channel_id)], [t('sell.no'), (r) => r.no], [t('pool.no'), (r) => p(r)?.no], [t('pool.name'), (r) => p(r)?.name], [`${t('pool.cost')} (${M.base})`, (r) => r.cost], [`${t('sell.price')} (${M.base})`, (r) => r.price], [`${t('sell.calc')} (${M.base})`, (r) => r.calc], [`${t('sell.net')} (${M.base})`, (r) => r.net], [t('stock.sold'), (r) => r.sold], [t('grid.state'), (r) => t('sell.state.' + r.state)], [t('sell.last_sent'), (r) => r.sent_at]]],
    cols: [
      { h: [t('sell.channel'), t('sell.no')], cls: 'some', cell: (r) => [h('b', {}, shopName(r.channel_id)), r.url ? h('div', {}, link(String(r.no).split('/').pop() || t('sell.see'), () => openUrl(r.url))) : sub(r.no || '-')] },
      { h: [t('pool.name'), t('pool.no')], cls: 'wide', cell: (r) => h('div', { class: 'goods' }, thumb(pictureOf(p(r))), h('div', {}, link(p(r)?.name ?? '-', () => open('edit', r.product_id), { class: 'link b' }), sub(p(r)?.no))) },
      { h: [t('pool.cost'), t('pool.price')], cls: 'r', cell: (r) => { const x = offerOf(p(r)); return [money(r.cost), !x || curOf(x) === M.base ? null : sub(money(x.price, curOf(x)))] } },
      { h: [t('sell.price'), t('sell.calc')], cls: 'r', apply: (rows) => btn(t('sell.to_calc'), need(rows, () => send('sell.price_calc', { ids: idsOf(rows) }))),
        cell: (r) => [keepInput(typed(r.price, M.base), (v) => price(r, v), { class: 'money', inputmode: 'decimal', 'data-k': 'price' + r.id, 'aria-label': `${shopName(r.channel_id)} ${p(r)?.name} ${t('sell.price')}` }), h('div', { class: 'sub' + (r.calc != null && r.price < r.calc ? ' hot' : '') }, money(r.calc)), r.state === 'on' && r.sent_price !== r.price ? sub(t('sell.unsent')) : null] },
      { h: [t('sell.gross'), t('sell.fee'), t('sell.net')], cls: 'r', cell: (r) => { const fee = r.price * (shop(r.channel_id)?.fee ?? 0) / 100; return r.cost == null ? '-' : [h('div', {}, money(r.price - r.cost)), h('div', { class: 'fee' }, money(fee)), h('div', { class: 'net' }, `${money(r.net)} (${pct(r.net, r.price)})`)] } },
      { h: t('sell.way'), cell: (r) => select(p(r)?.way_id ?? '', [['', t('sell.by_rules')], ...wayOpts()], (v) => send('sell.product_way', { product_id: r.product_id, way_id: v || null }), { 'aria-label': `${p(r)?.name} ${t('sell.way')}` }) },
      { h: t('stock.sold'), cls: 'r', cell: (r) => comma(r.sold) },
      { h: t('grid.state'), cls: 'c', cell: (r) => [badge(t('sell.state.' + r.state), LSTATE[r.state]), r.in_file ? sub(t('sell.in_file')) : null, r.why ? sub(t('sell.why.' + r.why), r.detail ? colon() + (said(r.detail) ?? r.detail) : '') : null, r.off?.length ? sub(t('sell.off', { names: r.off.map(optionName).join(', ') })) : null,
        r.back ? h('div', { class: 'mt2' }, h('div', { class: 'sub hot' }, t('sell.back')), btn(t('sell.resume'), () => back('sell.resume', [r], null, 'sell.resumed'))) : null, r.state === 'check' ? h('div', { class: 'mt2' }, workBtn('sell.recheck', t('sell.recheck'), () => back('sell.recheck', [r], null, 'sell.rechecked'))) : null] },
      { h: t('sell.last_sent'), cls: 'c', cell: (r) => r.sent_at ? [r.sent_at.slice(5, 10), sub(r.sent_at.slice(11))] : '-' },
    ],
  })
  return { needs: ['listings', 'products'], view: () => grid('listings', spec()), preset: gridPreset('listings') }
})()
