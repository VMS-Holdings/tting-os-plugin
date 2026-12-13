#!/usr/bin/env node
// Builds one platform bundle: dist/<id>/<id>-<version>-<platform>.tar.gz (+ .sha256).
// A plugin with build.mjs is built with `node build.mjs --platform <p> --out <stage>`; the build writes bin/.
// Usage: node scripts/package.mjs <id> --platform <platform> [--out dist]
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { ROOT, PLATFORMS, BUNDLE_ALLOW, readJson, parseArgs, isMain } from './lib.mjs'

function run(cmd, args, opts = {}) {
  const r = spawnSync(cmd, args, { stdio: 'inherit', ...opts })
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(' ')} exited with ${r.status}`)
}

export function packagePlugin(id, platform, { out = join(ROOT, 'dist'), pluginsDir = join(ROOT, 'plugins') } = {}) {
  const dir = join(pluginsDir, id)
  const m = readJson(join(dir, 'plugin.json'))
  if (!PLATFORMS.includes(platform)) throw new Error(`unknown platform ${platform}`)
  if (!m.platforms.includes(platform)) throw new Error(`${id} does not target ${platform}`)

  const stage = mkdtempSync(join(tmpdir(), `${id}-`))
  try {
    if (existsSync(join(dir, 'build.mjs'))) {
      run(process.execPath, ['build.mjs', '--platform', platform, '--out', stage], { cwd: dir })
    }
    for (const name of BUNDLE_ALLOW) {
      const src = join(dir, name)
      if (existsSync(src) && !existsSync(join(stage, name))) cpSync(src, join(stage, name), { recursive: true })
    }
    const bin = join(stage, m.server.bin)
    if (!existsSync(bin) && !existsSync(`${bin}.exe`)) throw new Error(`${id}: ${m.server.bin} was not produced for ${platform}`)

    const outDir = resolve(out, id)
    mkdirSync(outDir, { recursive: true })
    const file = `${id}-${m.version}-${platform}.tar.gz`
    const target = join(outDir, file)
    rmSync(target, { force: true })
    // bsdtar on Windows and macOS and GNU tar on Linux all accept these flags.
    run('tar', ['-czf', target, '-C', stage, '.'])
    const sha = createHash('sha256').update(readFileSync(target)).digest('hex')
    writeFileSync(`${target}.sha256`, `${sha}  ${file}\n`)
    return { file: target, sha256: sha }
  } finally {
    rmSync(stage, { recursive: true, force: true })
  }
}

if (isMain(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2))
  const [id] = args._
  if (!id || !args.platform) { console.error('usage: package.mjs <id> --platform <platform> [--out dist]'); process.exit(2) }
  const r = packagePlugin(id, args.platform, args.out ? { out: args.out } : {})
  console.log(`[package] ${id}: ${r.file} ${r.sha256}`)
}
