// Messages come in `init.locale_messages` (the plugin's locales/<lang>.json). Supports `{name}` and
// `{n, plural, one {…} other {…}}` with `#`, the only ICU forms these locale files use.

export type Messages = Record<string, unknown>

function lookup(m: Messages, key: string): string | undefined {
  let v: unknown = m
  for (const k of key.split('.')) v = (v as Record<string, unknown> | undefined)?.[k]
  return typeof v === 'string' ? v : undefined
}

/** The text inside the outer braces that starts at `start` (which points at `{`). */
function block(s: string, start: number): [string, number] {
  let depth = 0
  for (let i = start; i < s.length; i++) {
    if (s[i] === '{') depth++
    else if (s[i] === '}' && --depth === 0) return [s.slice(start + 1, i), i + 1]
  }
  return [s.slice(start + 1), s.length]
}

export function format(text: string, vars: Record<string, string | number>, lang: string): string {
  let out = ''
  let i = 0
  while (i < text.length) {
    const c = text[i]
    if (c !== '{') {
      out += c
      i++
      continue
    }
    const [inner, end] = block(text, i)
    i = end
    const [name = '', type, ...rest] = inner.split(',')
    const value = vars[name.trim()]
    if (type?.trim() !== 'plural') {
      out += value ?? `{${inner}}`
      continue
    }
    const n = Number(value ?? 0)
    const options = rest.join(',')
    const cases = new Map<string, string>()
    let j = 0
    while (j < options.length) {
      const open = options.indexOf('{', j)
      if (open < 0) break
      const sel = options.slice(j, open).trim()
      const [body, next] = block(options, open)
      cases.set(sel, body)
      j = next
    }
    const cat = new Intl.PluralRules(lang).select(n)
    const chosen = cases.get(`=${n}`) ?? cases.get(cat) ?? cases.get('other') ?? ''
    out += format(chosen.replaceAll('#', new Intl.NumberFormat(lang).format(n)), vars, lang)
  }
  return out
}

export function translator(m: Messages, lang: string) {
  return (key: string, vars: Record<string, string | number> = {}) => {
    const text = lookup(m, key)
    return text === undefined ? key : format(text, vars, lang)
  }
}

export type T = ReturnType<typeof translator>
