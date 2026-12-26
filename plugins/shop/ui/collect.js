// Collecting: what was found, where to look, and products typed in or read from a page or a file.
const IMG = { ok: '', ask: 'warn', no: 'danger' }
const imgBadge = (k) => badge(t('pool.img.' + k), IMG[k])
const imgOpts = () => Object.keys(IMG).map((k) => [k, t('pool.img.' + k)])
const curOf = (x) => supplier(x.supplier_id)?.cur ?? M.base
/** A foreign price with what it is today in our currency. */
const priceLines = (x) => { const cur = curOf(x), r = rateOf(cur); return [h('div', { class: 'b' }, money(x.price, cur)), cur === M.base ? null : sub(r == null ? '-' : money(x.price * r))] }
const stockText = (n) => n == null ? t('pool.unknown') : comma(n)
/** The shop a price is guessed for before the product is in any. */
const feeShop = () => shops().find((c) => c.on)
const curOpts = () => M.currencies.map((c) => [c, `${c} · ${curName(c)}`])

SCREENS.finds = (() => {
  const FLOW = ['new', 'kept', 'dropped']
  async function put(rows, clear, alone = false) {
    const fresh = rows.filter((r) => r.state === 'new')
    if (!fresh.length) return toast(t('collect.only_new'), 'info')
    const r = await send('collect.find_keep', { ids: idsOf(fresh), alone: alone ? idsOf(fresh) : [] })
    if (!r) return
    clear?.()
    draw()
    toast([r.added && t('collect.added', { n: r.added }), r.joined && t('collect.joined', { n: r.joined })].filter(Boolean).join(' '))
  }
  const change = (method, args, clear) => async () => { if (await send(method, args)) { clear(); draw() } }
  const spec = () => ({
    rows: L.finds, dates: [['at', t('collect.day')]],
    picks: [{ k: 'src', name: t('collect.all_sources'), opts: M.sources.map((s) => [s.id, s.name]), test: (r, v) => r.source_id === v }, { k: 'v', name: t('pool.all_suppliers'), opts: supplierOpts(), test: (r, v) => r.supplier_id === v },
      { k: 'cur', name: t('collect.all_currencies'), opts: [...new Set(M.suppliers.map((v) => v.cur))].map((c) => [c, c]), test: (r, v) => curOf(r) === v }],
    sorts: [['at', t('collect.at'), (r) => r.at], ['cost', t('pool.cost'), (r) => r.cost], ['stock', t('pool.there'), (r) => r.stock]],
    flags: [{ k: 'img', name: t('pool.image_use'), opts: imgOpts(), test: (r, v) => r.img === v }, { k: 'same', name: t('collect.in_pool'), opts: [['y', t('collect.has_same')], ['n', t('collect.no_same')]], test: (r, v) => !!r.same === (v === 'y') }],
    find: [['name', t('pool.name'), (r) => r.name], ['no', t('pool.offer_no'), (r) => r.no]],
    steps: { list: FLOW.map((k) => [k, t('collect.state.' + k)]), of: (r) => r.state }, init: { step: 'new' },
    empty: [t('collect.empty'), ' ', btn(t('sources.add'), () => sourcePop()), ' ', btn(nameOf('new'), () => open('new'))],
    tools: (rows, clear) => [workBtn('collect.find_keep', t('collect.keep_picked'), need(rows, () => put(rows, clear)), 'accent'), btn(t('pool.image_ok'), need(rows, change('collect.find_image', { ids: idsOf(rows) }, clear))),
      btn(t('collect.drop'), need(rows, change('collect.find_state', { ids: idsOf(rows), state: 'dropped' }, clear))), btn(t('collect.undrop'), need(rows, change('collect.find_state', { ids: idsOf(rows), state: 'new' }, clear)))],
    right: [btn(nameOf('new'), () => open('new')), btn(nameOf('bulk'), () => open('bulk'))],
    sheet: [nameOf('finds'), [[t('collect.at'), (r) => r.at], [t('collect.from'), (r) => by(M.sources, r.source_id)?.name], [t('pool.name'), (r) => r.name], [t('pool.supplier'), (r) => supplierName(r.supplier_id)], [t('pool.offer_no'), (r) => r.no], [t('pool.price'), (r) => r.price], [t('pool.currency'), curOf],
      [`${t('pool.cost')} (${M.base})`, (r) => r.cost], [t('pool.moq'), (r) => r.moq], [t('pool.there'), (r) => r.stock], [t('pool.url'), (r) => r.url]]],
    cols: [
      { h: [t('collect.at'), t('collect.from')], cell: (r) => [r.at.slice(5), sub(by(M.sources, r.source_id)?.name ?? t('collect.by_hand'))] },
      { h: [t('pool.name'), t('pool.offer_no')], cls: 'wide', cell: (r) => h('div', { class: 'goods' }, thumb(r.image), h('div', {}, r.url ? link(r.name, () => openUrl(r.url), { class: 'link b' }) : h('div', { class: 'b' }, r.name), sub(r.no, r.same ? [' · ', link(t('collect.same_as', { name: r.same.name }), () => open('edit', r.same.id), { class: 'link hot' })] : null))) },
      { h: t('pool.supplier'), cell: (r) => supplierName(r.supplier_id) },
      { h: [t('pool.price'), t('fx.by_today')], cls: 'r', cell: priceLines },
      { h: [t('pool.cost'), t('pool.with_fees')], cls: 'r', cell: (r) => money(r.cost) },
      { h: [t('pool.guess_price'), t('pool.guess_net')], cls: 'r', cell: (r) => { if (r.same || r.cost == null) return '-'; const fee = feeShop()?.fee ?? 0, p = calc.priceFor(r.cost, M.price, fee); return [money(p), sub(money(calc.margin(p, r.cost, fee)))] } },
      { h: [t('pool.moq'), t('pool.there')], cls: 'r', cell: (r) => [comma(r.moq), sub(stockText(r.stock))] },
      { h: t('pool.image'), cls: 'c', cell: (r) => imgBadge(r.img) },
      { h: t('grid.work'), cls: 'c', cell: (r) => r.state === 'new' ? h('div', { class: 'line nowrap mid' }, btn(r.same ? t('collect.join') : t('collect.keep'), () => put([r])), r.same ? btn(t('collect.alone'), () => put([r], null, true)) : null)
        : r.product_id && r.state === 'kept' ? link(t('collect.state.kept'), () => open('edit', r.product_id)) : badge(t('collect.state.' + r.state)) },
    ],
  })
  return { needs: ['finds'], view: () => grid('finds', spec()), preset: gridPreset('finds') }
})()

const EVERY = ['hour', '06:00', '07:00', 'hand']
const everyText = (v) => v === 'hour' ? t('sources.every_hour') : v === 'hand' ? t('sources.by_hand') : t('sources.every_day', { at: v })
function sourcePop(src) {
  const c = src?.config ?? {}
  const n = { kind: src?.kind ?? 'page', name: src?.name ?? '', every: src?.every ?? '07:00', supplier_id: src?.supplier_id ?? M.suppliers.find((v) => v.way === 'page')?.id ?? M.suppliers[0]?.id ?? '', key: '', words: c.words ?? '', price_from: c.price_from ?? '', price_to: c.price_to ?? '', stock_from: c.stock_from ?? '', urls: (c.urls ?? []).join('\n') }
  const set = (k) => (v) => { n[k] = v }
  const known = () => M.sources.some((s) => s.kind === 'domeggook') || M.suppliers.some((v) => v.way === 'api')
  async function save() {
    if (!n.name.trim()) return toast(t('error.need_name'), 'info')
    const config = n.kind === 'domeggook' ? { words: n.words, price_from: parse(n.price_from) || null, price_to: parse(n.price_to) || null, stock_from: parse(n.stock_from) || null } : n.kind === 'page' ? { urls: n.urls.split(/\s+/).filter(Boolean) } : {}
    const r = await send('collect.source_save', { id: src?.id, name: n.name.trim(), kind: n.kind, every: n.every, config, supplier_id: n.kind === 'domeggook' ? src?.supplier_id : n.supplier_id, key: n.key.trim() })
    if (!r) return
    closePop()
    toast(t('common.saved'))
  }
  const fromTo = (a, b, label, text) => [unit(input(n[a], set(a), { class: 'money', inputmode: 'decimal', 'aria-label': `${label} ${t('grid.from')}` }), '~'), unit(input(n[b], set(b), { class: 'money', inputmode: 'decimal', 'aria-label': `${label} ${t('grid.to')}` }), text)]
  popup(src ? t('sources.edit') : t('sources.add'), () => [formTable([
    [[t('sources.kind'), src ? t('sources.kinds.' + n.kind) : select(n.kind, ['page', 'domeggook', 'file'].map((k) => [k, t('sources.kinds.' + k)]), (v) => { n.kind = v; draw() }, { 'aria-label': t('sources.kind') })]],
    [[t('sources.name'), input(n.name, set('name'), { class: 'long', 'data-k': 'srcname', 'aria-label': t('sources.name') }), true]],
    ...n.kind === 'domeggook' ? [
      [[t('sources.key'), [input(n.key, set('key'), { type: 'password', class: 'long', autocomplete: 'off', 'aria-label': t('sources.key'), placeholder: known() ? t('common.kept') : '' }), btn(t('sources.key_make'), () => openUrl('https://openapi.domeggook.com/'))], !known()]],
      [[t('sources.words'), input(n.words, set('words'), { class: 'long', 'aria-label': t('sources.words') })]],
      [[t('pool.price'), fromTo('price_from', 'price_to', t('pool.price'), unitOf('KRW'))]],
      [[t('pool.there'), unit(input(n.stock_from, set('stock_from'), { class: 'money', inputmode: 'numeric', 'aria-label': t('pool.there') }), t('sources.or_more'))]],
    ] : [[[t('pool.supplier'), [select(n.supplier_id, [['', t('common.pick')], ...supplierOpts()], set('supplier_id'), { 'aria-label': t('pool.supplier') }), btn(t('suppliers.add'), () => supplierPop({ way: n.kind }, (id) => { n.supplier_id = id }))], true]]],
    n.kind === 'page' ? [[t('sources.urls'), area(n.urls, set('urls'), { placeholder: 'https://', rows: 5, 'aria-label': t('sources.urls') }), true]] : null,
    n.kind === 'file' ? null : [[t('sources.when'), select(n.every, EVERY.map((v) => [v, everyText(v)]), set('every'), { 'aria-label': t('sources.when') })]],
  ]), n.kind === 'page' ? hint(t('sources.urls_hint')) : n.kind === 'file' ? hint(t('sources.file_hint')) : null],
  { foot: () => [workBtn('collect.source_save', t('common.save'), save, 'accent'), btn(t('common.close'), () => closePop())] })
}
SCREENS.sources = (() => {
  function about(r) {
    const c = r.config
    if (r.kind === 'page') return t('sources.pages', { n: c.urls?.length ?? 0 })
    if (r.kind !== 'domeggook') return '-'
    const price = c.price_from || c.price_to ? `${c.price_from ? comma(c.price_from) : ''} ~ ${c.price_to ? comma(c.price_to) : ''} ${unitOf('KRW')}` : ''
    return [c.words, price, c.stock_from ? `${t('pool.there')} ${comma(c.stock_from)} ${t('sources.or_more')}` : ''].filter(Boolean).join(' · ') || '-'
  }
  async function run(rows, clear) {
    const r = await send('collect.source_run', { ids: idsOf(rows) })
    if (!r || r.running) return
    clear()
    draw()
    if (r.error) toast(said(r.error) ?? t('error.failed'), 'error')
    else toast(r.n ? t('sources.got', { n: r.n }) : t('sources.got_none'), r.n ? 'ok' : 'info')
  }
  async function file(r) {
    const got = await readSheet('source_file', (path, password) => call('collect.source_file', { id: r.id, path, password }))
    if (got?.rows != null) toast(t('sources.read', { rows: got.rows, n: got.new }))
  }
  async function remove(r) {
    if (await confirmAsk(t('sources.remove_ask', { name: r.name }), t('sources.remove_text'), t('common.remove'), true) && await send('collect.source_remove', { id: r.id })) toast(t('common.removed'))
  }
  const spec = () => ({
    rows: M.sources, empty: [t('sources.empty'), ' ', btn(t('sources.add'), () => sourcePop())],
    tools: (rows, clear) => [workBtn('collect.source_run', t('sources.run'), need(rows.filter((r) => r.kind !== 'file'), (list) => run(list, clear)), 'accent')], right: [btn(t('sources.add'), () => sourcePop())],
    cols: [
      { h: t('sources.kind'), cell: (r) => t('sources.kinds.' + r.kind) }, { h: [t('sources.name'), t('pool.supplier')], cls: 'wide', cell: (r) => [link(r.name, () => sourcePop(r), { class: 'link b' }), sub(supplierName(r.supplier_id))] },
      { h: t('sources.about'), cls: 'some', cell: about }, { h: t('sources.when'), cell: (r) => r.kind === 'file' ? t('sources.by_file') : everyText(r.every) },
      { h: [t('sources.last'), t('sources.got_name')], cls: 'some', cell: (r) => [r.last_at ?? '-', r.error ? h('div', { class: 'sub danger' }, said(r.error) ?? r.error) : sub(r.last_at ? t('common.items', { n: r.got }) : '')] },
      { h: t('common.use'), cls: 'c', cell: (r) => r.kind === 'file' ? '-' : sw(r.on, () => send('collect.source_on', { id: r.id, on: !r.on }), t('common.use_of', { name: r.name })) },
      { h: t('grid.work'), cls: 'c', cell: (r) => h('div', { class: 'line nowrap mid' }, r.kind === 'file' ? workBtn('source_file', t('common.read_file'), () => file(r)) : null, btn(t('sources.see'), () => open('finds', { src: r.id, step: '' })), btn(t('common.edit'), () => sourcePop(r)), btn(t('common.remove'), () => remove(r), 'danger')) },
    ],
  })
  return { needs: [], view: () => grid('sources', spec()) }
})()

// ---------- one product: new and edit are the same screen ----------
const productForm = (() => {
  const option = (x = {}) => ({ id: '', code: '', name: '', n: '0', key: '', extra: null, there: null, ...x })
  const blank = () => { const v = M.suppliers[0], n = { id: '', name: '', raw: '', descr: '', cat: '', brand: '', origin: '', img: 'ask', images: [], url: '', v: v?.id ?? '', offer_id: '', no: '', price: '', priceB: '', local: typed(v?.local, v?.cur), localB: '', intl: typed(v?.intl, M.base), moq: '1', there: null, rate: null, opts: [option()], way: '' }; syncAll(n); return n }
  const curN = (n) => supplier(n.v)?.cur ?? M.base
  const rateN = (n) => n.rate == null ? rateOf(curN(n)) : parse(n.rate) / per(curN(n)) || null
  /** What is typed in one currency shows in the other. */
  function sync(n, k, from) {
    const r = rateN(n)
    if (r == null) return
    if (from === 'base') n[k] = n[k + 'B'] === '' ? '' : typed(parse(n[k + 'B']) / r, curN(n))
    else n[k + 'B'] = n[k] === '' ? '' : typed(parse(n[k]) * r, M.base)
  }
  const syncAll = (n) => ['price', 'local'].forEach((k) => sync(n, k))
  function pick(n, id) {
    const v = supplier(id)
    Object.assign(n, { v: id, rate: null, local: typed(v?.local, v?.cur), intl: typed(v?.intl, M.base) })
    syncAll(n)
  }
  function from(p) {
    const x = offerOf(p) ?? {}, cur = curOf(x)
    const n = { ...blank(), id: p.id, name: p.name, raw: p.raw, descr: p.descr, cat: p.cat, brand: p.brand, origin: p.origin, img: p.img, images: [...p.images], way: p.way_id ?? '', v: x.supplier_id ?? '', offer_id: x.id ?? '', no: x.no ?? '', url: x.url ?? '', price: typed(x.price, cur), local: typed(x.local, cur), intl: typed(x.intl, M.base), moq: String(x.moq ?? 1), there: x.stock ?? null,
      opts: p.skus.map((k) => option({ id: k.id, code: k.code, name: k.name, n: String(k.stock) })) }
    syncAll(n)
    return n
  }
  const pair = (n, k, label, id) => {
    const cur = curN(n)
    const field = (key, c, side) => unit(input(n[key], (v) => { n[key] = v; sync(n, k, side); draw() }, { class: 'money', inputmode: 'decimal', 'data-k': id + key, 'aria-label': `${label} ${c}` }), unitOf(c))
    return cur === M.base ? field(k, M.base) : [field(k, cur), svg('arrow-left-right', 13), field(k + 'B', M.base, 'base')]
  }

  async function read(n) {
    if (!/^https?:\/\/\S+\.\S+/.test(n.url.trim())) return toast(t('error.need_url'), 'info')
    const r = await act('read_url', () => call('collect.read_url', { url: n.url.trim() }))
    if (!r?.name) return
    if (!n.name) n.name = r.name
    Object.assign(n, { raw: r.name, no: r.no || n.no, url: r.url, moq: String(r.moq), there: r.stock })
    if (!n.id) {
      n.img = r.img
      if (r.options.length) n.opts = r.options.map((o) => option({ name: o.name, key: o.key, extra: o.extra, there: o.stock }))
    }
    if (!n.images.length) n.images = r.images.slice(0, 10).map((url) => ({ url }))
    const put = (id) => { pick(n, id); n.price = typed(r.price, curN(n)); if (r.local) n.local = typed(r.local, curN(n)); syncAll(n); draw() }
    const v = supplier(r.supplier_id)
    if (v && (!r.currency || v.cur === r.currency)) { put(v.id); toast(t('pool.form.read')) }
    else { toast(t('pool.form.read_supplier'), 'info'); supplierPop({ name: r.seller || r.site, cur: M.currencies.includes(r.currency) ? r.currency : M.base, way: 'page' }, put) }
  }
  async function addPictures(n, files) {
    let list
    try { list = files ?? await pickFiles('image/png,image/jpeg,image/webp,image/gif', true) } catch (e) { return toast(errorText(e), 'error') }
    for (const f of list) if (/\.(png|jpe?g|webp|gif)$/i.test(f.name)) n.images.push({ path: f.path, thumb: f.file ? await smallPicture(f.file) : '' })
    draw()
  }
  async function write(n) {
    const old = product(n.id)
    const r = await act('write_text', () => call('pool.write_text', { ids: [n.id] }))
    const p = product(n.id)
    if (!r || r.running || !p) return
    if (n.name === old.name) n.name = p.name
    n.descr = p.descr
    toast(r.n ? t('pool.form.wrote') : t('pool.form.not_wrote'), r.n ? 'ok' : 'info')
    draw()
  }
  async function save(n, sell) {
    if (!n.name.trim()) return toast(t('error.need_name'), 'info')
    if (!n.v) return toast(t('error.need_supplier_id'), 'info')
    if (!parse(n.price)) return toast(t('error.need_price'), 'info')
    const names = n.opts.map((o) => o.name.trim())
    if (new Set(names).size < names.length) return toast(t('pool.form.same_options'), 'info')
    const skus = n.opts.map((o) => ({ id: o.id || undefined, code: o.code.trim(), name: o.name.trim(), stock: parse(o.n), key: o.key || o.name.trim(), extra: o.extra ?? undefined, there: o.there }))
    const r = await act('save', () => call('pool.save', { id: n.id || undefined, name: n.name.trim(), raw: n.raw.trim(), descr: n.descr, cat: n.cat.trim(), brand: n.brand.trim(), origin: n.origin.trim(), img: n.img, way_id: n.way || undefined, images: n.images, skus,
      offer: { id: n.offer_id || undefined, supplier_id: n.v, no: n.no.trim(), url: n.url.trim(), price: parse(n.price), local: parse(n.local), intl: parse(n.intl), moq: Math.max(1, parse(n.moq)), stock: n.there } }))
    if (!r) return
    const id = n.id ? 'edit' : 'new'
    delete ST[id]
    UI.tabs = UI.tabs.filter((x) => x !== id)
    open('products')
    toast(n.id ? t('common.saved') : t('pool.form.added', { name: n.name.trim() }))
    if (sell) { await load(['products']); listPop([r.id]) }
  }

  function view(id, n) {
    const cur = curN(n), rate = rateN(n), foreign = cur !== M.base, moq = Math.max(1, parse(n.moq))
    const cost = rate == null || !parse(n.price) ? null : calc.unitCost(parse(n.price), 0, parse(n.local), parse(n.intl), rate)
    const set = (k) => (v) => { n[k] = v }
    const field = (k, label, extra = {}) => input(n[k], set(k), { 'aria-label': label, 'data-k': id + k, ...extra })
    const inBase = (v) => rate == null ? null : v * rate
    const line = (name, f, b) => [name, foreign ? num(f == null ? '-' : money(f, cur)) : null, num(money(b))].filter((x) => x != null)
    const rateBox = foreign ? [h('span', { class: 'unit' }, `${per(cur)} ${cur} =`, input(n.rate ?? rateTyped(cur), (v) => { n.rate = v; syncAll(n); draw() }, { class: 'money', inputmode: 'decimal', 'aria-label': t('fx.rate'), 'data-k': id + 'rate' }), h('em', {}, unitOf(M.base))),
      n.rate == null ? badge(`${t('fx.today')} · ${M.fx.day || '-'}`) : [btn(t('fx.use_today'), () => { n.rate = null; syncAll(n); draw() }), sub(t('pool.form.rate_note'))]] : sub(t('pool.form.home_currency', { cur: M.base }))
    return [
      section(t('pool.form.about'), [workBtn('save', t('common.save'), () => save(n), 'accent'), workBtn('save', t('pool.form.save_sell'), () => save(n, true)), btn(t('common.list'), () => open(n.id ? 'products' : 'finds'))],
        formTable([
          [[t('pool.url'), [field('url', t('pool.url'), { class: 'long', placeholder: 'https://', onkeydown: (e) => e.key === 'Enter' && read(n) }), workBtn('read_url', t('pool.form.read_url'), () => read(n)), hint(t('pool.form.read_hint'))]]],
          [[t('pool.name'), field('name', t('pool.name'), { class: 'long' }), true], [t('pool.category'), [field('cat', t('pool.category'), { list: 'cats' }), h('datalist', { id: 'cats' }, M.cats.map((c) => h('option', { value: c })))]]],
          [[t('pool.raw'), field('raw', t('pool.raw'), { class: 'long' })], [t('pool.brand'), field('brand', t('pool.brand'))]],
          [[t('pool.image'), [h('div', { class: 'pictures' }, n.images.map((x, i) => h('span', { class: 'pic' + (i ? '' : ' first') }, thumb(x.thumb || x.url, 'big'), icoBtn('x', t('pool.form.drop_image', { n: i + 1 }), () => { n.images.splice(i, 1); draw() })))),
            btn([svg('image', 13), t('pool.form.add_image')], () => addPictures(n)), radios(id + 'img', n.img, imgOpts(), (v) => { n.img = v; draw() }, t('pool.image_use'))]], [t('pool.origin'), field('origin', t('pool.origin'))]],
          [[t('pool.descr'), [area(n.descr, set('descr'), { 'aria-label': t('pool.descr'), 'data-k': id + 'descr' }), n.id ? workBtn('write_text', t('pool.form.write'), () => write(n)) : hint(t('pool.form.write_hint'))]]],
        ])),
      section(t('pool.form.buying'), null,
        formTable([
          [[t('pool.supplier'), [select(n.v, [['', t('common.pick')], ...supplierOpts()], (v) => { pick(n, v); draw() }, { 'aria-label': t('pool.supplier') }), btn(t('suppliers.add'), () => supplierPop(null, (v) => { pick(n, v); draw() }))], true], [t('pool.offer_no'), field('no', t('pool.offer_no'))]],
          [[t('pool.currency'), [h('b', {}, cur), sub(curName(cur))]], [t('fx.rate'), rateBox]],
          [[t('pool.price'), pair(n, 'price', t('pool.price'), id), true], [t('pool.local'), pair(n, 'local', t('pool.local'), id)]],
          [[t('pool.intl'), unit(input(n.intl, (v) => { n.intl = v; draw() }, { class: 'money', inputmode: 'decimal', 'aria-label': t('pool.intl'), 'data-k': id + 'intl' }), unitOf(M.base))], [t('pool.moq'), input(n.moq, (v) => { n.moq = v; draw() }, { class: 'money', inputmode: 'numeric', 'aria-label': t('pool.moq'), 'data-k': id + 'moq' })]],
        ]),
        h('div', { class: 'calc' },
          h('div', {}, h('h3', {}, t('pool.cost')), plainTable(['', foreign ? cur : null, M.base].filter((x) => x != null), [line(t('pool.price'), parse(n.price), inBase(parse(n.price))), line(t('pool.local'), parse(n.local), inBase(parse(n.local))), line(t('pool.intl'), null, parse(n.intl)),
            line(h('b', {}, t('pool.form.one')), cost == null ? null : cost / rate, cost), moq > 1 ? line(h('b', {}, t('pool.form.many', { n: moq })), cost == null ? null : cost * moq / rate, cost == null ? null : cost * moq) : null].filter(Boolean), moq > 1 ? 'total2' : 'total1')),
          h('div', {}, h('h3', {}, t('pool.guess_price')), plainTable([t('sell.channel'), t('sell.price'), t('sell.fee'), t('sell.net'), t('sell.net_rate')], cost ? shops().filter((c) => c.on).map((c) => { const p = calc.priceFor(cost, M.price, c.fee), m = calc.margin(p, cost, c.fee); return [c.name, num(money(p)), num(money(p * c.fee / 100)), num(h('b', { class: 'net' }, money(m))), num(pct(m, p))] }) : [], '', cost ? t('sell.no_shop') : t('pool.form.no_price'))))),
      section(t('pool.form.options'), btn(t('pool.form.add_option'), () => { n.opts.push(option()); draw() }),
        plainTable([t('pool.option'), 'SKU', t('pool.here'), ''], n.opts.map((o, i) => [input(o.name, (v) => { o.name = v }, { placeholder: t('pool.basic'), 'aria-label': `${t('pool.option')} ${i + 1}`, 'data-k': `${id}o${i}` }), input(o.code, (v) => { o.code = v }, { placeholder: t('pool.form.auto'), 'aria-label': `SKU ${i + 1}`, 'data-k': `${id}s${i}` }),
          input(o.n, (v) => { o.n = v }, { class: 'money', inputmode: 'numeric', 'aria-label': `${t('pool.here')} ${i + 1}`, 'data-k': `${id}n${i}` }), n.opts.length > 1 ? btn(t('common.drop'), () => { n.opts.splice(i, 1); draw() }) : ''])),
        formTable([[[t('sell.way'), [select(n.way, [['', t('sell.by_rules')], ...wayOpts()], set('way'), { 'aria-label': t('sell.way') }), btn(nameOf('rules'), () => open('rules'))]]]])),
    ]
  }
  return { blank, from, view, addPictures }
})()

SCREENS.new = { needs: ['products'], view: () => productForm.view('new', st('new', productForm.blank)), files: (list) => productForm.addPictures(st('new', productForm.blank), list) }
SCREENS.edit = {
  needs: ['products'], under: 'products', preset: (id) => { ST.edit = { wait: id } },
  view: () => {
    if (ST.edit?.wait) { const p = product(ST.edit.wait); if (p) ST.edit = productForm.from(p) }
    return ST.edit && !ST.edit.wait ? productForm.view('edit', ST.edit) : h('div', { class: 'none' }, t('error.no_product'))
  },
  files: (list) => ST.edit && !ST.edit.wait && productForm.addPictures(ST.edit, list),
}

SCREENS.bulk = (() => {
  const why = (r) => !r.supplier_id ? 'supplier' : !(r.price > 0) ? 'price' : ''
  async function read(file) {
    const r = await readSheet('collect.bulk_read', (path, password) => call('collect.bulk_read', { path, password }), file?.path)
    if (r?.rows) { ST.bulk = { rows: r.rows, supplier: '' }; draw() }
  }
  async function add(rows) {
    const r = await send('collect.bulk_add', { rows })
    if (!r) return
    delete ST.bulk
    UI.tabs = UI.tabs.filter((x) => x !== 'bulk')
    open('products')
    toast(t('collect.added', { n: r.n }))
  }
  function view() {
    const s = st('bulk'), good = s.rows?.filter((r) => !why(r)) ?? [], lost = s.rows?.filter((r) => !r.supplier_id).length
    const cost = (r) => { const v = supplier(r.supplier_id), x = v && rateOf(v.cur); return x == null || !v ? null : calc.unitCost(r.price, 0, v.local, v.intl, x) }
    return [
      formTable([[[t('bulk.form'), [workBtn('template', [svg('download', 13), t('bulk.get_form')], async () => keepFile(await act('template', () => call('collect.bulk_template'))), 'green'), hint(t('bulk.form_hint'))]]],
        [[t('bulk.file'), [workBtn('collect.bulk_read', [svg('upload', 13), t('common.pick_file')], () => read()), hint('xlsx · xls · csv')]]]]),
      s.rows ? section(t('bulk.rows'), [lost ? [select(s.supplier, [['', t('bulk.fill_supplier')], ...supplierOpts()], (v) => { s.supplier = v; s.rows.forEach((r) => { if (!r.supplier_id) r.supplier_id = v || null }); draw() }, { 'aria-label': t('bulk.fill_supplier') }), btn(t('suppliers.add'), () => supplierPop(null, () => draw()))] : null, workBtn('collect.bulk_add', t('bulk.add', { n: good.length }), () => add(good), 'accent', { disabled: !good.length })],
        plainTable([t('pool.name'), t('pool.supplier'), t('pool.price'), t('fx.by_today'), t('pool.form.one'), t('pool.option'), t('pool.moq'), t('auto.result')], s.rows.slice(0, 300).map((r) => { const v = supplier(r.supplier_id), x = v && rateOf(v.cur); return [r.name, v?.name ?? h('span', { class: 'danger' }, r.supplier || t('common.none')), num(v ? money(r.price, v.cur) : comma(r.price)), num(x != null && v ? money(r.price * x) : '-'), num(money(cost(r))), r.options.join(' / ') || t('pool.basic'), num(comma(r.moq)), why(r) ? badge(t('bulk.bad.' + why(r)), 'danger') : badge(t('bulk.ok'))] })),
        s.rows.length > 300 ? hint(t('bulk.more', { n: s.rows.length - 300 })) : null) : null,
    ]
  }
  return { needs: [], view, files: ([f]) => read(f) }
})()
