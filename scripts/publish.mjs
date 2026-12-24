#!/usr/bin/env node
// Uploads the bundles built by the release workflow: one GitHub release per plugin version, never marked Latest.
// Usage: node scripts/publish.mjs <artifacts-dir>   (expects <dir>/<anything>/<id>-<ver>-<platform>.tar.gz[.sha256])
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { ROOT, readJson, releaseNotes, walk, parseArgs, isMain } from './lib.mjs'

const gh = (args) => spawnSync('gh', args, { encoding: 'utf8' })

export function groupAssets(files) {
  const byId = new Map()
  for (const f of files) {
    const m = /(?:^|\/)([a-z][a-z0-9_]{1,40})-(\d+\.\d+\.\d+)-([a-z0-9-]+)\.tar\.gz(\.sha256)?$/.exec(f)
    if (!m) continue
    const key = `${m[1]}@${m[2]}`
    if (!byId.has(key)) byId.set(key, { id: m[1], version: m[2], files: [] })
    byId.get(key).files.push(f)
  }
  return [...byId.values()]
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const dir = args._[0] ?? join(ROOT, 'dist')
  const sha = process.env.GITHUB_SHA
  for (const g of groupAssets(walk(dir))) {
    const manifest = readJson(join(ROOT, 'plugins', g.id, 'plugin.json'))
    if (manifest.version !== g.version) throw new Error(`${g.id}: built ${g.version} but plugin.json says ${manifest.version}`)
    const notes = releaseNotes(join(ROOT, 'plugins', g.id), g.version)
    if (!notes) throw new Error(`${g.id}: CHANGELOG.md has no text under "## ${g.version}"`)
    const tag = `${g.id}-v${g.version}`
    const paths = g.files.map((f) => join(dir, f))
    const exists = gh(['release', 'view', tag]).status === 0
    const r = exists
      ? gh(['release', 'upload', tag, ...paths, '--clobber'])
      : gh(['release', 'create', tag, ...paths, '--title', `${g.id} ${g.version}`, '--notes', notes, '--latest=false', ...(sha ? ['--target', sha] : [])])
    if (r.status !== 0) throw new Error(`gh release for ${tag} failed: ${r.stderr}`)
    console.log(`[publish] ${tag}: ${g.files.length} files`)
  }
}
