import { randomUUID } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { frameCover, take } from './shots.mjs'

const svg = (ground, body) => `data:image/svg+xml;base64,${Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96"><rect width="96" height="96" fill="${ground}"/>${body}</svg>`).toString('base64')}`
// Made-up products, drawn: a tumbler, a bag, a table, a lamp, an umbrella, mugs.
const PICTURES = [
  svg('#e9edf0', '<path d="M34 24h28l-3 54a5 5 0 0 1-5 4H42a5 5 0 0 1-5-4z" fill="#3b4753"/><rect x="31" y="17" width="34" height="9" rx="4" fill="#20272e"/><path d="M41 32l2 44" stroke="#6b7a88" stroke-width="3" stroke-linecap="round"/>'),
  svg('#efe9df', '<path d="M36 40V29a12 12 0 0 1 24 0v11" fill="none" stroke="#2f4666" stroke-width="4"/><path d="M24 38h48l4 42H20z" fill="#3d5a82"/><path d="M34 56h28" stroke="#dfe6ef" stroke-width="3" stroke-linecap="round"/>'),
  svg('#eceee6', '<rect x="14" y="36" width="68" height="8" rx="3" fill="#b98350"/><path d="M26 44l36 36M70 44L34 80" stroke="#7c5530" stroke-width="5" stroke-linecap="round"/><path d="M20 40h56" stroke="#d3a478" stroke-width="2"/>'),
  svg('#f1ece4', '<path d="M34 78h30" stroke="#5a4a3a" stroke-width="7" stroke-linecap="round"/><path d="M48 76V46l16-14" fill="none" stroke="#5a4a3a" stroke-width="5" stroke-linecap="round"/><path d="M54 18l26 20-8 8-26-14z" fill="#f4b740"/>'),
  svg('#e6ebf1', '<path d="M12 48a36 32 0 0 1 72 0q-9-7-18 0-9-7-18 0-9-7-18 0-9-7-18 0z" fill="#2f4d7a"/><path d="M48 16v54a7 7 0 0 1-14 0" fill="none" stroke="#1d2f4b" stroke-width="4" stroke-linecap="round"/>'),
  svg('#f0e8e4', '<rect x="14" y="36" width="30" height="34" rx="5" fill="#c56a4a"/><rect x="52" y="36" width="30" height="34" rx="5" fill="#e6d3c5"/><path d="M44 44h3a7 7 0 0 1 0 16h-3M82 44" fill="none" stroke="#c56a4a" stroke-width="4"/><path d="M52 44h-1" stroke="#e6d3c5" stroke-width="4"/>'),
]
/** What a yuan or a yen costs is read from the day's rates; the prices here are in the currency of the country the goods come from. */
const PRICES = { CNY: [28.5, 18.5, 62, 45, 36, 24], JPY: [570, 380, 1280, 920, 740, 490] }
/** Fees and prices at home, for one KRW 1000. */
const HOME = { KRW: 1000, JPY: 100, CNY: 5, USD: 0.75, EUR: 0.7, BRL: 4 }
// days ago, product, option, pieces, shop, buyer, where it ends up
const ORDERS = [
  [0, 0, 1, 1, 0, 0, 'buy'], [0, 1, 0, 2, 1, 1, 'buy'], [0, 5, 0, 1, 2, 2, 'ship'], [0, 0, 0, 1, 2, 3, 'ship'], [0, 4, 0, 1, 0, 4, 'link'],
  [1, 3, 0, 1, 0, 0, 'bought'], [1, 1, 1, 1, 2, 5, 'bought'], [1, 2, 0, 1, 1, 2, 'moving'], [2, 4, 1, 2, 0, 1, 'moving'], [2, 5, 0, 1, 1, 4, 'moving'],
  [3, 2, 0, 1, 0, 1, 'done'], [5, 0, 0, 1, 2, 5, 'done'], [6, 3, 1, 1, 1, 0, 'done'],
]
const TRACKS = ['688900002041', '688900002058', '688900002063']

const cell = (v) => `"${String(v).replaceAll('"', '""')}"`
const pad = (n) => String(n).padStart(2, '0')
/** Today's orders came in one after another before now; older ones during the day. */
const stamp = (days, i) => {
  const d = new Date(Date.now() - days * 864e5), day = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
  const minute = days ? 600 + i * 37 : Math.max(1, d.getHours() * 60 + d.getMinutes() - 9 - i * 23)
  return `${day} ${pad(Math.floor(minute / 60))}:${pad(minute % 60)}:00`
}

export async function seed(p, s) {
  const db = new DatabaseSync(join(p.data, 'shop.sqlite'))
  await p.call('base.fx_read')
  const { base } = await p.call('base.meta')
  const cur = base === 'CNY' ? 'JPY' : 'CNY', home = (v) => Math.round(v * HOME[base] * 100) / 100
  await p.call('base.price_set', { times: 2.6, floor: home(3), unit: { KRW: 100, JPY: 10, CNY: 1 }[base] ?? 0.1 })
  const supplier = async (name, over) => (await p.call('pool.supplier_save', { name, way: 'page', send: 'direct', how: 'sheet', ...over })).id
  const [far, near] = [await supplier(s.suppliers[0], { cur, local: cur === 'CNY' ? 3 : 60, intl: home(2.5) }), await supplier(s.suppliers[1], { cur: base, way: 'hand', send: 'ours' })]

  const goods = []
  for (const [i, g] of s.goods.entries()) {
    const stock = { 0: [6, 0], 2: [0], 5: [9] }[i] ?? [0, 0]
    const { id } = await p.call('pool.save', {
      name: g.name, cat: g.cat, img: 'ok', offer: i === 5 ? { supplier_id: near, price: home(6.5), moq: 5, no: 'M-204' } : { supplier_id: far, price: PRICES[cur][i], local: cur === 'CNY' ? 3 : 60, intl: home(2.5), moq: 1, no: `A-10${i}` },
      skus: g.options.map((name, n) => ({ name, stock: stock[n] ?? 0, there: 40 + i * 17 + n * 9 })),
    })
    db.prepare('INSERT INTO images (id, product_id, pos, thumb) VALUES (?, ?, 0, ?)').run(randomUUID(), id, PICTURES[i])
    goods.push(id)
  }
  const kinds = base === 'KRW' ? ['naver', 'coupang', 'shopify'] : ['shopify', 'sheet', 'sheet']
  for (const [i, name] of s.shops.entries()) await p.call('base.channel_save', { kind: 'sheet', name, currency: base, fee: { shopify: 3, naver: 6, coupang: 11, sheet: 8 + i }[kinds[i]], values: { seller: '' } })
  const { channels } = await p.call('base.meta')
  const priced = await p.call('pool.products')
  const prices = {}
  const items = goods.flatMap((id) => channels.map((c) => { const cost = priced.find((x) => x.id === id).cost, unit = { KRW: 100, JPY: 10, CNY: 1 }[base] ?? 0.1; return { product_id: id, channel_id: c.id, price: Number((Math.ceil(cost * 2.6 / unit) * unit).toFixed(2)) } }))
  for (const x of items) prices[x.product_id] = x.price
  await p.call('sell.list_add', { items: items.filter((x) => channels.indexOf(channels.find((c) => c.id === x.channel_id)) < ({ 4: 1, 5: 2 }[goods.indexOf(x.product_id)] ?? 3)) })
  await p.call('sell.price_calc', { ids: (await p.call('sell.listings')).map((l) => l.id) })
  await p.call('sell.uploaded', { ids: (await p.call('sell.listings')).map((l) => l.id) })

  mkdirSync(join(p.data, 'drops'), { recursive: true })
  const head = ['주문번호', '주문일시', '구매자명', '구매자연락처', '수취인명', '수취인연락처', '우편번호', '수취인 주소', '상품명', '옵션정보', '수량', '결제액']
  for (const [shop, c] of channels.entries()) {
    const rows = ORDERS.map((o, i) => [o, i]).filter(([o]) => o[4] === shop).map(([[days, g, opt, qty, , who, end], i]) => {
      const name = s.goods[g].name, [buyer, tel] = [s.buyers[who], `010-0000-${1204 + who * 1117}`]
      return [`2612${String(40718 + i * 131)}`, stamp(days, i), buyer, tel, buyer, tel, '', s.places[who], end === 'link' ? `${name} (1+1)` : name, s.goods[g].options[opt] || '', qty, Number((prices[goods[g]] * qty).toFixed(2))]
    })
    const path = join(p.data, 'drops', `${c.id}.csv`)
    writeFileSync(path, `\ufeff${[head, ...rows].map((r) => r.map(cell).join(',')).join('\n')}`)
    await p.call('sell.orders_file', { path, name: 'orders.csv', channel_id: c.id })
  }
  for (const [i, place] of s.places.entries()) db.prepare('UPDATE orders SET area = ? WHERE address = ?').run(place, s.places[i])

  for (let same = await p.call('buyers.same'); same.length > 1; same = await p.call('buyers.same')) await p.call('buyers.merge', { keep: same[0].a.id, gone: same[0].b.id })

  const lines = async () => (await p.call('sell.orders', { from: '2000-01-01' })).map((l) => ({ ...l, end: ORDERS[(Number(l.no.slice(4)) - 40718) / 131][6] }))
  const buys = await p.call('sell.buys'), now = await lines()
  const wanted = buys.filter((b) => now.some((l) => l.id === b.line_id && ['bought', 'moving', 'done'].includes(l.end)))
  await p.call('sell.buy_done', { groups: [far, near].map((supplier_id) => ({ supplier_id, ids: wanted.filter((b) => b.supplier_id === supplier_id).map((b) => b.id) })).filter((g) => g.ids.length) })
  const carrier = (await p.call('base.meta')).carriers[0] ?? ''
  let n = 0
  for (const l of await lines()) if (['moving', 'done'].includes(l.end)) db.prepare("UPDATE order_lines SET state = ?, carrier = ?, track = ?, sent_at = ?, done_at = ? WHERE id = ?").run(l.end, carrier, TRACKS[n++ % 3], new Date().toISOString(), l.end === 'done' ? new Date().toISOString() : null, l.id)
  const stock = (await p.call('pool.products')).find((x) => x.id === goods[5])
  await p.call('sell.buy_add', { items: [{ sku_id: stock.skus[0].id, qty: 20 }] })

  const at = (minutes) => new Date(Date.now() - minutes * 6e4).toISOString()
  const inlets = base === 'KRW' ? ['channel', 'mail'] : ['mail', 'freshdesk']
  inlets.forEach((kind, i) => db.prepare('INSERT INTO inlets (id, kind, name, config, last_at, created_at) VALUES (?, ?, ?, ?, ?, ?)').run(`in${i}`, kind, s.inlets[i], '{}', at(3), at(9000)))
  const all = await lines()
  const about = [all.find((l) => l.end === 'ship' && l.product_id === goods[0]), all.find((l) => l.end === 'moving' && l.product_id === goods[4]), null]
  s.asks.forEach(([text, draft], i) => {
    const [id, l] = [`ask${i}`, about[i]]
    db.prepare("INSERT INTO inquiries (id, inlet_id, ext_id, kind, kind_by, at, who_name, buyer_id, line_id, product_id, draft, draft_by, draft_for) VALUES (?, ?, ?, ?, 'ai', ?, ?, ?, ?, ?, ?, 'ai', '1')")
      .run(id, `in${i === 1 ? 0 : i ? 1 : 0}`, id, ['ship', 'change', 'product'][i], at(12 + i * 41), l ? '' : s.buyers[5], l?.buyer_id ?? null, l?.id ?? null, l?.product_id ?? goods[5], draft)
    db.prepare("INSERT INTO inquiry_messages (id, inquiry_id, ext_id, at, me, text) VALUES (?, ?, '1', ?, 0, ?)").run(`m${i}`, id, at(12 + i * 41), text)
  })
  const cost = PRICES[cur]
  s.finds.forEach((name, i) => db.prepare("INSERT INTO finds (id, supplier_id, no, name, price, local_fee, intl_fee, moq, stock, images, img, at, seen_at) VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, '[]', ?, ?, ?)").run(`find${i}`, far, `B-20${i}`, name, Math.round(cost[i] * 0.6 * 10) / 10, cur === 'CNY' ? 3 : 60, home(2.5), 120 + i * 60, i === 1 ? 'ask' : 'ok', at(95), at(95)))
  const ran = { 'collect.new': 4, 'pool.reread': 1, 'pool.next': 0, 'sell.price': 6, 'sell.halt': 0, 'sell.orders': 2, 'sell.way': 2, 'inquiries.pull': 1, 'inquiries.draft': 1 }
  Object.entries(ran).forEach(([id, k], i) => db.prepare('INSERT INTO jobs (id, last_at, result) VALUES (?, ?, ?) ON CONFLICT (id) DO UPDATE SET last_at = excluded.last_at, result = excluded.result').run(id, at(4 + i * 3), JSON.stringify({ n: k })))
  db.close()
  return () => {
    const after = new DatabaseSync(join(p.data, 'shop.sqlite'))
    channels.forEach((c, i) => after.prepare("UPDATE channels SET kind = ?, last_at = ?, config = ? WHERE id = ?").run(kinds[i], at(6), kinds[i] === 'shopify' ? '{"store":"example.myshopify.com","client_id":"example"}' : '{}', c.id))
    after.close()
  }
}

export async function shoot(b, p, s, lang, out) {
  /** Opens a screen inside the plugin's page, then runs more of its own functions there. */
  const go = (id, more = '') => async (f, page) => {
    await f.locator('.erp').waitFor()
    await f.locator('body').evaluate((e, code) => e.ownerDocument.defaultView.eval(code), `open('${id}');`)
    await page.waitForTimeout(600)
    if (more) await f.locator('body').evaluate((e, code) => e.ownerDocument.defaultView.eval(code), more)
    await page.waitForTimeout(600)
  }
  /** A 16:10 piece of the page that starts at an element. */
  const part = (sel, n = 0) => async (f) => { const r = await f.locator(sel).nth(n).boundingBox(); return { x: r.x - 14, y: r.y - 14, width: r.width + 28, height: (r.width + 28) * 0.625 } }
  const products = await p.call('pool.products'), id = (n) => products.find((x) => x.name === s.goods[n].name).id
  const edit = `open('edit', '${id(0)}')`
  const full = { w: 1280, h: 800 }, step = { w: 1000, h: 625 }
  await take(b, p.base, lang, out, [
    { name: 'home', ...full, go: go('home') },
    { name: 'product', ...full, go: go('products', edit) },
    { name: 'listings', ...full, go: go('listings') },
    { name: 'orders', ...full, go: go('orders') },
    { name: 'buyers', ...full, go: go('buyers') },
    { name: 'asks', ...full, go: go('asks') },
    { name: 'step-store', ...step, go: async (f, page) => { await go('channels')(f, page); await f.getByRole('button', { name: p.m('channels.add') }).first().click(); await page.waitForTimeout(500) } },
    { name: 'step-product', ...step, go: async (f, page) => { await go('new')(f, page); await f.locator('[data-k=newurl]').fill('https://shop.example/products/steel-tumbler') } },
    { name: 'step-list', ...step, go: go('products', `listPop(['${id(4)}', '${id(5)}'])`) },
    { name: 'step-buy', ...step, go: go('buys', "buyPop(L.buys.filter((k) => k.state === 'buy' && k.line_id).map((k) => k.id))") },
    { name: 'good-cost', w: 1000, h: 1300, go: go('products', edit), clip: part('.sect', 1) },
    { name: 'good-orders', w: 1000, h: 1000, go: go('home'), clip: part('main .card') },
    { name: 'good-asks', w: 1100, h: 1000, go: go('asks'), clip: part('.cs') },
  ])
  await frameCover(b, out, 'home', 1000)
}
