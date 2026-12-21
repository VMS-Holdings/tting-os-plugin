#!/usr/bin/env node
// Releases the packs made by make.mjs as <id>-about-v<n>, one more than the last. The registry workflow then signs their addresses.
// Usage: node scripts/about/publish.mjs <id|--all>
import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import { ROOT, languages, parseArgs, pluginIds } from '../lib.mjs'

const gh = (args) => {
  const r = spawnSync('gh', args, { cwd: ROOT, encoding: 'utf8' })
  if (r.status !== 0) throw new Error(r.stderr)
  return r.stdout
}
const args = parseArgs(process.argv.slice(2))
const tags = JSON.parse(gh(['release', 'list', '--limit', '1000', '--json', 'tagName'])).map((r) => r.tagName)
for (const id of args.all ? pluginIds() : args._) {
  const files = languages().required.map((lang) => join(ROOT, 'dist/about', id, `${id}-about-${lang}.tar.gz`))
  const missing = files.filter((f) => !existsSync(f))
  if (missing.length) throw new Error(`not made yet: ${missing.join(', ')}`)
  const last = Math.max(0, ...tags.map((t) => Number(new RegExp(`^${id}-about-v(\\d+)$`).exec(t)?.[1] ?? 0)))
  const tag = `${id}-about-v${last + 1}`
  gh(['release', 'create', tag, ...files, '--title', `${id} introduction ${last + 1}`, '--notes', `Pictures and texts of the ${id} page in tting-task-manager.`, '--latest=false'])
  console.log(`[about] ${tag}`)
}
gh(['workflow', 'run', 'registry.yml'])
