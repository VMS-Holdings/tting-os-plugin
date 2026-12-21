import { frameCover, take } from './shots.mjs'

export async function seed() {}
export async function shoot(b, p, s, lang, out) {
  const greet = async (f, page) => { for (const name of s.names) { await f.locator('#name').fill(name); await f.locator('#send').click(); await page.waitForTimeout(350) } }
  await take(b, p.base, lang, out, [
    { name: 'window', w: 760, h: 475, go: greet },
    { name: 'greet', w: 1000, h: 625, go: greet },
  ])
  await frameCover(b, out, 'window', 864)
}
