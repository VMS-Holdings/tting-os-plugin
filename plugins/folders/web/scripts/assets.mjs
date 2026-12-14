#!/usr/bin/env node
// node scripts/assets.mjs <ui dir>: local emoji assets, because the app's CSP blocks the CDNs frimousse uses by default.
// Noto Emoji SVGs come from @iconify-json/noto (one file per code point sequence, without FE0F),
// picker data from emojibase-data for the seven app languages.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const modules = join(here, '..', 'node_modules')
const out = process.argv[2]
if (!out) {
  console.error('usage: node scripts/assets.mjs <ui dir>')
  process.exit(2)
}

export const EMOJIBASE_LOCALES = { en: 'en', ja: 'ja', 'zh-Hans': 'zh', ko: 'ko', es: 'es', fr: 'fr', 'pt-BR': 'pt' }

const noto = join(modules, '@iconify-json', 'noto')
const set = JSON.parse(readFileSync(join(noto, 'icons.json'), 'utf8'))
const chars = JSON.parse(readFileSync(join(noto, 'chars.json'), 'utf8'))
const icon = (name) => {
  if (set.icons[name]) return set.icons[name]
  const a = set.aliases?.[name]
  if (!a) return null
  const base = icon(a.parent)
  return base && { ...base, ...a, body: a.hFlip ? `<g transform="translate(${base.width ?? set.width} 0) scale(-1 1)">${base.body}</g>` : base.body }
}
mkdirSync(join(out, 'emoji'), { recursive: true })
let written = 0
for (const [seq, name] of Object.entries(chars)) {
  const i = icon(name)
  if (!i) continue
  const w = i.width ?? set.width
  const h = i.height ?? set.height
  writeFileSync(join(out, 'emoji', `${seq}.svg`), `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}">${i.body}</svg>`)
  written++
}

for (const loc of new Set(Object.values(EMOJIBASE_LOCALES))) {
  const dir = join(out, 'emojibase', loc)
  mkdirSync(dir, { recursive: true })
  for (const f of ['data.json', 'messages.json']) copyFileSync(join(modules, 'emojibase-data', loc, f), join(dir, f))
}

mkdirSync(join(out, 'licenses'), { recursive: true })
copyFileSync(join(modules, 'frimousse', 'LICENSE'), join(out, 'licenses', 'frimousse.txt'))
copyFileSync(join(modules, 'emojibase-data', 'LICENSE'), join(out, 'licenses', 'emojibase.txt'))
console.log(`[assets] ${written} emoji, ${Object.keys(EMOJIBASE_LOCALES).length} languages`)
