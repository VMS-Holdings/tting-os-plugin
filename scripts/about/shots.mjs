// Takes the screenshots of one plugin in the light and the dark theme, and frames the list cover.
import { createRequire } from 'node:module'
import { mkdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { APP } from './rig.mjs'

const { webkit } = createRequire(join(APP, 'src/apps/desktop/package.json'))('@playwright/test')
const THEMES = ['light', 'dark']
const GROUND = { light: '#f0efed', dark: '#262422' }
const EDGE = { light: '#dedcd8', dark: '#3a3734' }
export const launch = () => webkit.launch()

/** shots: [{ name, w, h, go(frame, page), clip(frame) }] */
export async function take(browser, base, lang, out, shots) {
  mkdirSync(out, { recursive: true })
  const jobs = shots.flatMap((s) => THEMES.map((theme) => ({ ...s, theme })))
  const worker = async () => {
    for (let j = jobs.shift(); j; j = jobs.shift()) {
      const w = j.w ?? 1280, h = j.h ?? 800
      const context = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: 2, locale: lang, timezoneId: 'Asia/Seoul', colorScheme: j.theme })
      try {
        const page = await context.newPage()
        await page.goto(`${base}/?theme=${j.theme}`)
        const f = page.frameLocator('#f')
        await f.locator('body').waitFor()
        await page.waitForTimeout(1500)
        await j.go?.(f, page)
        await page.waitForTimeout(500)
        await page.evaluate(() => document.getElementById('f').contentDocument.activeElement?.blur())
        const box = await j.clip?.(f)
        const x = Math.max(0, box?.x ?? 0), y = Math.max(0, box?.y ?? 0)
        await page.screenshot({ path: join(out, `${j.name}-${j.theme}.png`), clip: box && { x, y, width: Math.min(box.width, w - x), height: Math.min(box.height, h - y) } })
      } catch (e) {
        throw new Error(`${lang} ${j.name} ${j.theme}: ${e.message.split('\n')[0]}`)
      } finally { await context.close() }
    }
  }
  await Promise.all([worker(), worker(), worker()])
}

export const scrollTo = (locator, off = 16) => locator.evaluate((e, o) => { const v = e.ownerDocument.defaultView; v.scrollTo(0, e.getBoundingClientRect().top + v.scrollY - o) }, off)
export const at = (f, label) => f.getByText(label, { exact: true }).first()

async function compose(browser, file, size, body) {
  const page = await browser.newPage({ viewport: size, deviceScaleFactor: 2 })
  await page.setContent(body)
  await page.waitForTimeout(300)
  await page.screenshot({ path: file })
  await page.close()
}
const data = (file) => `data:image/png;base64,${readFileSync(file).toString('base64')}`

/** The 16:10 cover: one screenshot in a window that runs off the lower right corner. */
export async function frameCover(browser, out, shot, width = 1000) {
  for (const theme of THEMES) await compose(browser, join(out, `cover-${theme}.png`), { width: 960, height: 600 }, `<body style="margin:0;height:600px;overflow:hidden;background:${GROUND[theme]}"><img src="${data(join(out, `${shot}-${theme}.png`))}" style="display:block;width:${width}px;margin:48px 0 0 48px;border-radius:14px;box-shadow:0 0 0 1px ${EDGE[theme]}"></body>`)
}
/** Tall pictures side by side on the same ground. */
export async function frameRow(browser, out, name, shots, { width, height, tall, top }) {
  for (const theme of THEMES) await compose(browser, join(out, `${name}-${theme}.png`), { width, height }, `<body style="margin:0;height:${height}px;box-sizing:border-box;padding-top:${top}px;overflow:hidden;background:${GROUND[theme]};display:flex;justify-content:center;gap:${Math.round(tall * 0.08)}px">${shots.map((s, i) => `<div style="flex:none;width:${tall}px;height:${tall * 16 / 9}px;margin-top:${i % 2 ? 28 : 0}px;border-radius:16px;overflow:hidden;box-shadow:0 0 0 1px ${theme === 'dark' ? EDGE.dark : 'transparent'}"><img src="${data(join(out, `${s}-dark.png`))}" style="width:100%;height:100%;object-fit:cover;transform:scale(1.012)"></div>`).join('')}</body>`)
}
