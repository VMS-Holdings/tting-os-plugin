#!/usr/bin/env node
// Keeps one open issue labelled "i18n-gate" that lists plugins dropped from the release for missing languages.
// Usage: node scripts/report-gate-issue.mjs <gate.json>
import { readFileSync } from 'node:fs'
import { spawnSync } from 'node:child_process'
import { isMain } from './lib.mjs'

const LABEL = 'i18n-gate'
const gh = (args) => spawnSync('gh', args, { encoding: 'utf8' })

export function issueBody(result) {
  const lines = [
    `These plugins are **not released** because they do not ship every required language (${result.languages.join(', ')}).`,
    'They are also delisted from the registry until fixed. Run `npm run gate -- <id>` locally to see the same report.',
    '',
  ]
  for (const f of result.failed) {
    lines.push(`### \`${f.id}\``)
    for (const r of f.reasons) lines.push(`- ${r}`)
    lines.push('')
  }
  return lines.join('\n')
}

if (isMain(import.meta.url)) {
  const result = JSON.parse(readFileSync(process.argv[2], 'utf8'))
  gh(['label', 'create', LABEL, '--color', 'D93F0B', '--description', 'Plugins dropped by the i18n gate', '--force'])
  const open = JSON.parse(gh(['issue', 'list', '--label', LABEL, '--state', 'open', '--json', 'number']).stdout || '[]')
  if (result.failed.length === 0) {
    for (const i of open) gh(['issue', 'close', String(i.number), '--comment', 'Every plugin passes the i18n gate now.'])
    process.exit(0)
  }
  const body = issueBody(result)
  const r = open.length
    ? gh(['issue', 'edit', String(open[0].number), '--body', body])
    : gh(['issue', 'create', '--title', 'Plugins dropped by the i18n gate', '--label', LABEL, '--body', body])
  if (r.status !== 0) { console.error(r.stderr); process.exit(1) }
}
