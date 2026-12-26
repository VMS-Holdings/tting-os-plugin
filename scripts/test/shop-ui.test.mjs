import { test } from 'node:test'
import assert from 'node:assert/strict'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { readFileSync, readdirSync } from 'node:fs'
import { flatten, readJson, walk } from '../lib.mjs'

const SHOP = join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'plugins', 'shop')
const read = (dir, ext) => walk(join(SHOP, dir)).filter((f) => f.endsWith(ext)).map((f) => readFileSync(join(SHOP, dir, f), 'utf8')).join('\n')

test('shop: the screen and the server work out the same money', () => {
  const calc = new Function(`${readFileSync(join(SHOP, 'ui', 'calc.js'), 'utf8')}\nreturn calc`)()
  for (const c of readJson(join(SHOP, 'ui', 'calc.cases.json'))) {
    const cost = calc.unitCost(c.price, c.extra, c.local, c.intl, c.rate), sell = calc.priceFor(cost, c, c.fee)
    assert.deepEqual([cost, sell, calc.margin(sell, cost, c.fee)], [c.cost, c.sell, c.net], JSON.stringify(c))
  }
})

test('shop: every text the screen and the server ask for is there, and no other', () => {
  const texts = Object.keys(flatten(readJson(join(SHOP, 'locales', 'en.json'))))
  const ui = read('ui', '.js'), src = read('src', '.rs')
  const manifest = readFileSync(join(SHOP, 'plugin.json'), 'utf8')
  const asked = new Set([...ui.matchAll(/'([a-z_]+(?:\.[a-z0-9_]+)+)'/g), ...src.matchAll(/"([a-z_]+(?:\.[a-z0-9_]+)+)(?:\|[^"]*)?"/g), ...manifest.matchAll(/"\$t:([^"]+)"/g)].map((m) => m[1]))
  const direct = [...ui.matchAll(/\b(?:t|has)\('([a-z0-9_.]+)'(?!\s*\+)/g)].map((m) => m[1])
  assert.deepEqual(direct.filter((k) => !texts.includes(k)), [])
  const errors = [...src.matchAll(/user\("(error\.[a-z_]+)/g)].map((m) => m[1])
  assert.deepEqual(errors.filter((k) => !texts.includes(k)), [])
  const starts = [...ui.matchAll(/'([a-z_]+\.(?:[a-z_]+\.)*)'\s*\+/g), ...ui.matchAll(/`([a-z_]+\.(?:[a-z_]+\.)*)\$\{/g), ...src.matchAll(/app\.t\(&format!\("([a-z_]+\.(?:[a-z_]+\.)*)\{/g)].map((m) => m[1])
  assert.deepEqual([...new Set(starts)].filter((p) => !texts.some((k) => k.startsWith(p))), [])
  const words = [...src.matchAll(/matches!\(detail, ([^)]+)\)/g)].flatMap((m) => m[1].split(' | ').map((w) => 'error.' + w.slice(1, -1)))
  assert.deepEqual(words.filter((k) => !texts.includes(k)), [])
  words.forEach((k) => asked.add(k))
  assert.deepEqual(texts.filter((k) => !asked.has(k) && !starts.some((p) => k.startsWith(p)) && k !== 'name' && !/^error\.need_/.test(k)), [])
})

test('shop: every screen file is loaded', () => {
  const html = readFileSync(join(SHOP, 'ui', 'index.html'), 'utf8')
  const loaded = [...html.matchAll(/src="([^"]+)"/g)].map((m) => m[1]).sort()
  assert.deepEqual(loaded, readdirSync(join(SHOP, 'ui')).filter((f) => f.endsWith('.js')).sort())
})
