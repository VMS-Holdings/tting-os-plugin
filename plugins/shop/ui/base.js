// Basics: the shops, the currency and its rates, how a price is made, what runs by itself, and how long contacts stay.
const CHANNELS = ['shopify', 'naver', 'coupang', 'sheet']
const SCOPES = 'write_products, write_publications, write_inventory, read_orders, read_customers, write_merchant_managed_fulfillment_orders'

SCREENS.channels = (() => {
  function edit(c) {
    const n = { kind: c?.kind ?? 'shopify', name: c?.name ?? '', seller: c?.seller ?? '', currency: c?.currency ?? M.base, fee: c ? String(c.fee) : '', v: { store: c?.config.store ?? '', client_id: c?.config.client_id ?? '', client_secret: '' }, unpaid: !!c?.config.unpaid, ok: null }
    const args = () => ({ id: c?.id, kind: n.kind, name: n.name.trim(), seller: n.seller.trim(), currency: n.currency, ...(n.fee.trim() ? { fee: parse(n.fee) } : {}), values: { ...(n.kind === 'shopify' ? Object.fromEntries(Object.entries(n.v).map(([k, v]) => [k, v.trim()]).filter((x) => x[1])) : {}), unpaid: n.unpaid } })
    const lacks = () => n.kind === 'shopify' && (!n.v.store.trim() || !n.v.client_id.trim() || !(c || n.v.client_secret.trim()))
    async function test() {
      if (lacks()) return toast(t('error.need_values'), 'info')
      const r = await send('base.channel_check', args())
      if (r && !r.running) { n.ok = r; draw() }
    }
    async function save() {
      if (lacks()) return toast(t('error.need_values'), 'info')
      const r = await send('base.channel_save', args())
      if (!r) return
      closePop()
      if (r.running) return
      toast(r.missing ? t('channels.missing', { list: r.missing }) : t('common.saved'), r.missing ? 'info' : 'ok')
    }
    async function remove() { if (await confirmAsk(t('channels.remove_ask', { name: c.name }), t('channels.remove_text'), t('channels.remove'), true) && await send('base.channel_remove', { id: c.id })) { closePop(); toast(t('common.removed')) } }
    const field = (k, type) => [[t('channels.field.' + k), input(n.v[k], (v) => { n.v[k] = v; n.ok = null }, { type, class: 'long', autocomplete: 'off', spellcheck: 'false', 'data-k': 'ch-' + k, 'aria-label': t('channels.field.' + k), placeholder: c && type === 'password' ? t('inlets.kept') : k === 'store' ? 'example.myshopify.com' : '' }), true]]
    popup(c ? `${t('sell.channel')} · ${c.name}` : t('channels.add'), () => {
      const api = n.kind === 'shopify'
      return [formTable([
        [[t('sell.channel'), c ? t('channel.' + n.kind) : h('div', { class: 'kinds' }, CHANNELS.map((k) => h('button', { type: 'button', class: n.kind === k ? 'on' : '', 'aria-pressed': String(n.kind === k), onclick: () => { n.kind = k; n.ok = null; draw() } }, h('b', {}, t('channel.' + k)), sub(t('sell.ways.' + (k === 'shopify' ? 'api' : 'file'))))))]],
        ...(api ? [field('store', 'text'), field('client_id', 'text'), field('client_secret', 'password')] : []),
        api ? [[t('inlets.check'), [workBtn('base.channel_check', t('inlets.check'), test), n.ok ? [badge(t('inlets.connected'), 'okay'), `${n.ok.name} · ${n.ok.currency}`] : null, n.ok?.missing?.length ? h('div', { class: 'danger' }, t('channels.missing', { list: n.ok.missing.join(', ') })) : null]]] : null,
        [[t('channels.name'), input(n.name, (v) => { n.name = v }, { 'data-k': 'ch-name', 'aria-label': t('channels.name'), placeholder: n.ok?.name ?? t('channel.' + n.kind) })]],
        api ? null : [[t('channels.seller'), input(n.seller, (v) => { n.seller = v }, { 'data-k': 'ch-seller', 'aria-label': t('channels.seller') })]],
        n.kind === 'sheet' ? [[t('pool.currency'), select(n.currency, M.currencies.map((x) => [x, `${x} · ${curName(x)}`]), (v) => { n.currency = v }, { 'aria-label': t('pool.currency') })]] : null,
        [[t('sell.fee'), [unit(input(n.fee, (v) => { n.fee = v }, { class: 'money short', inputmode: 'decimal', 'data-k': 'ch-fee', 'aria-label': t('sell.fee'), placeholder: { shopify: '3', naver: '6', coupang: '11', sheet: '0' }[n.kind] }), '%'), hint(t('channels.fee_hint'))]]],
        [[t('channels.unpaid'), check(n.unpaid, (v) => { n.unpaid = v }, t('channels.unpaid_text'))]],
      ]), api ? c ? null : [h('h3', { class: 'mt12' }, t('channels.how')), steps([
        [t('channels.steps.create'), ' ', link(t('channels.steps.open'), () => openUrl('https://dev.shopify.com/dashboard'))],
        [t('channels.steps.scopes'), ' ', btn(t('common.copy'), () => copyText(SCOPES)), h('div', {}, h('code', {}, SCOPES))],
        t('channels.steps.install'), t('channels.steps.data'), t('channels.steps.keys')])] : hint(t('channels.file_hint'))]
    }, { w: 680, foot: () => [workBtn('base.channel_save', t('common.save'), save, 'accent'), c ? btn(t('channels.remove'), remove, 'danger') : null, btn(t('common.close'), () => closePop())] })
  }
  const state = (r) => r.error ? [badge(t('channels.broken'), 'danger'), h('div', { class: 'sub danger' }, said(r.error) ?? r.error)] : r.detail ? [badge(t('channels.lacks'), 'warn'), sub(r.detail)] : r.way === 'api' ? badge(t('inlets.connected'), 'okay') : badge(t('sell.ways.file'))
  const spec = () => ({
    rows: shops(), empty: [t('channels.empty'), ' ', btn(t('channels.add'), () => edit())], right: [btn([svg('plus', 13), t('channels.add')], () => edit())],
    cols: [
      { h: [t('sell.channel'), t('channels.seller')], cls: 'wide', cell: (r) => [link(r.name, () => edit(r), { class: 'link b' }), sub(r.config.store || r.seller || t('channel.' + r.kind))] },
      { h: t('sell.how'), cell: (r) => t('sell.ways.' + r.way) }, { h: t('pool.currency'), cls: 'c', cell: (r) => r.currency }, { h: t('sell.fee'), cls: 'r', cell: (r) => r.fee + '%' },
      { h: t('channels.goods'), cls: 'r', cell: (r) => link(comma(r.goods), () => open('listings', { ch: r.id })) }, { h: t('orders.last'), cell: (r) => r.last_at ?? '-' }, { h: t('channels.state'), cls: 'some', cell: state },
      { h: t('common.use'), cls: 'c', cell: (r) => sw(r.on, () => send('base.channel_on', { id: r.id, on: !r.on }), t('common.use_of', { name: r.name })) }, { h: t('grid.work'), cls: 'c', cell: (r) => btn(t('common.edit'), () => edit(r)) },
    ],
  })
  return { needs: [], view: () => grid('channels', spec()) }
})()

SCREENS.fx = (() => {
  const curs = () => Object.keys(M.fx.use)
  const S = () => { const s = st('fx'); s.cur = s.cur && s.cur !== M.base ? s.cur : firstCur() ?? curs()[0]; if (s.a == null) { s.a = '100'; s.b = toBase(s) } return s }
  const toBase = (s) => { const r = rateOf(s.cur); return r == null ? '' : typed(parse(s.a) * r, M.base) || '0' }
  async function read() { const r = await send('base.fx_read'); if (r) { const s = S(); s.b = toBase(s); toast(t('fx.done')); draw() } }
  async function setBase(cur) {
    const r = await send('base.base_set', { currency: cur })
    delete ST.fx
    if (r) r.error ? toast(said(r.error) ?? r.error, 'error') : toast(t('common.saved'))
    draw()
  }
  function view() {
    const s = S(), bad = M.jobs.find((j) => j.id === 'base.fx')?.error, list = curs(), users = (c) => M.suppliers.filter((v) => v.cur === c).length
    return [
      formTable([[[t('fx.country'), M.country ? new Intl.DisplayNames(lang, { type: 'region' }).of(M.country) : t('fx.no_country')], [t('fx.base'), M.base_locked ? [h('b', {}, M.base), sub(curName(M.base)), hint(t('fx.locked'))] : select(M.base, M.currencies.map((c) => [c, `${c} · ${curName(c)}`]), setBase, { 'aria-label': t('fx.base') })]],
        [[t('fx.read_at'), [M.fx.at ?? '-', workBtn('base.fx_read', t('fx.read'), read), bad ? h('div', { class: 'sub danger' }, said(bad) ?? bad) : null]], [t('fx.source'), [link(M.fx.source ?? 'Frankfurter', () => openUrl(M.fx.source === 'ExchangeRate-API' ? 'https://www.exchangerate-api.com/' : 'https://frankfurter.dev/')), M.fx.day ? hint(t('fx.source_hint', { day: M.fx.day })) : null]]]]),
      section(t('fx.today'), null, plainTable([t('pool.currency'), t('fx.unit'), `${t('fx.rate')} (${M.base})`, t('fx.move'), t('fx.users'), t('fx.show')], list.map((c) => [[h('b', {}, c), sub(curName(c))], num(per(c)), num(h('b', {}, rateOf(c) == null ? '-' : rateNum(rateOf(c) * per(c)))), num(fxMove(c)), num(users(c) || '-'), h('td', { class: 'c' }, sw(M.fx.use[c], () => send('base.fx_use', { currency: c, on: !M.fx.use[c] }), t('common.use_of', { name: c })))]))),
      section(t('fx.calc'), null, formTable([[[t('fx.amount'), [select(s.cur, list.map((c) => [c, c]), (v) => { s.cur = v; s.b = toBase(s); draw() }, { 'aria-label': t('pool.currency') }), input(s.a, (v) => { s.a = v; s.b = toBase(s); draw() }, { class: 'money', inputmode: 'decimal', 'data-k': 'fxa', 'aria-label': s.cur }), svg('arrow-left-right', 13),
        unit(input(s.b, (v) => { s.b = v; const r = rateOf(s.cur); s.a = r ? typed(parse(v) / r, s.cur) || '0' : s.a; draw() }, { class: 'money', inputmode: 'decimal', 'data-k': 'fxb', 'aria-label': M.base }), unitOf(M.base)), hint(rateText(s.cur))]]]])),
      section(t('fx.log'), null, plainTable([t('fx.day'), ...list.filter((c) => M.fx.use[c]).map((c) => `${per(c)} ${c}`)], M.fx.days.map((d) => [d.day, ...list.filter((c) => M.fx.use[c]).map((c) => num(d.rates[c] == null ? '-' : rateNum(d.rates[c] * per(c))))]))),
    ]
  }
  return { needs: [], view }
})()

SCREENS.pricing = (() => {
  const units = () => { const list = WHOLE.includes(M.base) ? [1, 10, 100, 1000] : [0.01, 0.05, 0.1, 0.5, 1, 5]; return [...new Set([...list, M.price.unit])].sort((a, b) => a - b) }
  /** What is typed counts right away in the table, and is kept when the field is left. */
  const now = () => { const s = st('pricing'); return { times: s.times == null ? M.price.times : Math.max(0, parse(s.times)), floor: s.floor == null ? M.price.floor : Math.max(0, parse(s.floor)), unit: M.price.unit } }
  async function keep(set = {}) { if (await send('base.price_set', { ...now(), ...set })) { ST.pricing = {}; toast(t('common.saved')); draw() } }
  const field = (k, text) => unit(h('input', { value: st('pricing')[k] ?? M.price[k], class: 'money short', inputmode: 'decimal', 'data-k': 'pr' + k, 'aria-label': t('price.' + k), oninput: (e) => { st('pricing')[k] = e.target.value; draw() }, onblur: () => { if (!HOLD.draw && st('pricing')[k] != null && now()[k] !== M.price[k]) keep() }, onkeydown: (e) => e.key === 'Enter' && e.target.blur() }), text)
  function view() {
    const p = now(), list = shops(), rows = L.products.filter((x) => x.cost != null).slice(0, 6)
    return [formTable([[[t('price.times'), field('times', t('price.times_unit'))], [t('price.floor'), field('floor', unitOf(M.base))]], [[t('price.unit'), select(M.price.unit, units().map((n) => [n, money(n)]), (v) => keep({ unit: Number(v) }), { 'aria-label': t('price.unit') })], [t('sell.fee'), list.length ? list.map((c) => `${c.name} ${c.fee}%`).join(' · ') : '-']]]),
      section(t('price.try'), null, plainTable([t('sell.goods'), t('pool.price'), t('pool.cost'), ...list.map((c) => c.name)], rows.map((x) => { const o = offerOf(x); return [h('td', { class: 'wide' }, x.name), num(money(o.price, supplier(o.supplier_id)?.cur)), num(money(x.cost)), ...list.map((c) => { const v = calc.priceFor(x.cost, p, c.fee); return num(h('b', {}, money(v)), sub(`${t('sell.net')} ${money(calc.margin(v, x.cost, c.fee))}`)) })] }))),
      hint(t('price.hint'))]
  }
  return { needs: ['products'], view }
})()

const jobWhen = (j) => { const [kind, v] = j.when.split(' '); return kind === 'every' ? t('auto.when.every', { n: Number(v) }) : kind === 'at' ? t('auto.when.at', { time: v }) : t('auto.when.' + kind) }
/** What a job did the last time, or why it could not. */
function jobResult(j) {
  if (j.busy) return [h('span', { class: 'spin', 'aria-hidden': 'true' }), ' ', t('auto.busy')]
  if (j.error) return h('span', { class: 'danger' }, said(j.error) ?? j.error)
  if (!j.last_at) return '-'
  return j.id === 'base.fx' ? t('auto.read') : j.result?.n ? t('auto.did', { n: j.result.n }) : t('auto.nothing')
}
SCREENS.auto = (() => {
  async function run(rows, clear) {
    const r = await send('base.job_run', { ids: idsOf(rows) })
    if (!r) return
    clear()
    draw()
    if (!r.running) r.error ? toast(said(r.error) ?? r.error, 'error') : toast(t('auto.ran', { n: r.n }))
  }
  const spec = () => ({
    rows: M.jobs, picks: [{ k: 'part', name: t('auto.all'), opts: MENU.map(([p]) => [p, t('part.' + p)]), test: (r, v) => r.part === v }],
    sorts: [['no', t('auto.order'), (r) => M.jobs.indexOf(r)], ['last', t('auto.last'), (r) => r.last_at ?? '']], desc: false,
    tools: (rows, clear) => [workBtn('base.job_run', t('auto.run'), need(rows, () => run(rows, clear)), 'accent')],
    cols: [
      { h: t('auto.part'), cell: (r) => t('part.' + r.part) }, { h: t('auto.work'), cls: 'wide', cell: (r) => [h('b', {}, t('auto.name.' + r.id)), has('auto.about.' + r.id) ? sub(t('auto.about.' + r.id)) : null] }, { h: t('auto.when.title'), cell: jobWhen },
      { h: t('auto.last'), cell: (r) => r.last_at ?? '-' }, { h: t('auto.result'), cls: 'some', cell: jobResult }, { h: t('common.use'), cls: 'c', cell: (r) => sw(r.on, () => send('base.job_on', { id: r.id, on: !r.on }), t('common.use_of', { name: t('auto.name.' + r.id) })) },
    ],
  })
  return { needs: [], view: () => grid('auto', spec()), preset: gridPreset('auto') }
})()

SCREENS.keep = (() => {
  /** Buyers whose contacts a supplier was given this month, by its purchase orders. */
  const given = (v) => new Set(L.buys.filter((k) => k.supplier_id === v && k.line_id && k.state !== 'buy' && (k.at ?? '').startsWith(M.today.slice(0, 7))).map((k) => X.orders.get(k.line_id)?.buyer_id ?? k.order_no)).size
  return {
    needs: ['orders', 'buys'],
    view: () => [formTable([[[t('keep.years'), [select(M.keep.years, [...new Set([1, 3, 5, M.keep.years])].sort((a, b) => a - b).map((n) => [n, t('keep.after', { n })]), async (v) => { if (await send('base.keep_set', { years: Number(v) })) toast(t('common.saved')) }, { 'aria-label': t('keep.years') }), hint(t('keep.years_hint'))]]], [[t('keep.where'), t('keep.here')]], [[t('keep.ai'), t('keep.ai_text')]]]),
      section(t('keep.given'), null, plainTable([t('pool.supplier'), t('keep.given_n')], M.suppliers.filter((v) => v.send === 'direct').map((v) => [v.name, num(comma(given(v.id)))])))],
  }
})()
