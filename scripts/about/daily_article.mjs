import { createHash } from 'node:crypto'
import { createServer } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
import { join } from 'node:path'
import { ROOT, readJson } from '../lib.mjs'
import { until } from './rig.mjs'
import { frameRow, scrollTo, take } from './shots.mjs'

const POSTS = readJson(join(ROOT, 'scripts/about/samples/posts.json'))
const HOST = { team: 'team-journal.example', kitchen: 'kitchen-notes.example' }
const DAY = 864e5
/** The last "find blogs by interest" the pictures show: made-up feeds, one of each kind the check tells apart
 * (a fit, a copy served from another site, one that posts far more a day than shorts are made, one quiet for over a year).
 * Names and reasons come from samples/<lang>.json in the same order. */
const FOUND = [
  { site: 'slow-minutes.example', days: 2, per_day: 0.6, posts: 30 },
  { site: 'team-ops.example', feed: 'https://copy-feeds.example/team-ops.xml', days: 3, per_day: 0.4, posts: 20, mirror: true },
  { site: 'recipe-wire.example', days: 0.1, per_day: 42, posts: 50 },
  { site: 'weekend-bakery.example', days: 400, per_day: 0.03, posts: 12 },
]
const LEFT_OUT = [{ site: 'no-meeting.example', why: 'no_feed' }, { site: 'kitchen-science.example', why: 'unreachable' }]
/** store::url_id: the first 8 bytes of the address's SHA-256, without the fragment and the last slashes. */
const urlId = (url) => createHash('sha256').update(url.trim().split('#')[0].replace(/\/+$/, '')).digest('hex').slice(0, 16)
const iso = (ms) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z')

/** kv `discover` as the plugin saves it after a search. */
function discovery(s, lang, now = Date.now()) {
  return {
    interest: s.interest, lang, finished_at: iso(now - 36e5), suggested: FOUND.length + LEFT_OUT.length,
    picks: FOUND.map((x, i) => {
      const feed_url = x.feed ?? `https://${x.site}/feed`
      const { name, title = name, reason } = s.picks[i]
      return { id: urlId(feed_url), name, url: `https://${x.site}/`, feed_url, title, site: x.site, last_post_at: iso(now - x.days * DAY), per_day: x.per_day, posts: x.posts, recent: [], mirror: !!x.mirror, reason }
    }),
    dropped: LEFT_OUT.map((x, i) => ({ name: s.dropped[i], url: `https://${x.site}/`, why: x.why })),
    warning: null, error: null,
  }
}

/** A sample blog with a feed, for as long as the plugin reads it. */
async function blog(title, posts) {
  const server = createServer((req, res) => {
    const base = `http://${req.headers.host}`
    if (req.url === '/feed') {
      res.setHeader('content-type', 'application/rss+xml; charset=utf-8')
      res.end(`<?xml version="1.0"?><rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel><title>${title}</title><link>${base}/</link><description>sample</description>${posts.map((p) => `<item><title>${p.title}</title><link>${base}/${p.slug}</link><guid>${base}/${p.slug}</guid><pubDate>${new Date(Date.now() - p.hours * 36e5).toUTCString()}</pubDate><content:encoded><![CDATA[${p.html}]]></content:encoded></item>`).join('')}</channel></rss>`)
      return
    }
    const p = posts.find((x) => req.url === `/${x.slug}`)
    res.setHeader('content-type', 'text/html; charset=utf-8')
    res.end(p ? `<title>${p.title}</title><article><h1>${p.title}</h1>${p.html}</article>` : `<title>${title}</title>`)
  })
  await new Promise((r) => server.listen(0, '127.0.0.1', r))
  return { base: `http://127.0.0.1:${server.address().port}`, stop: () => server.close() }
}

export async function seed(p, s) {
  const blogs = { team: await blog(s.team, POSTS.team), kitchen: await blog(s.kitchen, POSTS.kitchen) }
  for (const b of Object.values(blogs)) {
    await p.call('add_source', { url: `${b.base}/feed` })
    const o = await until(async () => { const v = await p.call('overview'); return !v.job && v.items.length && v.items.every((i) => !['queued', 'working'].includes(i.status)) && v }, 'articles', 420_000)
    for (const i of o.items.filter((x) => x.status === 'failed')) {
      await p.call('regenerate', { id: i.id })
      await until(async () => !(await p.call('overview')).job, 'article again')
    }
  }
  const { items, lang } = await p.call('overview')
  if (items.length !== 6 || items.some((i) => i.status !== 'ready')) throw new Error(`articles: ${items.map((i) => i.status)}`)
  for (const b of Object.values(blogs)) b.stop()
  return async () => {
    const db = new DatabaseSync(join(p.data, 'daily_article.sqlite'))
    for (const table of ['items', 'sources']) for (const row of db.prepare(`SELECT id, data FROM ${table}`).all()) {
      let text = row.data
      for (const [k, b] of Object.entries(blogs)) if (text.includes(b.base)) text = text.replaceAll(b.base, `https://${HOST[k]}`).replaceAll('127.0.0.1', HOST[k])
      db.prepare(`UPDATE ${table} SET data = ? WHERE id = ?`).run(text, row.id)
    }
    const put = db.prepare('INSERT INTO kv (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value')
    put.run('discover_interest', JSON.stringify(s.interest))
    put.run('discover', JSON.stringify(discovery(s, lang)))
    db.close()
  }
}

export async function shoot(b, p, s, lang, out) {
  const { items } = await p.call('overview')
  const detail = async (slug) => p.call('item', { id: items.find((i) => i.url.endsWith(`/${slug}`)).id })
  const [ship, coffee, rice] = [await detail('small-batch'), await detail('coffee'), await detail('rice')]
  const card = async (f, page, item) => { await f.locator('#grid > *').filter({ hasText: item.title }).first().click(); await page.waitForTimeout(700); await f.locator('body').evaluate((e) => e.ownerDocument.defaultView.scrollTo(0, 0)) }
  const scene = async (f, page, i) => { await f.locator('body').evaluate((e, n) => e.ownerDocument.defaultView.eval(`loadScene(${n}); $('stage').classList.remove('paused')`), i); await page.waitForTimeout(3200) }
  const grid = async (f) => scrollTo(f.locator('#grid'), 64)
  const frames = (name, item) => item.scenes.map((_, i) => ({ name: `${name}${i}`, w: 1100, h: 900, go: async (f, page) => { await card(f, page, item); await scene(f, page, i) }, clip: (f) => f.locator('#stage').boundingBox() }))
  await take(b, p.base, lang, out, [
    { name: 'list', w: 1100, h: 688 },
    { name: 'read', w: 1100, h: 688, go: (f, page) => card(f, page, rice) },
    { name: 'video', w: 1100, h: 688, go: async (f, page) => { await card(f, page, ship); await scene(f, page, 2) } },
    { name: 'good-read', w: 1100, h: 900, go: (f, page) => card(f, page, coffee), clip: async (f) => { const r = await f.locator('#d-title').boundingBox(); return { x: r.x - 20, y: r.y - 16, width: 620, height: 388 } } },
    { name: 'good-auto', w: 660, h: 700, clip: async (f) => { const r = await f.locator('#list').boundingBox(); return { x: 0, y: r.y, width: 660, height: 412 } } },
    { name: 'step-find', w: 900, h: 562, go: async (f) => { await f.locator('#rediscover').click(); await f.locator('#picks').evaluate((e) => { e.hidden = true }) } },
    { name: 'step-pick', w: 1120, h: 700, go: async (f) => { await f.locator('#rediscover').click(); await f.locator('#pick-list > li').first().waitFor(); await scrollTo(f.locator('#picks'), 24) } },
    { name: 'step-list', w: 900, h: 562, go: grid },
    { name: 'step-save', w: 1000, h: 625, go: (f, page) => card(f, page, coffee) },
    ...frames('scene-a', ship).slice(0, 5), ...frames('scene-b', coffee).slice(0, 5),
  ])
  await frameRow(b, out, 'cover', ['scene-a0', 'scene-b2', 'scene-a4'], { width: 960, height: 600, tall: 288, top: 52 })
  await frameRow(b, out, 'good-video', ['scene-a2', 'scene-b1', 'scene-b3'], { width: 700, height: 438, tall: 196, top: 28 })
}
