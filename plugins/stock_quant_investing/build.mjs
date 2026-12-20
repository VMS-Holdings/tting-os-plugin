#!/usr/bin/env node
// node build.mjs --platform <platform> --out <dir>: compiles the server for one platform into <dir>/bin/.
import { copyFileSync, mkdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

// Linux builds run on Ubuntu 22.04 runners, so they need glibc 2.35 at most (the tting-task-manager baseline).
const TARGETS = {
  'windows-x64': 'x86_64-pc-windows-msvc',
  'macos-arm64': 'aarch64-apple-darwin',
  'macos-x64': 'x86_64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'linux-arm64': 'aarch64-unknown-linux-gnu',
}

const here = dirname(fileURLToPath(import.meta.url))
const targetDir = join(here, '..', '..', 'target')
const { values } = parseArgs({ options: { platform: { type: 'string' }, out: { type: 'string' } } })
const target = TARGETS[values.platform]
if (!target || !values.out) {
  console.error(`usage: node build.mjs --platform <${Object.keys(TARGETS).join('|')}> --out <dir>`)
  process.exit(2)
}

const run = (cmd, args) =>
  spawnSync(cmd, args, { cwd: here, stdio: 'inherit', env: { ...process.env, CARGO_TARGET_DIR: targetDir } }).status

run('rustup', ['target', 'add', target])
if (run('cargo', ['build', '--release', '--locked', '--target', target]) !== 0) process.exit(1)

const exe = values.platform === 'windows-x64' ? 'stock_quant_investing.exe' : 'stock_quant_investing'
mkdirSync(join(values.out, 'bin'), { recursive: true })
copyFileSync(join(targetDir, target, 'release', exe), join(values.out, 'bin', exe))
