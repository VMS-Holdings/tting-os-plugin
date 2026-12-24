// Shared helpers for the plugin repository scripts. No dependencies beyond Node 22.
import { readFileSync, existsSync, readdirSync, statSync } from 'node:fs'
import { join, dirname, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')

export const PLATFORMS = ['windows-x64', 'macos-arm64', 'macos-x64', 'linux-x64', 'linux-arm64', 'any']
export const SUPPORTED_MANIFEST_VERSIONS = [1]
export const SETTING_TYPES = ['select', 'toggle', 'text', 'time', 'number', 'vault', 'model', 'secret']
export const CATEGORIES = ['productivity', 'communication', 'developer', 'other']
export const ID_RE = /^[a-z][a-z0-9_]{1,40}$/
export const SETTING_KEY_RE = /^[a-z][a-z0-9_]{0,40}$/
export const SEMVER_RE = /^\d+\.\d+\.\d+$/
/** Files and folders a plugin bundle may contain. */
export const BUNDLE_ALLOW = ['plugin.json', 'bin', 'ui', 'skills', 'locales', 'scripts', 'migrations', 'LICENSE', 'LICENSE.md', 'NOTICE']

export function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'))
}

export function languages(root = ROOT) {
  const l = readJson(join(root, 'languages.json'))
  if (!l.required.includes(l.base)) throw new Error('languages.json: base must be one of required')
  return l
}

export function pluginIds(pluginsDir = join(ROOT, 'plugins')) {
  if (!existsSync(pluginsDir)) return []
  return readdirSync(pluginsDir)
    .filter((d) => !d.startsWith('.') && statSync(join(pluginsDir, d)).isDirectory())
    .filter((d) => existsSync(join(pluginsDir, d, 'plugin.json')))
    .sort()
}

/** Flattens nested locale objects into dotted keys. Non-string leaves are reported as errors by the caller. */
export function flatten(obj, prefix = '', out = {}) {
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k
    if (v !== null && typeof v === 'object' && !Array.isArray(v)) flatten(v, key, out)
    else out[key] = v
  }
  return out
}

export function semverCmp(a, b) {
  const pa = a.split('.').map(Number)
  const pb = b.split('.').map(Number)
  for (let i = 0; i < 3; i++) if (pa[i] !== pb[i]) return pa[i] - pb[i]
  return 0
}

/** Longest text of one version in CHANGELOG.md. It is shown on the plugin's page in the app and travels inside registry.json. */
export const NOTES_MAX_CHARS = 8000

/** The text under `## <version>` in a CHANGELOG.md, or null when that version has no section. */
export function changelogSection(text, version) {
  const lines = text.replaceAll('\r\n', '\n').split('\n')
  const start = lines.findIndex((l) => l.trim() === `## ${version}`)
  if (start < 0) return null
  const len = lines.slice(start + 1).findIndex((l) => l.startsWith('## '))
  return lines.slice(start + 1, len < 0 ? undefined : start + 1 + len).join('\n').trim() || null
}

export function releaseNotes(pluginDir, version) {
  const file = join(pluginDir, 'CHANGELOG.md')
  return existsSync(file) ? changelogSection(readFileSync(file, 'utf8'), version) : null
}

export function walk(dir, base = dir, out = []) {
  if (!existsSync(dir)) return out
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    const s = statSync(p)
    if (s.isDirectory()) walk(p, base, out)
    else out.push(p.slice(base.length + 1).split('\\').join('/'))
  }
  return out
}

export function parseArgs(argv) {
  const args = { _: [] }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a.startsWith('--')) {
      const k = a.slice(2)
      const next = argv[i + 1]
      if (next === undefined || next.startsWith('--')) args[k] = true
      else { args[k] = next; i++ }
    } else args._.push(a)
  }
  return args
}

/** True when the module is the script Node was started with (works on Windows paths too). */
export function isMain(metaUrl) {
  return process.argv[1] !== undefined && metaUrl === pathToFileURL(resolve(process.argv[1])).href
}
