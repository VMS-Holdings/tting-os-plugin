// Buyers: who bought, and two that look like one person. Contacts stay covered until someone asks for them.
const GROUPS = ['first', 'again', 'away']
const buyerName = (b) => b.erased ? t('buyers.erased') : b.name || t('buyers.no_name')
const shopsOf = (b) => b.channels.map(shopName).join(' · ') || '-'

function buyerPop(id) {
  const s = { d: null, note: null, real: null }
  const read = () => call('buyers.one', { id }).then((d) => { s.d = d; s.note ??= d.buyer.note; draw() }, (e) => { closePop(); toast(errorText(e), 'error') })
  async function show() {
    if (s.real) { s.real = null; return draw() }
    const r = await act('contact', () => call('buyers.contact', { id }))
    if (r) { s.real = r; draw() }
  }
  async function save() { if (await send('buyers.note', { id, note: s.note.trim() })) { closePop(); toast(t('common.saved')) } }
  popup(t('buyers.buyer'), () => {
    if (!s.d) return viewWait()
    const { buyer: b, orders, inquiries } = s.d, real = s.real
    return [infoTable([
      [[t('buyers.name'), [h('b', {}, real?.name || buyerName(b)), b.erased ? null : [' ', workBtn('contact', real ? t('orders.hide_tel') : t('orders.show_tel'), show)]]], [t('buyers.no'), b.no]],
      [[t('buyers.tel'), (real ? real.tel : b.tel) || '-'], [t('buyers.email'), (real ? real.email : b.email) || '-']],
      [[t('buyers.orders'), `${t('buyers.times', { n: b.count })} · ${money(b.spent)}`], [t('buyers.group'), t('buyers.groups.' + b.group)]],
      [[t('buyers.first'), b.first], [t('buyers.last'), b.last]],
    ]), b.erased ? null : formTable([[[t('buyers.note'), input(s.note, (v) => { s.note = v }, { class: 'long', maxlength: 1000, 'data-k': 'buyernote', 'aria-label': t('buyers.note') })]]]),
    h('h3', { class: 'mt12' }, t('buyers.orders')), plainTable([t('orders.at'), t('orders.no'), t('sell.goods'), t('orders.amount'), t('orders.step')], orders.map((o) => [o.at, `${shopName(o.channel_id)} ${o.no}`, h('td', { class: 'wide' }, goodsOf(o), sub(o.option || o.given_option)), num(money(o.amount)), orderBadge(o.state)])),
    h('h3', { class: 'mt12' }, t('part.inquiries')), plainTable([t('ask.at'), t('ask.kind'), t('ask.text'), ''], inquiries.map((q) => [q.at, t('kind.' + q.kind), h('td', { class: 'wide' }, q.text), btn(nameOf('asks'), () => open('asks', { id: q.id, step: q.state }))]), '', t('ask.empty'))]
  }, { w: 760, foot: () => [s.d && !s.d.buyer.erased ? workBtn('buyers.note', t('common.save'), save, 'accent') : null, btn(t('common.close'), () => closePop())] })
  read()
}

SCREENS.buyers = (() => {
  const note = async (r, v) => { if (v.trim() === r.note) return draw(); await sendRow(r.id, 'buyers.note', { id: r.id, note: v.trim() }) }
  const spec = () => ({
    rows: L.buyers, dates: [['last', t('buyers.last_day')], ['first', t('buyers.first_day')]],
    picks: [{ k: 'ch', name: t('sell.all_channels'), opts: shopOpts(), test: (r, v) => r.channels.includes(v) }],
    sorts: [['last', t('buyers.last_day'), (r) => r.last], ['spent', t('orders.amount'), (r) => r.spent], ['n', t('buyers.count'), (r) => r.count]],
    flags: [{ k: 'ask', name: t('part.inquiries'), opts: [['y', t('common.yes')], ['n', t('common.no')]], test: (r, v) => (r.asks > 0) === (v === 'y') }],
    find: [['name', t('buyers.name'), (r) => r.name], ['tail', t('buyers.tail'), (r) => r.tail], ['no', t('buyers.no'), (r) => r.no], ['note', t('buyers.note'), (r) => r.note]],
    steps: { list: GROUPS.map((k) => [k, t('buyers.groups.' + k)]), of: (r) => r.group, name: t('buyers.group') },
    empty: t('buyers.empty'),
    right: [btn(nameOf('same'), () => open('same'))],
    sheet: [nameOf('buyers'), [[t('buyers.no'), (r) => r.no], [t('buyers.name'), buyerName], [t('buyers.shops'), shopsOf], [t('buyers.count'), (r) => r.count], [`${t('orders.amount')} (${M.base})`, (r) => r.spent], [t('buyers.first'), (r) => r.first], [t('buyers.last'), (r) => r.last], [t('buyers.group'), (r) => t('buyers.groups.' + r.group)], [t('part.inquiries'), (r) => r.asks], [t('buyers.note'), (r) => r.note]]],
    sums: (rows) => [[t('orders.amount'), money(rows.reduce((s, b) => s + b.spent, 0))]],
    cols: [
      { h: t('buyers.no'), cell: (r) => r.no },
      { h: [t('buyers.name'), t('buyers.tel')], cell: (r) => [link(buyerName(r), () => buyerPop(r.id), { class: 'link b' }), sub(r.tel || r.email || '-')] },
      { h: t('buyers.shops'), cls: 'some', cell: shopsOf },
      { h: t('buyers.count'), cls: 'r', cell: (r) => comma(r.count) },
      { h: t('orders.amount'), cls: 'r', cell: (r) => money(r.spent) },
      { h: [t('buyers.last'), t('buyers.first')], cell: (r) => [r.last, sub(r.first)] },
      { h: t('buyers.group'), cls: 'c', cell: (r) => badge(t('buyers.groups.' + r.group), r.group === 'away' ? 'warn' : '') },
      { h: t('part.inquiries'), cls: 'r', cell: (r) => r.asks ? link(comma(r.asks), () => open('asks', { step: '', buyer: r.id })) : '-' },
      { h: t('buyers.note'), cls: 'wide', cell: (r) => r.erased ? '-' : keepInput(r.note, (v) => note(r, v), { class: 'long', maxlength: 1000, 'data-k': 'note' + r.id, 'aria-label': `${r.no} ${t('buyers.note')}` }) },
    ],
  })
  return { needs: ['buyers'], view: () => grid('buyers', spec()), preset: gridPreset('buyers') }
})()

SCREENS.same = (() => {
  async function merge({ a, b }) {
    if (await confirmAsk(t('same.ask', { name: buyerName(a) }), t('same.text', { n: a.count + b.count }), t('same.merge')) && await send('buyers.merge', { keep: a.id, gone: b.id })) toast(t('same.merged'))
  }
  const who = (b) => [link(buyerName(b), () => buyerPop(b.id), { class: 'link b' }), sub(b.no)]
  const bought = (b) => `${t('buyers.times', { n: b.count })} · ${money(b.spent)}`
  const spec = () => ({
    rows: L.same, empty: t('same.empty'), note: hint(t('same.hint')),
    cols: [
      { h: t('buyers.buyer'), cell: (r) => who(r.a) }, { h: t('buyers.shops'), cls: 'some', cell: (r) => shopsOf(r.a) }, { h: t('buyers.orders'), cls: 'r', cell: (r) => bought(r.a) },
      { h: t('same.other'), cell: (r) => who(r.b) }, { h: t('buyers.shops'), cls: 'some', cell: (r) => shopsOf(r.b) }, { h: t('buyers.orders'), cls: 'r', cell: (r) => bought(r.b) },
      { h: t('same.by'), cell: (r) => r.by.map((k) => t('buyers.' + k)).join(' · ') },
      { h: t('grid.work'), cls: 'c', cell: (r) => h('div', { class: 'line nowrap mid' }, workBtn('buyers.merge', t('same.merge'), () => merge(r), 'accent'), workBtn('buyers.not_same', t('same.apart'), () => send('buyers.not_same', { a: r.a.id, b: r.b.id }))) },
    ],
  })
  return { needs: ['same'], view: () => grid('same', spec()) }
})()
