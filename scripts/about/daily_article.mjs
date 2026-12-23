import { createServer } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
import { join } from 'node:path'
import { ROOT, readJson } from '../lib.mjs'
import { until } from './rig.mjs'
import { frameRow, scrollTo, take } from './shots.mjs'

const POSTS = readJson(join(ROOT, 'scripts/about/samples/posts.json'))
const HOST = { team: 'team-journal.example', kitchen: 'kitchen-notes.example' }
// What "find blogs" lists in the picture: made-up blogs, the last one posting too often to be ticked.
const FOUND = [
  { host: 'agent-notes.example', days: 2, per_day: 0.17, flags: [] },
  { host: 'paper-tuesday.example', days: 5, per_day: 0.14, flags: [] },
  { host: 'small-models.example', days: 9, per_day: 0.07, flags: [] },
  { host: 'daily-papers.example', days: 0, per_day: 120, flags: ['busy'] },
]

/** Writes or clears one value of the plugin's `kv` table. The plugin reads it on every call. */
function keep(p, key, value) {
  const db = new DatabaseSync(join(p.data, 'daily_article.sqlite'))
  if (value === null) db.prepare('DELETE FROM kv WHERE key = ?').run(key)
  else db.prepare('INSERT INTO kv (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value').run(key, JSON.stringify(value))
  db.close()
}

const found = (s) => ({
  interests: s.find.interests, at: new Date().toISOString(), status: 'done', error: null, dropped: 6,
  candidates: FOUND.map((b, i) => ({ id: `found${i}`, title: s.find.blogs[i].title, url: `https://${b.host}/`, feed_url: `https://${b.host}/feed.xml`, latest_at: new Date(Date.now() - b.days * 864e5).toISOString(), per_day: b.per_day, recent: [], reason: s.find.blogs[i].reason, flags: b.flags, checked: !b.flags.length })),
})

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
  const { items } = await p.call('overview')
  if (items.length !== 6 || items.some((i) => i.status !== 'ready')) throw new Error(`articles: ${items.map((i) => i.status)}`)
  for (const b of Object.values(blogs)) b.stop()
  return async () => {
    const db = new DatabaseSync(join(p.data, 'daily_article.sqlite'))
    for (const table of ['items', 'sources']) for (const row of db.prepare(`SELECT id, data FROM ${table}`).all()) {
      let text = row.data
      for (const [k, b] of Object.entries(blogs)) if (text.includes(b.base)) text = text.replaceAll(b.base, `https://${HOST[k]}`).replaceAll('127.0.0.1', HOST[k])
      db.prepare(`UPDATE ${table} SET data = ? WHERE id = ?`).run(text, row.id)
    }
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
    { name: 'step-add', w: 900, h: 562, go: (f) => f.locator('#url').fill(`https://${HOST.kitchen}/feed`) },
    { name: 'step-list', w: 900, h: 562, go: grid },
    { name: 'step-save', w: 1000, h: 625, go: (f, page) => card(f, page, coffee) },
    ...frames('scene-a', ship).slice(0, 5), ...frames('scene-b', coffee).slice(0, 5),
  ])
  keep(p, 'interests', s.find.interests)
  keep(p, 'research', found(s))
  try {
    await take(b, p.base, lang, out, [{ name: 'step-find', w: 900, h: 562, go: (f) => scrollTo(f.locator('#find'), 16) }])
  } finally {
    keep(p, 'research', null)
    keep(p, 'interests', null)
  }
  await frameRow(b, out, 'cover', ['scene-a0', 'scene-b2', 'scene-a4'], { width: 960, height: 600, tall: 288, top: 52 })
  await frameRow(b, out, 'good-video', ['scene-a2', 'scene-b1', 'scene-b3'], { width: 700, height: 438, tall: 196, top: 28 })
}
