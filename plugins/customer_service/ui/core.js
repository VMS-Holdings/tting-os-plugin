// Shared by every section: app messages, texts, number formats and elements.
let lang = 'en'
let messages = {}
let seq = 0
const waiting = new Map()
const byId = (id) => document.getElementById(id)

// ---------- app messages ----------
function post(msg) { parent.postMessage(msg, '*') }
function request(kind, body) {
  return new Promise((resolve, reject) => {
    waiting.set(++seq, { resolve, reject })
    post({ kind, seq, ...body })
  })
}
const hostCall = (method, args = {}) => request('host', { method, args })
function confirmAsk(title, confirm) {
  return new Promise((resolve) => {
    waiting.set(++seq, { resolve, reject: () => resolve(false) })
    post({ kind: 'confirm', seq, title, confirm, danger: true })
  })
}
function toast(text, level = 'error') { post({ kind: 'toast', text, level }) }
const go = (route) => post({ kind: 'go', route })
/** A web address in the person's browser. */
const openUrl = (url) => post({ kind: 'open', url })
const openTask = (ref) => post({ kind: 'open_task', ref })
function settle(m) {
  const w = waiting.get(m.seq)
  if (!w) return
  waiting.delete(m.seq)
  if (m.kind === 'confirm_result') w.resolve(!!m.ok)
  else m.ok ? w.resolve(m.value) : w.reject(new Error(m.error?.message ?? m.error))
}

// ---------- texts ----------
function raw(key) { return messages[key] ?? key.split('.').reduce((o, k) => o?.[k], messages) }
function format(msg, vars) {
  let out = ''
  for (let i = 0; i < msg.length; i++) {
    if (msg[i] !== '{') { out += msg[i]; continue }
    let depth = 1, j = i + 1
    while (j < msg.length && depth) { if (msg[j] === '{') depth++; if (msg[j] === '}') depth--; j++ }
    const body = msg.slice(i + 1, j - 1)
    const [name, type] = body.split(',', 2).map((s) => s.trim())
    const value = vars[name]
    if (type === 'plural') {
      const options = {}
      const rest = body.slice(body.indexOf(',', body.indexOf(',') + 1) + 1)
      const re = /\s*(=?\w+)\s*\{/g
      let m
      while ((m = re.exec(rest))) {
        let d = 1, k = re.lastIndex
        while (k < rest.length && d) { if (rest[k] === '{') d++; if (rest[k] === '}') d--; k++ }
        options[m[1]] = rest.slice(re.lastIndex, k - 1)
        re.lastIndex = k
      }
      const n = Number(value) || 0
      const pick = options['=' + n] ?? options[new Intl.PluralRules(lang).select(n)] ?? options.other ?? ''
      out += format(pick.replace(/#/g, new Intl.NumberFormat(lang).format(n)), vars)
    } else {
      out += value ?? ''
    }
    i = j - 1
  }
  return out
}

/** Texts and server calls of one section: `t('ui.save')` reads `<section>.ui.save`. */
function scope(section) {
  const find = (key) => [raw(`${section}.${key}`), raw(key)].find((m) => typeof m === 'string')
  const has = (key) => find(key) !== undefined
  const t = (key, vars = {}) => { const m = find(key); return m === undefined ? key : format(m, vars) }
  const errorText = (err) => {
    const key = err?.message ?? String(err)
    if (has(key)) return t(key)
    console.error(section, key)
    return raw('shell.failed')
  }
  const call = async (method, args = {}) => {
    try {
      return await request('call', { method: `${section}.${method}`, args })
    } catch (e) {
      // The app may wrap the key in its own sentence: `… (data.error.no_file)`.
      const key = /\(([a-z_]+(?:\.[a-z_]+)+)\)$/.exec(e.message)?.[1] ?? e.message
      const own = section + '.'
      throw new Error(key.startsWith(own) ? key.slice(own.length) : key)
    }
  }
  return { t, has, errorText, call }
}

// ---------- formats ----------
const CJK = () => ['ko', 'ja', 'zh-Hans'].includes(lang)
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c])
function clipText(s, n) { s = String(s ?? ''); return s.length > n ? s.slice(0, n - 1) + '…' : s }
function withUnit(text, unit) {
  if (!unit || text === '-') return text
  return CJK() || unit === '%' ? text + unit : text + ' ' + unit
}
function fmtNum(v, unit = '') {
  if (v == null || !isFinite(v)) return '-'
  const a = Math.abs(v)
  const dec = a >= 100 || Number.isInteger(v) ? 0 : a >= 1 ? 2 : 4
  let text = new Intl.NumberFormat(lang, { maximumFractionDigits: dec }).format(v)
  if ((text.match(/\d/g) || []).length > 8) {
    if (lang === 'ko') {
      const [div, u] = a >= 1e12 ? [1e12, '조'] : a >= 1e8 ? [1e8, '억'] : [1e4, '만']
      text = (v < 0 ? '-' : '') + String(Number((a / div).toFixed(2))) + u
    } else {
      text = new Intl.NumberFormat(lang, { notation: 'compact', maximumFractionDigits: 2 }).format(v)
    }
  }
  return withUnit(text, unit)
}
function pct(v) {
  if (v == null || !isFinite(v)) return '-'
  const r = Math.round(v * 10) / 10
  if (r === 0) return '0%'
  return (r > 0 ? '+' : '-') + new Intl.NumberFormat(lang, { maximumFractionDigits: 1 }).format(Math.abs(r)) + '%'
}
function when(iso, tz) {
  if (!iso) return '-'
  const d = new Date(iso)
  if (isNaN(d)) return iso
  const parts = (timeZone) => new Intl.DateTimeFormat('en-CA', { timeZone, month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).formatToParts(d)
  let list
  try { list = parts(tz || undefined) } catch { list = parts(undefined) }
  const p = Object.fromEntries(list.map((x) => [x.type, x.value]))
  return `${Number(p.month)}/${Number(p.day)} ${p.hour}:${p.minute}`
}
function whenShort(iso) {
  const full = when(iso)
  return new Date(iso).toDateString() === new Date().toDateString() ? full.split(' ')[1] : full
}

// ---------- elements ----------
function h(tag, props = {}, ...children) {
  const node = document.createElement(tag)
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue
    if (k === 'class') node.className = v
    else if (k === 'style') node.setAttribute('style', v)
    else if (k === 'value') node.value = v
    else if (k === 'checked') node.checked = !!v
    else if (k === 'disabled') node.disabled = !!v
    else if (k === 'html') node.innerHTML = v
    else if (k.startsWith('on')) node.addEventListener(k.slice(2), v)
    else node.setAttribute(k, v === true ? '' : v)
  }
  for (const c of children.flat(Infinity)) if (c != null && c !== false) node.append(c instanceof Node ? c : String(c))
  return node
}
const btn = (cls, text, onclick, extra = {}) => h('button', { class: 'btn ' + cls, type: 'button', onclick, ...extra }, text)
const field = (label, control) => h('div', { class: 'field' }, h('span', { class: 'label' }, label), control)
function input(value, oninput, extra = {}) { return h('input', { value: value ?? '', oninput: (e) => oninput(e.target.value), ...extra }) }
function select(value, options, onchange, extra = {}) {
  return h('select', { onchange: (e) => onchange(e.target.value), ...extra },
    options.map(([v, label]) => h('option', { value: v, selected: String(v) === String(value ?? '') ? 'selected' : null }, label)))
}
function seg(value, options, onpick, cls = '') {
  return h('div', { class: 'seg ' + cls }, options.map(([v, label]) => h('button', { type: 'button', class: v === value ? 'on' : '', 'aria-pressed': String(v === value), onclick: () => onpick(v) }, label)))
}
const badge = (text, cls = '') => h('span', { class: 'badge ' + cls }, text)
const dot = (cls = '', label = '') => h('span', { class: 'dot ' + cls, role: label ? 'img' : null, 'aria-label': label || null })
const sw = (on, onclick, cls = '') => h('button', { type: 'button', class: 'switch ' + (on ? 'on ' : '') + cls, role: 'switch', 'aria-checked': on ? 'true' : 'false', onclick })
const count = (n) => h('span', { class: 'cnt num' }, String(n))
const sec = (title, n, ...right) => h('div', { class: 'sec' }, h('h2', {}, title), n == null ? null : count(n), right.flat().some(Boolean) ? h('div', { class: 'r' }, right) : null)
/** The one empty box: what is missing, what to do, and the button that does it. */
const empty = (title, hint, action) => h('div', { class: 'empty' }, h('b', {}, title), hint ? h('span', {}, hint) : null, action ?? null)
const loading = () => h('div', { class: 'meta pad-y' }, raw('shell.loading'))
const removeX = (label, onclick) => h('button', { type: 'button', class: 'x', 'aria-label': label, onclick }, '×')
/** A side panel over the screen, closed by its scrim, its button or Escape. */
function drawer(title, onclose, body, foot) {
  return [h('div', { class: 'drawer-scrim', onclick: onclose }),
    h('div', { class: 'drawer', role: 'dialog', 'aria-label': title },
      h('div', { class: 'between' }, h('h2', {}, title), btn('sm ghost', raw('shell.close'), onclose)), body, foot ? h('div', { class: 'foot' }, foot) : null)]
}

function copyText(text) {
  const done = () => toast(raw('shell.copied'), 'ok')
  const fallback = () => {
    const ta = h('textarea', { style: 'position:fixed;left:-9999px' })
    ta.value = text
    document.body.append(ta)
    ta.select()
    try { document.execCommand('copy'); done() } catch { toast(raw('shell.failed')) }
    ta.remove()
  }
  if (navigator.clipboard?.writeText) navigator.clipboard.writeText(text).then(done, fallback)
  else fallback()
}
/** Files the person picks, copied into the app's own folder first. */
function pickFiles(accept, multiple = false) {
  return new Promise((resolve, reject) => {
    const el = h('input', { type: 'file', accept, multiple, style: 'display:none' })
    el.addEventListener('cancel', () => { el.remove(); resolve([]) })
    el.addEventListener('change', () => {
      const files = [...el.files].slice(0, 20)
      el.remove()
      if (!files.length) return resolve([])
      request('import_files', { files, x: 0, y: 0 }).then((r) => resolve(r.items ?? []), reject)
    })
    document.body.append(el)
    el.click()
  })
}

/** How series tell apart without colour: tone, width and dash. */
const STROKES = [
  { c: 'var(--ink)', w: 2, d: '' },
  { c: 'var(--ring)', w: 2, d: '' },
  { c: 'var(--ink2)', w: 1.5, d: '5 4' },
  { c: 'var(--ring)', w: 1.5, d: '2 3' },
  { c: 'var(--ink2)', w: 1.5, d: '9 3 2 3' },
  { c: 'var(--ring)', w: 1.5, d: '9 4' },
]
const FILLS = ['var(--ink)', 'var(--ring)', 'var(--line)', 'var(--ink2)', 'var(--input)', 'var(--ink3)']
