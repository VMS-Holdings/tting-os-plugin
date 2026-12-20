import { test } from 'node:test'
import assert from 'node:assert/strict'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { cpSync, mkdtempSync, existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { parseMessage, signature } from '../icu.mjs'
import { gate, htmlLiterals } from '../i18n-gate.mjs'
import { verifyPlugin, VIEW_SLOTS, APP_SCOPES, APP_ACTIONS } from '../verify-plugin.mjs'
import { buildRegistry, comparable, currentRepo } from '../build-registry.mjs'
import { plan } from '../plan-release.mjs'
import { groupAssets } from '../publish.mjs'
import { packagePlugin } from '../package.mjs'
import { languages, readJson } from '../lib.mjs'

const HERE = dirname(fileURLToPath(import.meta.url))
const FIX = join(HERE, 'fixtures')
const PLUGINS = join(FIX, 'plugins')

test('icu: argument names, plural selectors and quoting', () => {
  const { args } = parseMessage("{count, plural, one {# file in {folder}} other {# files}} '{not}' it''s")
  assert.deepEqual([...args.keys()].sort(), ['count', 'folder'])
  assert.deepEqual(args.get('count').selectors[0], ['one', 'other'])
  assert.equal(signature('Hello {name}, {n, number}'), 'n:number,name')
  assert.throws(() => parseMessage('{count, plural, one {x}}'), /other/)
  assert.throws(() => parseMessage('broken {name'), /unclosed|expected/)
})

test('gate: a complete plugin passes in all seven languages', () => {
  const r = gate(['good'], { pluginsDir: PLUGINS, root: FIX })
  assert.deepEqual(r.failed, [])
  assert.deepEqual(r.passed, ['good'])
  assert.equal(r.languages.length, 7)
})

test('gate: a missing language, placeholder drift, manifest literal and static HTML text fail', () => {
  const r = gate(['missing_ko', 'bad_placeholder', 'literal_manifest', 'html_literal'], { pluginsDir: PLUGINS, root: FIX })
  assert.deepEqual(r.passed, [])
  const why = Object.fromEntries(r.failed.map((f) => [f.id, f.reasons.join('\n')]))
  assert.match(why.missing_ko, /missing locales\/ko\.json/)
  assert.match(why.bad_placeholder, /fr: "notice\.done" placeholders differ/)
  assert.match(why.literal_manifest, /plugin\.json description must be "\$t:<key>"/)
  assert.match(why.html_literal, /ui\/index\.html: static text/)
})

test('gate: html literal detection ignores scripts, styles and markup', () => {
  assert.deepEqual(htmlLiterals('<div data-i18n="a"></div><script>const x = "Hello"</script><style>.a{}</style>'), [])
  assert.deepEqual(htmlLiterals('<p>Hello</p>'), ['Hello'])
})

test('verify: a complete manifest is valid and bad manifests are reported', () => {
  assert.deepEqual(verifyPlugin(join(PLUGINS, 'good'), 'good'), [])
  assert.ok(verifyPlugin(join(PLUGINS, 'good'), 'other').some((e) => /folder name/.test(e)))
})

test('verify: views and app permissions follow the tting-task-manager manifest', () => {
  const dir = mkdtempSync(join(tmpdir(), 'views-'))
  try {
    cpSync(join(PLUGINS, 'good'), join(dir, 'good'), { recursive: true })
    const file = join(dir, 'good', 'plugin.json')
    const base = readJson(file)
    const write = (patch) => writeFileSync(file, JSON.stringify({ ...base, ...patch }))
    write({ contributes: { views: [{ slot: 'tasks.view', id: 'folder', label: '$t:name', entry: 'ui/index.html' }] }, permissions: { ...base.permissions, app: ['tasks:read', 'app.finish'] } })
    assert.deepEqual(verifyPlugin(join(dir, 'good'), 'good'), [])
    write({ contributes: { views: [{ slot: 'tasks.view', id: 'Bad', label: '$t:name', entry: '../x.html', replaces: 'list' }] }, permissions: { ...base.permissions, app: ['settings:write'] } })
    const errors = verifyPlugin(join(dir, 'good'), 'good').join('\n')
    assert.match(errors, /permissions\.app: unknown "settings:write"/)
    assert.match(errors, /\.id is invalid/)
    assert.match(errors, /\.entry must be/)
    assert.match(errors, /\.replaces must be/)
    write({ contributes: { views: [{ slot: 'tasks.view', id: 'folder', label: 'Folders', entry: 'ui/index.html' }] } })
    const r = gate(['good'], { pluginsDir: dir, root: FIX })
    assert.match(r.failed[0]?.reasons.join('\n') ?? '', /contributes\.views\[0\]\.label/)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('verify: the six view slots and every app scope and action of tting-task-manager are accepted', () => {
  assert.deepEqual(VIEW_SLOTS, ['tasks.view', 'today.view', 'people.view', 'note.view', 'graph.view', 'trigger.view'])
  assert.equal(APP_SCOPES.length, 15)
  assert.equal(APP_ACTIONS.length, 12)
  const dir = mkdtempSync(join(tmpdir(), 'slots-'))
  try {
    cpSync(join(PLUGINS, 'good'), join(dir, 'good'), { recursive: true })
    const file = join(dir, 'good', 'plugin.json')
    const base = readJson(file)
    const write = (patch) => writeFileSync(file, JSON.stringify({ ...base, ...patch }))
    const view = (slot, i) => ({ slot, id: `v${i}`, label: '$t:name', entry: 'ui/index.html' })
    write({ contributes: { views: VIEW_SLOTS.map(view) }, permissions: { ...base.permissions, app: [...APP_SCOPES, ...APP_ACTIONS] } })
    assert.deepEqual(verifyPlugin(join(dir, 'good'), 'good'), [])
    write({ contributes: { views: [view('mail.view', 0)] } })
    assert.match(verifyPlugin(join(dir, 'good'), 'good').join('\n'), /\.slot must be one of tasks\.view, today\.view, people\.view, note\.view, graph\.view, trigger\.view/)
    write({ menu: { label: '$t:menu' } })
    assert.match(verifyPlugin(join(dir, 'good'), 'good').join('\n'), /menu needs section and label/)
    write({ menu: null })
    assert.deepEqual(verifyPlugin(join(dir, 'good'), 'good'), [])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('plan: only passing plugins with an untagged version are built, once per platform', () => {
  const m = plan({ passed: ['good'], failed: [{ id: 'missing_ko', reasons: [] }] }, () => false, PLUGINS)
  assert.deepEqual(m.include.map((e) => [e.id, e.platform]), [['good', 'any']])
  assert.deepEqual(plan({ passed: ['good'], failed: [] }, () => true, PLUGINS).include, [])
})

test('publish: assets are grouped by plugin version', () => {
  const g = groupAssets(['good-any/good-0.1.0-any.tar.gz', 'good-any/good-0.1.0-any.tar.gz.sha256', 'x/readme.txt'])
  assert.deepEqual(g, [{ id: 'good', version: '0.1.0', files: ['good-any/good-0.1.0-any.tar.gz', 'good-any/good-0.1.0-any.tar.gz.sha256'] }])
})

test('registry: lists passing plugins, delists failing or removed ones', () => {
  const langs = languages(FIX)
  const asset = (id) => ({ name: `${id}-0.1.0-any.tar.gz`, url: `https://github.com/o/r/releases/download/${id}-v0.1.0/${id}-0.1.0-any.tar.gz`, size: 10, sha256: 'a'.repeat(64) })
  const releases = [
    { tag: 'good-v0.1.0', assets: [asset('good')] },
    { tag: 'missing_ko-v0.1.0', assets: [asset('missing_ko')] },
    { tag: 'gone-v0.1.0', assets: [asset('gone')] },
    { tag: 'registry-v3', assets: [] },
  ]
  const gateResult = gate(['good', 'missing_ko'], { pluginsDir: PLUGINS, root: FIX })
  const reg = buildRegistry({
    repo: 'o/r', serial: 4, now: '2026-12-13T00:00:00Z', releases, gateResult, pluginsDir: PLUGINS, langs,
    manifestAt: (id) => readJson(join(PLUGINS, existsSync(join(PLUGINS, id)) ? id : 'good', 'plugin.json')),
  })
  assert.deepEqual(reg.plugins.map((p) => p.id), ['good'])
  assert.equal(reg.plugins[0].name.ko, '예제')
  assert.equal(reg.plugins[0].versions[0].assets.any.sha256, 'a'.repeat(64))
  assert.deepEqual(reg.delisted, [{ id: 'gone', reason: 'removed' }, { id: 'missing_ko', reason: 'i18n' }])
  assert.equal(comparable(reg), comparable({ ...reg, serial: 9, generated_at: 'later' }))
})

test('registry: repo and asset URLs carry the name the repository has now', () => {
  assert.equal(currentRepo({ GITHUB_REPOSITORY: 'o/before-rename' }), 'o/before-rename')
  const langs = languages(FIX)
  const gateResult = gate(['good'], { pluginsDir: PLUGINS, root: FIX })
  const build = (repo, urlRepo) => buildRegistry({
    repo, serial: 1, now: '2026-12-20T00:00:00Z', gateResult, pluginsDir: PLUGINS, langs,
    releases: [{ tag: 'good-v0.1.0', assets: [{ name: 'good-0.1.0-any.tar.gz', url: `https://github.com/${urlRepo}/releases/download/good-v0.1.0/good-0.1.0-any.tar.gz`, size: 10, sha256: 'a'.repeat(64) }] }],
    manifestAt: () => readJson(join(PLUGINS, 'good', 'plugin.json')),
  })
  const reg = build('o/before-rename', 'o/before-rename')
  assert.equal(reg.repo, 'o/before-rename')
  assert.ok(reg.plugins[0].versions[0].assets.any.url.startsWith('https://github.com/o/before-rename/releases/download/'))
  assert.throws(() => build('o/before-rename', 'o/after-rename'), /is not a release of o\/before-rename/)
})

test('package: builds a tar.gz with a matching sha256 file', () => {
  const out = mkdtempSync(join(tmpdir(), 'pkg-'))
  try {
    const r = packagePlugin('good', 'any', { out, pluginsDir: PLUGINS })
    assert.ok(existsSync(r.file))
    assert.equal(readFileSync(`${r.file}.sha256`, 'utf8').split(/\s+/)[0], r.sha256)
    assert.throws(() => packagePlugin('good', 'windows-x64', { out, pluginsDir: PLUGINS }), /does not target/)
  } finally { rmSync(out, { recursive: true, force: true }) }
})
