#!/usr/bin/env node
// Manifest and file checks for each plugin (tting-task-manager manifest v1, design doc 04 §3).
// Usage: node scripts/verify-plugin.mjs [--all | <id> ...] [--plugins <dir>]
import { existsSync, statSync } from 'node:fs'
import { join, isAbsolute, normalize } from 'node:path'
import {
  ROOT, PLATFORMS, SUPPORTED_MANIFEST_VERSIONS, SETTING_TYPES, CATEGORIES, ID_RE, SETTING_KEY_RE, SEMVER_RE,
  NOTES_MAX_CHARS, readJson, pluginIds, releaseNotes, walk, parseArgs, isMain,
} from './lib.mjs'

const FORBIDDEN_FILE = /(^|\/)(\.env(\..*)?|id_rsa|id_ed25519|.*\.(pem|key|p12|pfx|jks|keystore|mobileprovision|minisign\.key))$/i
// tting-task-manager apps/src/modules/plugins/src/access.rs and manifest.rs
export const APP_SCOPES = [
  'tasks:read', 'tasks:write', 'today:read', 'runs:read', 'chat:read', 'chat:write', 'notes:read', 'notes:write',
  'memory:read', 'memory:write', 'people:read', 'people:write', 'models:read', 'automations:read', 'automations:write',
]
export const APP_ACTIONS = [
  'app.finish', 'app.delete', 'runs.start', 'outputs.release', 'chat.send', 'note.purge', 'note.empty_trash',
  'schedules.save', 'jobs.save', 'jobs.run_now', 'runs.start_many', 'settings.set_loop',
]
const APP_PERMISSIONS = [...APP_SCOPES, ...APP_ACTIONS]
export const VIEW_SLOTS = ['tasks.view', 'today.view', 'people.view', 'note.view', 'graph.view', 'trigger.view']
const VIEW_ID_RE = /^[a-z][a-z0-9_]{0,40}$/
const VIEW_KEY_RE = /^[a-z][a-z0-9_]{1,40}\.[a-z][a-z0-9_]{0,40}$/
const MAX_PLUGIN_BYTES = 500 * 1024 * 1024

const safeRelative = (p) => typeof p === 'string' && p.length > 0 && !isAbsolute(p) && !normalize(p).split(/[\\/]/).includes('..')

/** The static UI folder: the folder of `ui`, or `ui/` when the plugin has only views. */
const uiRoot = (m) => (m.ui ? m.ui.split('/').slice(0, -1).map((x) => `${x}/`).join('') : 'ui/')

export function verifyPlugin(dir, id) {
  const errors = []
  const p = join(dir, 'plugin.json')
  if (!existsSync(p)) return [`plugin.json is missing`]
  let m
  try { m = readJson(p) } catch (e) { return [`plugin.json: ${e.message}`] }

  if (!ID_RE.test(m.id ?? '')) errors.push(`id must match ${ID_RE}`)
  if (m.id !== id) errors.push(`id "${m.id}" must equal the folder name "${id}"`)
  if (!SEMVER_RE.test(m.version ?? '')) errors.push('version must be x.y.z')
  if (!SUPPORTED_MANIFEST_VERSIONS.includes(m.manifestVersion)) errors.push(`manifestVersion must be one of ${SUPPORTED_MANIFEST_VERSIONS.join(', ')}`)
  if (!SEMVER_RE.test(m.minAppVersion ?? '')) errors.push('minAppVersion must be x.y.z')
  if (typeof m.publisher !== 'string' || !m.publisher.trim()) errors.push('publisher is required')
  if (m.category !== undefined && !CATEGORIES.includes(m.category)) errors.push(`category must be one of ${CATEGORIES.join(', ')}`)
  if (!m.server || !safeRelative(m.server.bin)) errors.push('server.bin must be a relative path inside the plugin')
  if (m.server && m.server.args !== undefined && !Array.isArray(m.server.args)) errors.push('server.args must be an array')
  if (m.ui !== null && m.ui !== undefined && !safeRelative(m.ui)) errors.push('ui must be null or a relative path')
  if (m.menu !== null && m.menu !== undefined && (typeof m.menu.section !== 'string' || typeof m.menu.label !== 'string')) errors.push('menu needs section and label')
  if (m.menu?.header !== undefined && !['app', 'own'].includes(m.menu.header)) errors.push('menu.header must be app or own')
  if (m.mcp !== null && m.mcp !== undefined) {
    if (!/^[a-z][a-z0-9-]{1,40}$/.test(m.mcp.name ?? '')) errors.push('mcp.name must be lowercase letters, digits and dashes')
    if (m.mcp.args !== undefined && !Array.isArray(m.mcp.args)) errors.push('mcp.args must be an array')
  }

  if (!Array.isArray(m.platforms) || m.platforms.length === 0) errors.push('platforms must list at least one platform')
  else {
    for (const x of m.platforms) if (!PLATFORMS.includes(x)) errors.push(`unknown platform "${x}"`)
    if (m.platforms.includes('any') && m.platforms.length > 1) errors.push('"any" cannot be combined with other platforms')
  }

  const keys = new Set()
  for (const [i, s] of (m.settings ?? []).entries()) {
    const at = `settings[${i}]`
    if (!SETTING_KEY_RE.test(s.key ?? '') || s.key === 'skills') errors.push(`${at}.key is invalid`)
    if (keys.has(s.key)) errors.push(`${at}.key "${s.key}" is duplicated`)
    keys.add(s.key)
    if (!SETTING_TYPES.includes(s.type)) errors.push(`${at}.type must be one of ${SETTING_TYPES.join(', ')}`)
    if (s.type === 'secret' && 'default' in s) errors.push(`${at}: a secret setting cannot have a default`)
    if (s.type !== 'secret' && !('default' in s)) errors.push(`${at}.default is required`)
    if (s.type === 'select' && (!Array.isArray(s.options) || !s.options.includes(s.default))) errors.push(`${at}: select default must be one of options`)
    if (s.type === 'number' && !(typeof s.min === 'number' && typeof s.max === 'number' && s.min <= s.default && s.default <= s.max)) errors.push(`${at}: number needs min <= default <= max`)
    if (s.type === 'time' && !/^([01]\d|2[0-3]):[0-5]\d$/.test(s.default ?? '')) errors.push(`${at}: time default must be HH:MM`)
  }

  for (const r of m.requires?.plugins ?? []) if (!ID_RE.test(r.id ?? '')) errors.push(`requires.plugins: invalid id "${r.id}"`)
  for (const r of m.requires?.mcp ?? []) if (typeof r.provider !== 'string') errors.push('requires.mcp: provider is required')
  if (m.permissions?.network && !Array.isArray(m.permissions.network)) errors.push('permissions.network must be an array of hosts')
  if (m.permissions?.run && !Array.isArray(m.permissions.run)) errors.push('permissions.run must be an array')
  for (const a of m.permissions?.app ?? []) if (!APP_PERMISSIONS.includes(a)) errors.push(`permissions.app: unknown "${a}"`)
  for (const scope of Object.keys(m.permissions?.reasons ?? {})) if (!(m.permissions?.app ?? []).includes(scope)) errors.push(`permissions.reasons: "${scope}" is not in permissions.app`)

  const viewIds = new Set()
  for (const [i, v] of (m.contributes?.views ?? []).entries()) {
    const at = `contributes.views[${i}]`
    if (!VIEW_SLOTS.includes(v.slot)) errors.push(`${at}.slot must be one of ${VIEW_SLOTS.join(', ')}`)
    if (!VIEW_ID_RE.test(v.id ?? '') || viewIds.has(v.id)) errors.push(`${at}.id is invalid or duplicated`)
    viewIds.add(v.id)
    if (!safeRelative(v.entry) || !v.entry.startsWith(uiRoot(m))) errors.push(`${at}.entry must be a file under ${uiRoot(m) || 'ui/'}`)
    if (v.replaces !== undefined && v.replaces !== null && !VIEW_KEY_RE.test(v.replaces)) errors.push(`${at}.replaces must be "<plugin>.<view>"`)
  }

  let total = 0
  for (const f of walk(dir)) {
    if (FORBIDDEN_FILE.test(f)) errors.push(`forbidden file ${f} (keys and env files never belong in a plugin)`)
    total += statSync(join(dir, f)).size
  }
  if (total > MAX_PLUGIN_BYTES) errors.push('plugin source is larger than 500 MB')
  if (!existsSync(join(dir, 'CHANGELOG.md'))) errors.push('CHANGELOG.md is missing')
  else {
    const notes = releaseNotes(dir, m.version)
    if (!notes) errors.push(`CHANGELOG.md has no text under "## ${m.version}"`)
    else if (notes.length > NOTES_MAX_CHARS) errors.push(`CHANGELOG.md: the text of ${m.version} is longer than ${NOTES_MAX_CHARS} characters`)
  }
  return errors
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const pluginsDir = args.plugins ? args.plugins : join(ROOT, 'plugins')
  const ids = args.all ? pluginIds(pluginsDir) : args._
  let failed = 0
  for (const id of ids) {
    const errors = verifyPlugin(join(pluginsDir, id), id)
    if (errors.length) { failed++; console.log(`[fail] ${id}`); for (const e of errors) console.log(`  - ${e}`) }
    else console.log(`[pass] ${id}`)
  }
  if (failed) process.exit(1)
}
