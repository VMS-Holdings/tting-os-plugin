import { DatabaseSync } from 'node:sqlite'
import { join } from 'node:path'
import { frameCover, scrollTo, take } from './shots.mjs'

// Invented companies: the pictures must not read as advice on real stocks.
const NAMES = {
  kr: ['가온별전자', '모란반도체', '너울에너지', '솔바람바이오', '해솔모빌리티', '이음새금융', '참결화학', '도담건설', '윤슬로보틱스', '마루빛통신', '새온유통', '푸른돛해운', '별무리게임즈', '단비식품', '온새미로지스', '빛고운디스플레이', '너른들철강', '소담한제약', '아람드리리츠', '물마루조선'],
  us: ['Harborlight Systems', 'Quillon Semiconductor', 'Northfern Grid', 'Tallow & Pine', 'Orrery Robotics', 'Brindlewood Bank', 'Lumenfall Energy', 'Saltmarsh Foods', 'Copperline Rail', 'Veridale Health', 'Mosswick Retail', 'Pelican Reach', 'Auburnfield Motors', 'Skylark Cloud', 'Granary Mills', 'Foxglove Biotech', 'Ironbark Steel', 'Wexcombe Media', 'Hollowell Homes', 'Drift & Anchor'],
}
const MODELS = ['momentum', 'low_volatility', 'near_high', 'reversal', 'trend']
const RETURNS = { momentum: [3.82, 6], low_volatility: [1.14, 4], near_high: [2.47, 6], reversal: [-1.36, 5], trend: [null, 0] }

function random(seed) { let s = seed; return () => (s = (s * 48271) % 2147483647) / 2147483647 }
const mean = (xs) => xs.reduce((a, b) => a + b, 0) / xs.length
const round = (v, d = 2) => Number(v.toFixed(d))
const clamp = (v) => Math.max(-2, Math.min(2, v))
const sma = (c, n) => mean(c.slice(-n))
const ret = (c, n) => (c.at(-1) / c.at(-1 - n) - 1) * 100
function ema(c, n) { const k = 2 / (n + 1); const out = [c[0]]; for (const v of c.slice(1)) out.push(v * k + out.at(-1) * (1 - k)); return out }
function rsi(c, n = 14) { const d = c.slice(-n - 1).map((v, i, a) => (i ? v - a[i - 1] : 0)).slice(1); const up = mean(d.map((x) => Math.max(0, x))), down = mean(d.map((x) => Math.max(0, -x))); return 100 - 100 / (1 + up / (down || 1e-9)) }
const pctSignal = (p) => (p >= 80 ? 2 : p >= 60 ? 1 : p <= 20 ? -2 : p <= 40 ? -1 : 0)
const label = (n) => (n >= 5 ? 'strong_bull' : n >= 2 ? 'bull' : n <= -5 ? 'strong_bear' : n <= -2 ? 'bear' : 'neutral')

function closes(rnd, price, drift) {
  const out = [1]
  for (let i = 1; i < 130; i++) out.push(out.at(-1) * (1 + drift + (rnd() - 0.5) * 0.045))
  return out.map((v) => (v / out.at(-1)) * price)
}

function report(market, date, s) {
  const kr = market === 'kr'
  const rnd = random(kr ? 41 : 97)
  const digits = kr ? 0 : 2
  const stocks = NAMES[market].map((name, i) => {
    const price = kr ? Math.round((9_000 + rnd() * 420_000) / 100) * 100 : round(24 + rnd() * 460)
    const c = closes(rnd, price, (rnd() - 0.42) * 0.006)
    const [e12, e26] = [ema(c, 12), ema(c, 26)]
    const macd = e12.map((v, n) => v - e26[n]), signal = ema(macd, 9)
    const [s20, s60, s120] = [sma(c, 20), sma(c, 60), sma(c, 120)]
    const [low, high] = [Math.min(...c) * 0.92, Math.max(...c) * 1.04]
    const strength = rsi(c)
    const per = round(5 + rnd() * 34), pbr = round(0.6 + rnd() * 5), roe = round(3 + rnd() * 26)
    return {
      ticker: kr ? String(999010 + i * 10) : `X${name.replace(/[^A-Z]/gi, '').slice(0, 3).toUpperCase()}${'QZKV'[i % 4]}`,
      name, exchange: kr ? 'KOSPI' : 'NYSE', currency: kr ? 'KRW' : 'USD', rank: i + 1, price, change_pct: round(ret(c, 1)), closes: c.map((v) => round(v, digits)),
      market_cap: (kr ? 9.2e13 : 6.4e11) * 0.86 ** i,
      technical: { rsi14: strength, macd: macd.at(-1), macd_signal: signal.at(-1), macd_hist: macd.at(-1) - signal.at(-1), sma20: s20, sma60: s60, sma120: s120, pos_52w: ((price - low) / (high - low)) * 100, ret_5d: ret(c, 5), ret_20d: ret(c, 20), ret_60d: ret(c, 60), vol_ratio_20: 0.6 + rnd() * 1.4, signal: clamp((price > s20 ? 1 : -1) + (s20 > s60 ? 1 : -1) - (strength > 70 ? 1 : 0)) },
      fundamental: { per, pbr, roe, dividend_yield: round(rnd() * 4), signal: clamp((per < 12 ? 1 : per > 32 ? -1 : 0) + (roe > 16 ? 1 : roe < 6 ? -1 : 0)) },
      flows: kr ? { days: 5, foreign_net: Math.round((rnd() - 0.45) * 9e5), organ_net: Math.round((rnd() - 0.45) * 7e5), individual_net: Math.round((rnd() - 0.5) * 9e5), foreign_hold_ratio: round(rnd() * 52) } : { inst_pct: round(48 + rnd() * 40), short_pct_float: round(rnd() * 5) },
      news: s.headlines.map((title, n) => ({ title: title.replace('{name}', name), publisher: s.publisher, time: new Date(Date.now() - (n * 3 + 1) * 36e5).toISOString(), url: 'https://news.example/' })),
      news_summary: s.summary.replace('{name}', name), news_sentiment: Math.round(rnd() * 3) - 1,
    }
  })
  const index = { symbol: kr ? '^KS11' : '^GSPC', close: kr ? 3127.46 : 6841.2, ret_20d: 2.31, ret_60d: 5.72 }
  const pct = (score) => { const sorted = stocks.map(score).sort((a, b) => a - b); return (x) => (sorted.indexOf(score(x)) / (sorted.length - 1)) * 100 }
  const by = { momentum: (x) => x.technical.ret_60d - x.technical.ret_5d, low_volatility: (x) => -mean(x.closes.slice(-60).map((v, i, a) => (i ? Math.abs(v / a[i - 1] - 1) : 0))), near_high: (x) => x.technical.pos_52w, reversal: (x) => -x.technical.ret_5d }
  const rank = Object.fromEntries(Object.entries(by).map(([k, f]) => [k, pct(f)])), strengthRank = pct((x) => x.technical.ret_60d)
  for (const x of stocks) {
    const models = Object.fromEntries(Object.entries(by).map(([k, f]) => [k, { score: round(f(x) / 100, 4), pct: round(rank[k](x), 1) }]))
    x.quant = { models, signal: pctSignal(mean(Object.values(models).map((v) => v.pct))) }
    x.rs = { vs_index_20d: x.technical.ret_20d - index.ret_20d, vs_index_60d: x.technical.ret_60d - index.ret_60d, pct_rank: strengthRank(x), signal: pctSignal(strengthRank(x)) }
    x.flows.signal = kr ? Math.sign(x.flows.foreign_net) + Math.sign(x.flows.organ_net) : 0
    x.signals = { technical: x.technical.signal, fundamental: x.fundamental.signal, quant: x.quant.signal, flows: x.flows.signal, news: x.news_sentiment, rs: x.rs.signal }
    x.composite = Object.values(x.signals).reduce((a, b) => a + b, 0)
    x.label = label(x.composite)
  }
  return { date, data_date: date, market, lang: 'en', index, stocks, errors: [], quant_models: [], elapsed_s: 42, model_cost_usd: 0, generated_at: new Date().toISOString(), vault_file: `Vault/stock/${date}/${market}.md` }
}

const day = (back) => new Date(Date.now() + 9 * 36e5 - back * 864e5).toISOString().slice(0, 10)

export async function seed(p, s) {
  await p.call('status')
  return async () => {
    const db = new DatabaseSync(join(p.data, 'stock_quant_investing.sqlite'))
    const reports = Object.fromEntries(['kr', 'us'].map((m) => [m, report(m, day(0), s)]))
    for (const [m, r] of Object.entries(reports)) db.prepare('INSERT OR REPLACE INTO reports (date, market, data) VALUES (?, ?, ?)').run(r.date, m, JSON.stringify(r))
    const first = reports.kr.stocks[2]
    db.prepare('INSERT OR REPLACE INTO watchlist (ticker, pos, data) VALUES (?, 0, ?)').run(first.ticker, JSON.stringify({ added: day(3), market: 'kr', name: first.name, note: '', ticker: first.ticker }))
    const models = Object.fromEntries(MODELS.map((id) => {
      const [score, open] = RETURNS[id]
      const portfolios = Array.from({ length: open }, (_, i) => { const market = i % 2 ? 'us' : 'kr'; return { date: day(open - i), market, last_ret: round(score + (i - open / 2) * 0.4), picks: reports[market].stocks.slice(i, i + 10).map((x) => [x.ticker, round(x.price / (1 + score / 100))]) } })
      return [id, { status: open ? 'active' : 'bench', since: day(12), portfolios, closed: open ? [{ opened: day(11), closed: day(4), market: 'kr', ret: score }] : [], last_error: null }]
    }))
    db.prepare('INSERT OR REPLACE INTO kv (key, value) VALUES (?, ?)').run('quant_paper', JSON.stringify({ models, last_rotation: day(5), log: [] }))
    db.close()
  }
}

export async function shoot(b, p, s, lang, out) {
  // The Korean market lists names in Korean, so the other languages open on the US one.
  const [main, other] = lang === 'ko' ? ['kr', 'us'] : ['us', 'kr']
  const market = async (f, page, m) => { await f.locator('#markets button').nth(m === 'kr' ? 0 : 1).click(); await page.waitForTimeout(900) }
  const row = async (f, page, n) => { await f.locator('#table tbody tr').nth(n).click(); await page.waitForTimeout(600) }
  const start = (then) => async (f, page) => { await market(f, page, main); await then?.(f, page) }
  await take(b, p.base, lang, out, [
    { name: 'window', w: 1080, h: 675, go: start((f) => scrollTo(f.locator('#report'), 8)) },
    { name: 'main', go: start() },
    { name: 'other', go: (f, page) => market(f, page, other) },
    { name: 'stock', go: start(async (f, page) => { await row(f, page, 1); await f.locator('.detail').evaluate((e) => { e.scrollTop = e.scrollHeight }) }) },
    { name: 'models', go: async (f) => scrollTo(f.locator('#models'), 62) },
    { name: 'good-table', w: 1080, h: 900, go: start(), clip: async (f) => { const r = await f.locator('.tablecard').boundingBox(); return { x: r.x, y: r.y, width: r.width, height: r.width / 1.6 } } },
    { name: 'good-stock', w: 1080, h: 1100, go: start(), clip: async (f) => { const r = await f.locator('.detail').boundingBox(); return { x: r.x, y: r.y, width: r.width, height: r.width / 1.6 } } },
    { name: 'good-models', w: 700, h: 900, go: (f) => scrollTo(f.locator('#models'), 20), clip: async (f) => { const r = await f.locator('#models').boundingBox(); return { x: r.x, y: r.y, width: r.width, height: r.width / 1.6 } } },
    { name: 'step-run', w: 900, h: 562, go: start() },
    { name: 'step-filter', w: 1100, h: 688, go: start(async (f, page) => { await f.locator('#filters button').nth(1).click(); await page.waitForTimeout(500) }) },
    { name: 'step-stock', w: 1100, h: 688, go: start((f, page) => row(f, page, 6)) },
  ])
  await frameCover(b, out, 'window')
}
