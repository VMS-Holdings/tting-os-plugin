#!/usr/bin/env node
// node build.mjs --platform <platform> --out <dir>: compiles the server for one platform into <dir>/bin/
// and the view (web/, React + frimousse) with its local emoji assets into <dir>/ui/.
import { copyFileSync, existsSync, mkdirSync, rmSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

// musl links the Linux server statically, so it runs on any glibc version.
const TARGETS = {
  'windows-x64': 'x86_64-pc-windows-msvc',
  'macos-arm64': 'aarch64-apple-darwin',
  'macos-x64': 'x86_64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-musl',
  'linux-arm64': 'aarch64-unknown-linux-musl',
}

const here = dirname(fileURLToPath(import.meta.url))
const targetDir = join(here, '..', '..', 'target')
const { values } = parseArgs({ options: { platform: { type: 'string' }, out: { type: 'string' } } })
const target = TARGETS[values.platform]
if (!target || !values.out) {
  console.error(`usage: node build.mjs --platform <${Object.keys(TARGETS).join('|')}> --out <dir>`)
  process.exit(2)
}

// The bundled SQLite is C: musl targets build it with musl-gcc (Debian/Ubuntu package musl-tools) for the runner's own
// architecture. GitHub runners get the package here because workflow files need a token with the workflow scope.
const musl = target.endsWith('-musl')
if (musl && spawnSync('musl-gcc', ['--version']).status !== 0) {
  if (process.env.GITHUB_ACTIONS === 'true') {
    spawnSync('sudo', ['apt-get', 'install', '-y', '--no-install-recommends', 'musl-tools'], { stdio: 'inherit' })
  } else {
    console.error('musl-gcc is missing: install musl-tools')
    process.exit(1)
  }
}
const cc = musl ? { [`CC_${target.replaceAll('-', '_')}`]: 'musl-gcc' } : {}
const run = (cmd, args) =>
  spawnSync(cmd, args, { cwd: here, stdio: 'inherit', env: { ...process.env, ...cc, CARGO_TARGET_DIR: targetDir } }).status

run('rustup', ['target', 'add', target])
if (run('cargo', ['build', '--release', '--locked', '--target', target]) !== 0) process.exit(1)

const exe = values.platform === 'windows-x64' ? 'folders.exe' : 'folders'
mkdirSync(join(values.out, 'bin'), { recursive: true })
copyFileSync(join(targetDir, target, 'release', exe), join(values.out, 'bin', exe))

// npm is a .cmd script on Windows, which Node only starts through a shell.
const web = join(here, 'web')
const npm = (args) => spawnSync('npm', args, { cwd: web, stdio: 'inherit', shell: process.platform === 'win32' }).status
if (!existsSync(join(web, 'node_modules')) && npm(['ci', '--no-audit', '--no-fund']) !== 0) process.exit(1)
const ui = resolve(values.out, 'ui')
rmSync(ui, { recursive: true, force: true })
if (npm(['run', 'build', '--', '--outDir', ui]) !== 0) process.exit(1)
if (spawnSync(process.execPath, [join(web, 'scripts', 'assets.mjs'), ui], { stdio: 'inherit' }).status !== 0) process.exit(1)
