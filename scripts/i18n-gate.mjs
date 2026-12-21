#!/usr/bin/env node
// i18n gate: a plugin that does not ship every required language is not released.
// Usage: node scripts/i18n-gate.mjs [--all | <id> ...] [--json] [--plugins <dir>]
import { existsSync, readFileSync } from 'node:fs'
import { join, extname } from 'node:path'
import { ROOT, languages, pluginIds, readJson, flatten, walk, parseArgs, isMain } from './lib.mjs'
import { checkAbout } from './about/about.mjs'
import { parseMessage, signature, requiredPluralCategories } from './icu.mjs'

const UNTRANSLATED_MAX_RATIO = 0.1

/** Manifest fields a person reads. Each must be "$t:<key>". */
export function displayFields(manifest) {
  const out = []
  const push = (path, v) => { if (v !== undefined && v !== null) out.push([path, v]) }
  push('name', manifest.name)
  push('description', manifest.description)
  if (manifest.menu) push('menu.label', manifest.menu.label)
  for (const [i, s] of (manifest.settings ?? []).entries()) {
    push(`settings[${i}].label`, s.label)
    push(`settings[${i}].description`, s.description)
    for (const [j, l] of (s.optionLabels ?? []).entries()) push(`settings[${i}].optionLabels[${j}]`, l)
  }
  for (const [i, v] of (manifest.contributes?.views ?? []).entries()) push(`contributes.views[${i}].label`, v.label)
  for (const [scope, reason] of Object.entries(manifest.permissions?.reasons ?? {})) push(`permissions.reasons.${scope}`, reason)
  return out
}

/** Visible text left in a static HTML file once scripts, styles, comments and tags are removed. */
export function htmlLiterals(html) {
  const text = html
    .replace(/<script[\s\S]*?<\/script>/gi, ' ')
    .replace(/<style[\s\S]*?<\/style>/gi, ' ')
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/&[a-z]+;|&#\d+;/gi, ' ')
  return (text.match(/\p{L}{3,}/gu) ?? [])
}

export function checkPlugin(dir, langs) {
  const reasons = []
  const warnings = []
  let manifest
  try { manifest = readJson(join(dir, 'plugin.json')) } catch (e) { return { reasons: [`plugin.json: ${e.message}`], warnings } }

  const locales = {}
  for (const lang of langs.required) {
    const p = join(dir, 'locales', `${lang}.json`)
    if (!existsSync(p)) { reasons.push(`missing locales/${lang}.json`); continue }
    try { locales[lang] = flatten(readJson(p)) } catch (e) { reasons.push(`locales/${lang}.json: ${e.message}`) }
  }
  const base = locales[langs.base]
  if (!base) return { reasons, warnings }

  for (const [k, v] of Object.entries(base)) {
    if (typeof v !== 'string') reasons.push(`${langs.base}: "${k}" is not a string`)
  }
  for (const [path, v] of displayFields(manifest)) {
    if (typeof v !== 'string' || !v.startsWith('$t:')) reasons.push(`plugin.json ${path} must be "$t:<key>", found ${JSON.stringify(v)}`)
    else if (!(v.slice(3) in base)) reasons.push(`plugin.json ${path} refers to missing key "${v.slice(3)}"`)
  }

  const allow = new Set(existsSync(join(dir, 'locales', '_untranslated.json')) ? readJson(join(dir, 'locales', '_untranslated.json')) : [])
  const baseKeys = Object.keys(base).sort()

  for (const lang of langs.required) {
    const m = locales[lang]
    if (!m) continue
    const keys = Object.keys(m).sort()
    const missing = baseKeys.filter((k) => !(k in m))
    const extra = keys.filter((k) => !(k in base))
    if (missing.length) reasons.push(`${lang}: missing keys ${missing.join(', ')}`)
    if (extra.length) reasons.push(`${lang}: keys not in ${langs.base}: ${extra.join(', ')}`)
    let identical = 0
    for (const k of baseKeys) {
      const v = m[k]
      if (v === undefined) continue
      if (typeof v !== 'string' || v.trim() === '') { reasons.push(`${lang}: "${k}" is empty`); continue }
      let sig
      try { sig = signature(v) } catch (e) { reasons.push(`${lang}: "${k}" ${e.message}`); continue }
      if (typeof base[k] === 'string') {
        try {
          if (sig !== signature(base[k])) reasons.push(`${lang}: "${k}" placeholders differ from ${langs.base}`)
        } catch { /* base syntax error is reported on the base pass */ }
      }
      for (const [name, a] of parseMessage(v).args) {
        if (a.type !== 'plural' && a.type !== 'selectordinal') continue
        const { required, optional } = requiredPluralCategories(lang, a.type === 'selectordinal')
        for (const sels of a.selectors) {
          const lacking = required.filter((c) => !sels.includes(c))
          if (lacking.length) reasons.push(`${lang}: "${k}" {${name}} lacks plural categories ${lacking.join(', ')}`)
          const soft = optional.filter((c) => !sels.includes(c))
          if (soft.length) warnings.push(`${lang}: "${k}" {${name}} has no "${soft.join(', ')}" option`)
        }
      }
      if (lang !== langs.base && v === base[k] && !allow.has(k)) identical++
    }
    if (lang !== langs.base && identical > Math.max(1, Math.ceil(baseKeys.length * UNTRANSLATED_MAX_RATIO))) {
      reasons.push(`${lang}: ${identical} of ${baseKeys.length} values are identical to ${langs.base} (list brand names in locales/_untranslated.json)`)
    }
  }

  for (const f of walk(join(dir, 'ui')).filter((f) => ['.html', '.htm'].includes(extname(f)))) {
    const words = htmlLiterals(readFileSync(join(dir, 'ui', f), 'utf8'))
    if (words.length) reasons.push(`ui/${f}: static text "${words.slice(0, 3).join(' ')}" — render text from locales instead`)
  }

  reasons.push(...checkAbout(dir, langs))
  return { reasons: [...new Set(reasons)], warnings: [...new Set(warnings)] }
}

export function gate(ids, { pluginsDir = join(ROOT, 'plugins'), root = ROOT } = {}) {
  const langs = languages(root)
  const result = { languages: langs.required, passed: [], failed: [], warnings: [] }
  for (const id of ids) {
    const { reasons, warnings } = checkPlugin(join(pluginsDir, id), langs)
    if (warnings.length) result.warnings.push({ id, warnings })
    if (reasons.length) result.failed.push({ id, reasons })
    else result.passed.push(id)
  }
  return result
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const pluginsDir = args.plugins ? args.plugins : join(ROOT, 'plugins')
  const ids = args.all ? pluginIds(pluginsDir) : args._
  const r = gate(ids, { pluginsDir })
  if (args.json) process.stdout.write(JSON.stringify(r, null, 2) + '\n')
  else {
    for (const id of r.passed) console.log(`[pass] ${id}`)
    for (const f of r.failed) { console.log(`[fail] ${f.id}`); for (const x of f.reasons) console.log(`  - ${x}`) }
    for (const w of r.warnings) for (const x of w.warnings) console.log(`[warn] ${w.id}: ${x}`)
  }
  if (!args.json && !args['no-exit-code'] && r.failed.length) process.exit(1)
}
