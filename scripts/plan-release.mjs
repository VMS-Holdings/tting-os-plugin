#!/usr/bin/env node
// Decides what the release workflow builds: plugins that pass the i18n gate, have a version with no tag yet,
// one matrix entry per target platform. Writes GitHub Actions outputs when GITHUB_OUTPUT is set.
// --every-version also plans versions that already have a tag (build check on pull requests).
// Usage: node scripts/plan-release.mjs <gate.json> [--every-version]
import { appendFileSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { ROOT, readJson, parseArgs, isMain } from './lib.mjs'

const RUNNER = {
  'windows-x64': 'windows-latest',
  'macos-arm64': 'macos-15',
  'macos-x64': 'macos-15-intel',
  'linux-x64': 'ubuntu-latest',
  'linux-arm64': 'ubuntu-24.04-arm',
  any: 'ubuntu-latest',
}

export function plan(gateResult, tagExists, pluginsDir = join(ROOT, 'plugins')) {
  const include = []
  for (const id of gateResult.passed) {
    const m = readJson(join(pluginsDir, id, 'plugin.json'))
    if (tagExists(`${id}-v${m.version}`)) continue
    for (const platform of m.platforms) include.push({ id, version: m.version, platform, runner: RUNNER[platform] })
  }
  return { include }
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const result = JSON.parse(readFileSync(args._[0], 'utf8'))
  const tagExists = args['every-version'] ? () => false : (tag) => spawnSync('git', ['ls-remote', '--exit-code', '--tags', 'origin', `refs/tags/${tag}`], { cwd: ROOT }).status === 0
  const matrix = plan(result, tagExists)
  for (const f of result.failed) console.log(`::warning::${f.id} is left out of this release: it fails the i18n gate (${f.reasons.length} problems)`)
  for (const e of matrix.include) console.log(`[plan] ${e.id} ${e.version} ${e.platform}`)
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, `matrix=${JSON.stringify(matrix)}\nany=${matrix.include.length > 0}\n`)
  }
}
