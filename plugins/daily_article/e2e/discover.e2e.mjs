// End-to-end checks of "find blogs from my interests": the plugin's own screen in WebKit, a fake model and fake blogs on 127.0.0.1.
// Needs a debug build in the repo's target/ (where build.mjs builds too) and a tting-task-manager checkout with
// Playwright (TTM_APP, as for scripts/about):
//   (cd plugins/daily_article && CARGO_TARGET_DIR=../../target cargo build) && TTM_APP=../tting-task-manager/apps node --test plugins/daily_article/e2e/*.e2e.mjs
import { after, before, test } from 'node:test'
import assert from 'node:assert/strict'
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { start, until } from '../../../scripts/about/rig.mjs'
import { launch } from '../../../scripts/about/shots.mjs'

const PLUGIN = join(dirname(fileURLToPath(import.meta.url)), '..')
const BIN = process.env.DAILY_ARTICLE_BIN ?? join(PLUGIN, '..', '..', 'target', 'debug', 'daily_article')
const KO = JSON.parse(readFileSync(join(PLUGIN, 'locales', 'ko.json'), 'utf8'))
const ko = (key) => key.split('.').reduce((o, k) => o?.[k], KO)
const INTEREST = 'AI agent 개발자, 트렌드와 최신 논문'
const DAY = 864e5
const NOW = Date.now()
const temps = []
let browser

/** The plugin as a bundle: the files of plugins/daily_article and the debug binary in bin/. */
function bundle() {
  const dir = mkdtempSync(join(tmpdir(), 'daily-article-e2e-'))
  temps.push(dir)
  for (const name of ['plugin.json', 'ui', 'locales', 'migrations', 'skills']) cpSync(join(PLUGIN, name), join(dir, name), { recursive: true })
  mkdirSync(join(dir, 'bin'))
  cpSync(BIN, join(dir, 'bin', 'daily_article'))
  return dir
}

/** One made-up site: `routes(base)` maps a path to { type, body }. Counts the requests of each path. */
async function site(routes) {
  const hits = {}
  let table = {}
  const server = createServer((req, res) => {
    const path = req.url.split('?')[0]
    hits[path] = (hits[path] ?? 0) + 1
    const r = table[path]
    if (!r) { res.statusCode = 404; res.end('not found'); return }
    res.setHeader('content-type', r.type)
    res.end(r.body)
  })
  await new Promise((r) => server.listen(0, '127.0.0.1', r))
  const base = `http://127.0.0.1:${server.address().port}`
  table = routes(base)
  return { base, hits, stop: () => server.close() }
}

const html = (title, head = '') => ({ type: 'text/html; charset=utf-8', body: `<html><head><title>${title}</title>${head}</head><body><h1>${title}</h1><p>Home page</p></body></html>` })
const rss = (title, link, posts) => ({
  type: 'application/rss+xml; charset=utf-8',
  body: `<?xml version="1.0"?><rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel><title>${title}</title><link>${link}</link><description>e2e</description>${posts.map((p) => `<item><title>${p.title}</title><link>${p.url}</link><guid>${p.url}</guid><pubDate>${new Date(p.at).toUTCString()}</pubDate><content:encoded><![CDATA[<p>${`${p.title}. A paragraph long enough to be the text of the post without opening its page. `.repeat(12)}</p>]]></content:encoded></item>`).join('')}</channel></rss>`,
})
const posts = (base, name, times) => times.map((at, i) => ({ title: `${name} ${i + 1}`, url: `${base}/posts/${name.toLowerCase().replaceAll(' ', '-')}-${i + 1}`, at }))

/** The blogs a person interested in AI agents might be pointed to, each a case the check has to tell apart. */
async function web() {
  const agents = await site((b) => ({ '/': html('Agent Loop Notes', '<link rel="alternate" type="application/rss+xml" href="/rss.xml">'), '/rss.xml': rss('Agent Loop Notes', `${b}/`, posts(b, 'Agent loop', [1, 3, 5, 7, 9, 11].map((d) => NOW - d * DAY))) }))
  const papers = await site((b) => ({ '/rss/cs.MA': rss('Paper Firehose', `${b}/`, posts(b, 'Paper', Array.from({ length: 30 }, (_, i) => NOW - (i + 1) * 15 * 60e3))) }))
  const quiet = await site((b) => ({ '/': html('Quiet Garden'), '/feed.xml': rss('Quiet Garden', `${b}/`, posts(b, 'Quiet', [400, 420, 440].map((d) => NOW - d * DAY))) }))
  const mirror = await site((b) => ({ '/mirror.xml': rss('Lab Notes (copy)', 'https://lab-notes.example/', posts(b, 'Lab note', [1, 2, 4].map((d) => NOW - d * DAY))) }))
  const nofeed = await site(() => ({ '/': html('No Feed Here') }))
  const gone = await site(() => ({}))
  gone.stop()
  const sites = { agents, papers, quiet, mirror, nofeed, gone }
  const suggestions = [
    { name: 'Agent Loop Notes', url: `${agents.base}/` },
    { name: 'Paper Firehose', url: `${papers.base}/rss/cs.MA` },
    { name: 'Quiet Garden', url: `${quiet.base}/` },
    { name: 'Lab Notes', url: `${mirror.base}/mirror.xml` },
    { name: 'No Feed Here', url: `${nofeed.base}/` },
    { name: 'Gone', url: `${gone.base}/` },
    { name: 'Agent Loop Notes feed', url: `${agents.base}/rss.xml` },
  ].map((s) => ({ ...s, covers: 'agents', fits: 'AI agent' }))
  return { sites, suggestions, stop: () => Object.values(sites).forEach((s) => s.stop()) }
}

/** host.model_json in place of the app: stage 1 (sources), stage 3 (ranked) and the article writer (scenes). */
function fakeModel({ suggest, write = 0 }) {
  const calls = { suggest: [], rank: [], write: 0 }
  const answer = async (params) => {
    const input = JSON.parse(params.input)
    const props = params.schema?.properties ?? {}
    if (props.sources) {
      calls.suggest.push(input)
      await new Promise((r) => setTimeout(r, 1200))
      return suggest instanceof Error ? { error: { code: -32000, message: suggest.message } } : { result: { value: { sources: suggest } } }
    }
    if (props.ranked) {
      calls.rank.push(input)
      const ranked = [...input.feeds].reverse().map((f) => ({ id: f.id, reason: `${f.feed_title}: ${f.recent_titles[0]}` }))
      return { result: { value: { ranked } } }
    }
    if (props.scenes) {
      calls.write++
      await new Promise((r) => setTimeout(r, write))
      const scene = (n) => ({ narration: `Scene ${n}`, diagram: { kind: n ? 'list' : 'title', heading: `H${n}`, left: '', right: '', items: [{ label: 'a', detail: 'b', value: '', side: '' }] } })
      return { result: { value: { title: `Short: ${input.title}`, summary: ['one', 'two', 'three'], article: 'Body', scenes: [0, 1, 2].map(scene) } } }
    }
    return { error: { code: -32601, message: 'unexpected model call' } }
  }
  return { calls, answer }
}

async function open(model) {
  const p = await start('daily_article', 'ko', {
    dir: bundle(),
    data: mkdtempSync(join(tmpdir(), 'daily-article-e2e-data-')),
    config: { max_shorts: 10, voice: false },
    host: { 'host.model_json': model.answer, 'host.run': async () => ({ result: { code: 1, stdout: '', stderr: 'not installed' } }) },
  })
  const page = await browser.newPage({ viewport: { width: 1100, height: 1000 }, locale: 'ko-KR' })
  await page.goto(`${p.base}/?theme=light`)
  const f = page.frameLocator('#f')
  await f.locator('main').waitFor()
  return { p, page, f, close: async () => { await page.close(); p.stop() } }
}

const idle = (p) => until(async () => { const o = await p.call('overview'); return !o.job && !o.discover.job && o.items.every((i) => !['queued', 'working'].includes(i.status)) && o }, 'idle', 60_000)
const row = (f, name) => f.locator('#pick-list > li').filter({ hasText: name })

before(async () => { browser = await launch() })
after(async () => {
  await browser?.close()
  for (const d of temps) rmSync(d, { recursive: true, force: true })
})

test('first use: interests come first, found feeds are checked, only the picked ones go in, one fetch', async () => {
  const w = await web()
  const model = fakeModel({ suggest: w.suggestions })
  const { p, f, close } = await open(model)
  try {
    // E1. No blog yet: the interest box is the first thing, the address box is still there below it.
    await f.locator('#interest').waitFor()
    await f.locator('#url').waitFor()
    assert.ok((await f.locator('#interest').boundingBox()).y < (await f.locator('#url').boundingBox()).y)
    assert.equal(await f.locator('#rediscover').isVisible(), false)

    // E2. Interests in, find: the stage shows while it works, then the checked feeds with date, rate and reason.
    await f.locator('#interest').fill(INTEREST)
    await f.locator('#discover-btn').click()
    await f.locator('#discover-status').filter({ hasText: ko('ui.discover_suggest') }).waitFor()
    await until(async () => (await f.locator('#pick-list > li').count()) === 4, 'four checked feeds', 60_000)
    assert.equal(model.calls.suggest[0].interests, INTEREST)
    for (const name of ['Agent Loop Notes', 'Paper Firehose', 'Quiet Garden', 'Lab Notes (copy)']) {
      const text = await row(f, name).innerText()
      assert.match(text, new RegExp(ko('ui.last_post').replace('{date}', '.+')), `${name}: last post date`)
    }
    assert.match(await row(f, 'Paper Firehose').innerText(), /30/)
    assert.match(await row(f, 'Agent Loop Notes').innerText(), /Agent Loop Notes: Agent loop 1/)
    for (const gone of ['No Feed Here', 'Gone']) assert.equal(await row(f, gone).count(), 0, `${gone} is not a candidate`)
    // Stage 3 saw only the feeds that answered, with their own recent titles.
    const ranked = model.calls.rank[0].feeds
    assert.deepEqual(ranked.map((x) => x.feed_title).sort(), ['Agent Loop Notes', 'Lab Notes (copy)', 'Paper Firehose', 'Quiet Garden'])
    assert.deepEqual(ranked.find((x) => x.feed_title === 'Quiet Garden').recent_titles, ['Quiet 1', 'Quiet 2', 'Quiet 3'])

    // E3. Checked by default only when recent and not more posts a day than shorts per fetch; marks and reasons shown.
    const box = (name) => row(f, name).locator('input[type=checkbox]')
    assert.equal(await box('Agent Loop Notes').isChecked(), true)
    assert.equal(await box('Lab Notes (copy)').isChecked(), true)
    assert.equal(await box('Paper Firehose').isChecked(), false)
    assert.equal(await box('Quiet Garden').isChecked(), false)
    assert.match(await row(f, 'Paper Firehose').innerText(), new RegExp(ko('ui.flag_busy')))
    assert.match(await row(f, 'Quiet Garden').innerText(), new RegExp(ko('ui.flag_dormant')))
    assert.match(await row(f, 'Lab Notes (copy)').innerText(), new RegExp(ko('ui.flag_mirror')))
    assert.match(await row(f, 'Quiet Garden').innerText(), new RegExp(ko('ui.why_dormant')))

    // E4. Change the picks, add them in one go: only those become blogs, and the feeds are fetched once.
    await box('Lab Notes (copy)').uncheck()
    await box('Quiet Garden').check()
    assert.match(await f.locator('#add-picks').innerText(), /2/)
    const before = { agents: w.sites.agents.hits['/rss.xml'] ?? 0, quiet: w.sites.quiet.hits['/feed.xml'] ?? 0, papers: w.sites.papers.hits['/rss/cs.MA'] ?? 0, mirror: w.sites.mirror.hits['/mirror.xml'] ?? 0 }
    await f.locator('#add-picks').click()
    await until(async () => (await f.locator('#sources > li').count()) === 2, 'two blogs')
    const o = await idle(p)
    assert.deepEqual(o.sources.map((s) => s.title).sort(), ['Agent Loop Notes', 'Quiet Garden'])
    assert.equal(w.sites.agents.hits['/rss.xml'] - before.agents, 1, 'one fetch of the first blog')
    assert.equal(w.sites.quiet.hits['/feed.xml'] - before.quiet, 1, 'one fetch of the second blog')
    assert.equal((w.sites.papers.hits['/rss/cs.MA'] ?? 0) - before.papers, 0, 'unpicked feeds are not fetched')
    assert.equal((w.sites.mirror.hits['/mirror.xml'] ?? 0) - before.mirror, 0, 'unpicked feeds are not fetched')
    assert.equal(model.calls.write, 9, 'every new post of the two blogs became a short')

    // E6. A blog without a new post for over 180 days is marked, nothing more.
    const quietRow = f.locator('#sources > li').filter({ hasText: 'Quiet Garden' })
    assert.match(await quietRow.innerText(), new RegExp(ko('ui.flag_dormant')))
    assert.equal(await f.locator('#sources > li').filter({ hasText: 'Agent Loop Notes' }).filter({ hasText: ko('ui.flag_dormant') }).count(), 0)

    // E5. With blogs, the box is behind "find more": it opens with the saved interests, and followed blogs are never candidates.
    assert.equal(await f.locator('#discover').isVisible(), false)
    await f.locator('#rediscover').click()
    assert.equal(await f.locator('#interest').inputValue(), INTEREST)
    for (const name of ['Agent Loop Notes', 'Quiet Garden']) assert.equal(await row(f, name).count(), 0)
    await f.locator('#discover-btn').click()
    await until(async () => model.calls.rank.length === 2 && !(await p.call('overview')).discover.job, 'second search', 60_000)
    await until(async () => (await f.locator('#pick-list > li').count()) === 2, 'two candidates left')
    for (const name of ['Agent Loop Notes', 'Quiet Garden']) assert.equal(await row(f, name).count(), 0, `${name} is already followed`)
    assert.equal(model.calls.suggest[1].following.length, 2, 'the model is told what is followed')
  } finally {
    await close()
    w.stop()
  }
})

test('a failed search shows its reason in the language of the screen', async () => {
  const model = fakeModel({ suggest: new Error('model unavailable') })
  const { f, close } = await open(model)
  try {
    await f.locator('#interest').fill(INTEREST)
    await f.locator('#discover-btn').click()
    await f.locator('#discover-error').filter({ hasText: ko('error.discover_model') }).waitFor({ timeout: 30_000 })
    assert.equal(await f.locator('#pick-list > li').count(), 0)
  } finally {
    await close()
  }
})

test('while a fetch runs: the search still runs, and picks added then are fetched once it ends', async () => {
  const w = await web()
  const model = fakeModel({ suggest: w.suggestions, write: 1500 })
  const { p, f, close } = await open(model)
  try {
    // One blog added by its address, the way the box below the search does it: its fetch starts at once.
    await f.locator('#url').fill(`${w.sites.agents.base}/`)
    await f.locator('#add-btn').click()
    await until(async () => (await p.call('overview')).job?.kind === 'fetch', 'fetch running')
    await f.locator('#rediscover').click()
    await f.locator('#interest').fill(INTEREST)
    await f.locator('#discover-btn').click()
    await until(async () => (await f.locator('#pick-list > li').count()) === 3, 'candidates while fetching', 60_000)
    assert.equal((await p.call('overview')).job?.kind, 'fetch', 'the fetch is still running')
    await row(f, 'Quiet Garden').locator('input[type=checkbox]').check()
    await row(f, 'Lab Notes (copy)').locator('input[type=checkbox]').uncheck()
    const quietBefore = w.sites.quiet.hits['/feed.xml'] ?? 0
    await f.locator('#add-picks').click()
    await f.locator('#add-note').filter({ hasText: ko('ui.fetch_later') }).waitFor()
    assert.equal((w.sites.quiet.hits['/feed.xml'] ?? 0) - quietBefore, 0, 'not fetched while the first fetch runs')
    await until(async () => (w.sites.quiet.hits['/feed.xml'] ?? 0) - quietBefore === 1, 'fetched after the first fetch', 90_000)
    const o = await idle(p)
    assert.deepEqual(o.sources.map((s) => s.title).sort(), ['Agent Loop Notes', 'Quiet Garden'])
    assert.equal((w.sites.quiet.hits['/feed.xml'] ?? 0) - quietBefore, 1, 'exactly one more fetch')
  } finally {
    await close()
    w.stop()
  }
})
