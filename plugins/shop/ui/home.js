// Home: today, the orders by step, each part's numbers, and what ran by itself. A number opens its screen with that condition.
const ORDER_STEPS = ['link', 'buy', 'bought', 'ship', 'moving', 'done', 'cancel']
SCREENS.home = (() => {
  const more = (text, id) => h('button', { type: 'button', class: 'more', onclick: () => open(id) }, text)
  const box = (title, id, rows) => h('section', { class: 'dash' }, h('div', { class: 'dashhead' }, h('h2', {}, title), more(t('home.go'), id)),
    rows.map(([name, v, set, hot]) => h('button', { type: 'button', class: 'dashrow' + (hot && v ? ' hot' : ''), onclick: () => open(id, set) }, h('span', {}, name), h('b', {}, comma(v ?? 0)))))
  const step = (k, hot) => h('button', { type: 'button', class: 'stepbox' + (hot && L.home.steps[k] ? ' hot' : ''), onclick: () => open('orders', { step: k }) }, h('span', {}, t('orders.state.' + k)), h('b', {}, comma(L.home.steps[k] ?? 0)))
  const flow = (name, ...boxes) => h('div', { class: 'flow' }, h('div', { class: 'flowname' }, name), h('div', { class: 'flowrow' }, boxes))
  const next = (text, id) => h('button', { type: 'button', class: 'next', onclick: () => open(id) }, text, svg('chevron-right', 13))
  const tile = (name, v, set, hot) => h('button', { type: 'button', class: 'tile', onclick: () => open('orders', set) }, h('span', {}, name), h('b', { class: hot ? 'hot' : '' }, v))
  /** What to do first, until the shop can sell. */
  function start(done) {
    const list = [['channel', () => open('channels')], ['supplier', () => supplierPop()], ['product', () => open('new')], ['listing', () => open('products')], ['inlet', () => open('inlets')]]
    if (list.every(([k]) => done[k])) return null
    return h('section', { class: 'card' }, h('div', { class: 'dashhead' }, h('h2', {}, t('home.start.title')), h('span', { class: 'meta' }, t('home.start.count', { done: list.filter(([k]) => done[k]).length, all: list.length }))),
      list.map(([k, go], i) => h('div', { class: 'startrow' + (done[k] ? ' did' : '') }, h('span', { class: 'n' }, done[k] ? svg('check', 12) : i + 1),
        h('div', {}, h('b', {}, t(`home.start.${k}.name`)), sub(t(`home.start.${k}.text`))), done[k] ? null : btn(t(`home.start.${k}.go`), go))))
  }
  function view() {
    const d = L.home, today = { from: M.today, to: M.today }
    const ran = [...M.jobs].filter((j) => j.on && j.last_at).sort((a, b) => b.last_at.localeCompare(a.last_at)).slice(0, 6)
    return h('div', { class: 'homepage' }, start(d.start),
      h('section', { class: 'card' }, h('h2', {}, longDay(M.today)), h('div', { class: 'tiles' },
        tile(t('home.today'), comma(d.orders), today), tile(t('home.late'), comma(d.late), { to: shift(-1), wait: 'y' }, d.late > 0),
        h('button', { type: 'button', class: 'tile', onclick: () => open('orders', today) }, h('span', {}, t('home.net'), d.net_unknown ? sub(t('home.net_unknown', { n: d.net_unknown })) : null), h('b', {}, money(d.net))))),
      h('section', { class: 'card' }, h('div', { class: 'dashhead' }, h('h2', {}, t('home.orders')), more(nameOf('orders'), 'orders')),
        h('div', { class: 'flows' }, flow(t('home.flow.new'), step('link', true), step('buy')), next(t('home.next.buy'), 'buys'), flow(t('home.flow.ship'), step('bought'), step('ship')), next(t('home.next.send'), 'invoices'), flow(t('home.flow.moving'), step('moving'), step('done')))),
      h('div', { class: 'dashes' },
        box(t('part.collect'), 'finds', [[t('home.finds.new'), d.finds.new, { step: 'new' }], [t('home.finds.ask'), d.finds.ask, { step: 'new', img: 'ask' }], [t('home.finds.same'), d.finds.same, { step: 'new', same: 'y' }]]),
        box(nameOf('listings'), 'listings', [[t('sell.state.on'), d.listings.on, { step: 'on' }], [t('home.halted'), d.listings.halt, { step: 'halt' }], [t('sell.state.check'), d.listings.check, { step: 'check' }, true]]),
        box(nameOf('stock'), 'stock', [[t('home.skus'), d.skus.all, {}], [t('pool.sku.low'), d.skus.low, { step: 'low' }, true], [t('pool.sku.out'), d.skus.out, { step: 'out' }]]),
        box(t('part.inquiries'), 'asks', [[t('home.asks'), Object.values(d.asks).reduce((a, b) => a + b, 0), { step: 'new' }, true], [t('kind.ship'), d.asks.ship, { step: 'new', kind: 'ship' }], [t('kind.refund'), d.asks.refund, { step: 'new', kind: 'refund' }]])),
      ran.length ? section(t('home.ran'), btn(nameOf('auto'), () => open('auto')), plainTable([t('auto.at'), t('auto.part'), t('auto.work'), t('auto.result')], ran.map((j) => [j.last_at, t('part.' + j.part), t('auto.name.' + j.id), jobResult(j)]))) : null)
  }
  return { needs: ['home'], view }
})()
