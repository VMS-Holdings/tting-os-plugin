#!/usr/bin/env node
// Runs a released plugin on sample data in every language, photographs its screens and writes the packs the app's plugin pages show:
// dist/about/<id>/<id>-about-<lang>.tar.gz with about.json (texts of that language) and the .webp pictures it names, light and dark.
// Usage: node scripts/about/make.mjs <id|--all> [--lang ko,en] [--keep]   (--keep reuses the sample data already seeded)
import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { ROOT, isMain, languages, parseArgs, pluginIds, readJson } from '../lib.mjs'
import { aboutOf, images } from './about.mjs'
import { CACHE, dataDir, freshData, start } from './rig.mjs'
import { launch } from './shots.mjs'

const WIDTH = [[/^(cover|good-)/, 1200], [/^step-/, 1400], [/./, 1800]]
const AT_ONCE = 3

async function one(browser, id, lang, keep) {
  const plugin = await import(`./${id}.mjs`)
  const sample = readJson(join(ROOT, 'scripts/about/samples', `${lang}.json`))[id]
  const out = join(CACHE, 'shots', lang, id)
  if (!keep || !existsSync(dataDir(id, lang))) {
    freshData(id, lang)
    const p = await start(id, lang)
    let after
    try { after = await plugin.seed(p, sample) } finally { p.stop() }
    await after?.()
  }
  const p = await start(id, lang)
  try { await plugin.shoot(browser, p, sample, lang, out) } finally { p.stop() }
  pack(id, lang, out)
}

function run(cmd, args) {
  const r = spawnSync(cmd, args, { encoding: 'utf8' })
  if (r.status !== 0) throw new Error(`${cmd}: ${r.stderr}`)
}

function pack(id, lang, shots) {
  const about = aboutOf(id, lang)
  const stage = join(ROOT, 'dist/about', id, lang)
  rmSync(stage, { recursive: true, force: true })
  mkdirSync(stage, { recursive: true })
  for (const name of images(about)) for (const theme of ['light', 'dark']) {
    const width = WIDTH.find(([re]) => re.test(name))[1]
    run('cwebp', ['-quiet', '-q', '84', '-resize', String(width), '0', join(shots, `${name}-${theme}.png`), '-o', join(stage, `${name}-${theme}.webp`)])
  }
  writeFileSync(join(stage, 'about.json'), JSON.stringify(about))
  run('tar', ['-czf', join(ROOT, 'dist/about', id, `${id}-about-${lang}.tar.gz`), '-C', stage, ...readdirSync(stage).sort()])
  console.log(`[about] ${id} ${lang}`)
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const ids = args.all ? pluginIds() : args._
  const langs = args.lang ? args.lang.split(',') : languages().required
  const jobs = ids.flatMap((id) => langs.map((lang) => [id, lang]))
  const failed = []
  const browser = await launch()
  const worker = async () => { for (let j = jobs.shift(); j; j = jobs.shift()) await one(browser, ...j, args.keep).catch((e) => { failed.push(j.join(' ')); console.error(`[fail] ${j.join(' ')}: ${e.message}`) }) }
  await Promise.all(Array.from({ length: AT_ONCE }, worker))
  await browser.close()
  if (failed.length) process.exit(1)
}
