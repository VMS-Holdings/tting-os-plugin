#!/usr/bin/env node
// Builds registry.json from the published plugin releases, signs it with minisign and publishes registry-v<n>.
// Only plugins that pass the i18n gate today are listed; released plugins that fail it (or were removed) go to delisted[].
// Usage: node scripts/build-registry.mjs [--dry-run] [--out dist/registry]
//   env REGISTRY_MINISIGN_KEY  minisign secret key file contents (created with `minisign -G -W`). Never printed.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { ROOT, languages, pluginIds, readJson, flatten, releaseNotes, semverCmp, parseArgs, isMain } from './lib.mjs'
import { gate } from './i18n-gate.mjs'

const TAG_RE = /^([a-z][a-z0-9_]{1,40})-v(\d+\.\d+\.\d+)$/
/** The introduction of a plugin is released apart from its bundles: `<id>-about-v<n>`, one pack per language (scripts/about/). */
const ABOUT_TAG_RE = /^([a-z][a-z0-9_]{1,40})-about-v(\d+)$/
const ABOUT_ASSET_RE = /^([a-z][a-z0-9_]{1,40})-about-([A-Za-z-]+)\.tar\.gz$/
const ASSET_RE = /^([a-z][a-z0-9_]{1,40})-(\d+\.\d+\.\d+)-([a-z0-9-]+)\.tar\.gz$/

/** Localized text of a "$t:key" manifest field for every required language. */
export function localized(pluginDir, value, langs) {
  if (typeof value !== 'string' || !value.startsWith('$t:')) return null
  const key = value.slice(3)
  const out = {}
  for (const lang of langs.required) out[lang] = flatten(readJson(join(pluginDir, 'locales', `${lang}.json`)))[key]
  return out
}

/**
 * Pure part, so it can be tested without GitHub.
 * releases: [{ tag, publishedAt, assets: [{ name, url, size, sha256 }] }]
 * manifestAt(id, version) -> plugin.json as it was at that release
 */
export function buildRegistry({ repo, serial, now, releases, gateResult, pluginsDir, langs, manifestAt }) {
  const downloads = `https://github.com/${repo}/releases/download/`
  const versionsById = new Map()
  for (const r of releases) {
    const t = TAG_RE.exec(r.tag)
    if (!t) continue
    const [, id, version] = t
    const assets = {}
    for (const a of r.assets) {
      const m = ASSET_RE.exec(a.name)
      if (!m || m[1] !== id || m[2] !== version || !a.sha256) continue
      if (!a.url.startsWith(downloads)) throw new Error(`${a.name}: ${a.url} is not a release of ${repo}, so the app would refuse it`)
      assets[m[3]] = { url: a.url, sha256: a.sha256, size: a.size }
    }
    if (!Object.keys(assets).length) continue
    const man = manifestAt(id, version)
    if (!versionsById.has(id)) versionsById.set(id, [])
    const notes = releaseNotes(join(pluginsDir, id), version)
    versionsById.get(id).push({
      version,
      manifestVersion: man.manifestVersion,
      minAppVersion: man.minAppVersion,
      ...(r.publishedAt ? { releasedAt: r.publishedAt } : {}),
      ...(notes ? { notes } : {}),
      assets,
    })
  }

  const aboutById = new Map()
  for (const r of releases) {
    const t = ABOUT_TAG_RE.exec(r.tag)
    if (!t) continue
    const [, id, n] = t
    const packs = {}
    for (const a of r.assets) {
      const m = ABOUT_ASSET_RE.exec(a.name)
      if (!m || m[1] !== id || !a.sha256) continue
      if (!a.url.startsWith(downloads)) throw new Error(`${a.name}: ${a.url} is not a release of ${repo}, so the app would refuse it`)
      packs[m[2]] = { url: a.url, sha256: a.sha256, size: a.size }
    }
    const complete = langs.required.every((l) => packs[l])
    if (complete && Number(n) > (aboutById.get(id)?.version ?? 0)) aboutById.set(id, { version: Number(n), packs })
  }

  const passed = new Set(gateResult.passed)
  const failed = new Map(gateResult.failed.map((f) => [f.id, f.reasons]))
  const present = new Set(pluginIds(pluginsDir))
  const plugins = []
  const delisted = []
  for (const [id, versions] of [...versionsById.entries()].sort(([a], [b]) => a.localeCompare(b))) {
    if (!present.has(id)) { delisted.push({ id, reason: 'removed' }); continue }
    if (!passed.has(id)) { delisted.push({ id, reason: failed.has(id) ? 'i18n' : 'unchecked' }); continue }
    const dir = join(pluginsDir, id)
    const m = readJson(join(dir, 'plugin.json'))
    versions.sort((a, b) => semverCmp(b.version, a.version))
    plugins.push({
      id,
      channel: m.channel ?? 'stable',
      category: m.category ?? 'other',
      publisher: m.publisher,
      name: localized(dir, m.name, langs),
      description: localized(dir, m.description, langs),
      ...(aboutById.has(id) ? { about: aboutById.get(id) } : {}),
      versions,
    })
  }
  return { schema: 1, serial, generated_at: now, repo, languages: langs.required, plugins, delisted }
}

/** Registry content without the fields that change on every build, to decide whether a new serial is needed. */
export const comparable = (r) => JSON.stringify({ ...r, serial: 0, generated_at: '' })

function gh(args, opts = {}) {
  const r = spawnSync('gh', args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, ...opts })
  if (r.status !== 0) throw new Error(`gh ${args[0]} ${args[1] ?? ''} failed: ${r.stderr}`)
  return r.stdout
}

/** This repository's `owner/name` on GitHub. The app accepts a registry only when `repo` and the asset URLs carry the name it is set to. */
export function currentRepo(env = process.env) {
  return env.GITHUB_REPOSITORY ?? gh(['repo', 'view', '--json', 'nameWithOwner', '-q', '.nameWithOwner'], { cwd: ROOT }).trim()
}

function listReleases(repo) {
  const pages = JSON.parse(gh(['api', '--paginate', '--slurp', `repos/${repo}/releases?per_page=100`]))
  return pages.flat().map((r) => ({
    tag: r.tag_name,
    publishedAt: r.published_at,
    assets: r.assets.map((a) => ({ name: a.name, url: a.browser_download_url, size: a.size, digest: a.digest })),
  }))
}

/** sha256 of each bundle: the asset digest GitHub reports, else the uploaded .sha256 file. */
function withSha256(repo, releases) {
  const tmp = mkdtempSync(join(tmpdir(), 'registry-'))
  try {
    for (const r of releases) {
      if (!TAG_RE.test(r.tag) && !ABOUT_TAG_RE.test(r.tag)) continue
      for (const a of r.assets) {
        if (!a.name.endsWith('.tar.gz')) continue
        if (a.digest?.startsWith('sha256:')) { a.sha256 = a.digest.slice(7); continue }
        const side = r.assets.find((x) => x.name === `${a.name}.sha256`)
        if (!side) continue
        gh(['release', 'download', r.tag, '-R', repo, '-p', side.name, '-D', tmp, '--clobber'])
        a.sha256 = readFileSync(join(tmp, side.name), 'utf8').trim().split(/\s+/)[0]
      }
    }
  } finally { rmSync(tmp, { recursive: true, force: true }) }
  return releases
}

function manifestAtTag(id, version) {
  const r = spawnSync('git', ['show', `${id}-v${version}:plugins/${id}/plugin.json`], { cwd: ROOT, encoding: 'utf8' })
  if (r.status === 0) return JSON.parse(r.stdout)
  return readJson(join(ROOT, 'plugins', id, 'plugin.json'))
}

function previousRegistry(repo, releases) {
  const serials = releases.map((r) => /^registry-v(\d+)$/.exec(r.tag)).filter(Boolean).map((m) => Number(m[1]))
  if (!serials.length) return { serial: 0, registry: null }
  const serial = Math.max(...serials)
  const tmp = mkdtempSync(join(tmpdir(), 'registry-prev-'))
  try {
    gh(['release', 'download', `registry-v${serial}`, '-R', repo, '-p', 'registry.json', '-D', tmp])
    return { serial, registry: readJson(join(tmp, 'registry.json')) }
  } finally { rmSync(tmp, { recursive: true, force: true }) }
}

function sign(file, keyText) {
  const dir = mkdtempSync(join(tmpdir(), 'minisign-'))
  const keyFile = join(dir, 'registry.key')
  try {
    writeFileSync(keyFile, keyText, { mode: 0o600 })
    const r = spawnSync('minisign', ['-S', '-s', keyFile, '-m', file, '-x', `${file}.minisig`, '-t', 'tting-task-manager plugin registry'], { encoding: 'utf8' })
    if (r.status !== 0) throw new Error('minisign failed (the key must be created with `minisign -G -W`)')
  } finally { rmSync(dir, { recursive: true, force: true }) }
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const repo = currentRepo()
  const out = args.out ?? join(ROOT, 'dist', 'registry')
  const langs = languages()
  const releases = withSha256(repo, listReleases(repo))
  const prev = previousRegistry(repo, releases)
  const registry = buildRegistry({
    repo,
    serial: prev.serial + 1,
    now: new Date().toISOString(),
    releases,
    gateResult: gate(pluginIds()),
    pluginsDir: join(ROOT, 'plugins'),
    langs,
    manifestAt: manifestAtTag,
  })
  mkdirSync(out, { recursive: true })
  const file = join(out, 'registry.json')
  writeFileSync(file, JSON.stringify(registry, null, 2) + '\n')
  for (const d of registry.delisted) console.log(`::warning::${d.id} is delisted (${d.reason})`)

  if (prev.registry && comparable(prev.registry) === comparable(registry)) {
    console.log(`[registry] unchanged since registry-v${prev.serial}; nothing to publish`)
    process.exit(0)
  }
  if (args['dry-run']) { console.log(`[registry] dry run: ${file}`); process.exit(0) }
  const key = process.env.REGISTRY_MINISIGN_KEY
  if (!key) {
    console.log('::warning::REGISTRY_MINISIGN_KEY is not set. tting-task-manager only trusts a signed registry, so nothing was published. See SECURITY.md "Registry signing key".')
    process.exit(0)
  }
  sign(file, key)
  if (!existsSync(`${file}.minisig`)) throw new Error('signature was not written')
  gh(['release', 'create', `registry-v${registry.serial}`, file, `${file}.minisig`, '-R', repo,
    '--title', `registry ${registry.serial}`, '--notes', `Plugin registry serial ${registry.serial}. Verify with registry/public-key.txt.`, '--latest'])
  console.log(`[registry] published registry-v${registry.serial}: ${registry.plugins.length} plugins, ${registry.delisted.length} delisted`)
}
