// Minimal ICU MessageFormat reader: enough to list argument names and plural/select selectors.
// Apostrophe quoting follows ICU: '' is a literal quote, '{...}' quotes syntax characters.

const COMPLEX = new Set(['plural', 'select', 'selectordinal'])

/**
 * @returns {{ args: Map<string, {type: string|null, selectors: string[][]}> }}
 * Each argument keeps every selector list it appears with (an argument can appear more than once).
 */
export function parseMessage(src) {
  const args = new Map()
  let i = 0

  const fail = (msg) => { throw new Error(`${msg} at ${i} in "${src}"`) }
  const ws = () => { while (i < src.length && /\s/.test(src[i])) i++ }
  const ident = () => {
    const m = /^[^\s{},#]+/.exec(src.slice(i))
    if (!m) fail('expected identifier')
    i += m[0].length
    return m[0]
  }
  const note = (name, type, selectors) => {
    if (!args.has(name)) args.set(name, { type, selectors: [] })
    const a = args.get(name)
    if (type && !a.type) a.type = type
    if (selectors) a.selectors.push(selectors)
  }

  // Reads message text until an unmatched '}' (depth > 0) or end of input.
  const message = (depth) => {
    while (i < src.length) {
      const c = src[i]
      if (c === "'") {
        if (src[i + 1] === "'") { i += 2; continue }
        if ('{}#|'.includes(src[i + 1] ?? '')) {
          const end = src.indexOf("'", i + 1)
          i = end === -1 ? src.length : end + 1
          continue
        }
        i++
        continue
      }
      if (c === '{') { i++; argument(); continue }
      if (c === '}') {
        if (depth === 0) fail('unbalanced }')
        return
      }
      i++
    }
    if (depth > 0) fail('unclosed {')
  }

  const argument = () => {
    ws()
    const name = ident()
    ws()
    if (src[i] === '}') { i++; note(name, null, null); return }
    if (src[i] !== ',') fail('expected , or }')
    i++
    ws()
    const type = ident()
    ws()
    if (!COMPLEX.has(type)) {
      // simple formatted argument: {n, number} or {d, date, short}
      if (src[i] === ',') {
        const end = src.indexOf('}', i)
        if (end === -1) fail('unclosed argument')
        i = end
      }
      if (src[i] !== '}') fail('expected }')
      i++
      note(name, type, null)
      return
    }
    if (src[i] !== ',') fail('expected , after plural/select')
    i++
    const selectors = []
    for (;;) {
      ws()
      if (src[i] === '}') { i++; break }
      if (src.startsWith('offset:', i)) { i += 7; ws(); ident(); continue }
      const sel = ident()
      ws()
      if (src[i] !== '{') fail(`expected { after selector ${sel}`)
      i++
      message(1)
      if (src[i] !== '}') fail('unclosed option')
      i++
      selectors.push(sel)
    }
    if (!selectors.includes('other')) fail(`"${name}" has no "other" option`)
    note(name, type, selectors)
  }

  message(0)
  return { args }
}

/** Argument names and types, e.g. "count:plural,name". Used to compare a translation against the base. */
export function signature(src) {
  const { args } = parseMessage(src)
  return [...args.entries()]
    .map(([n, a]) => (a.type ? `${n}:${a.type}` : n))
    .sort()
    .join(',')
}

/** Plural categories a locale needs, minus "many" which is reported as a warning only. */
export function requiredPluralCategories(locale, ordinal = false) {
  const cats = new Intl.PluralRules(locale, { type: ordinal ? 'ordinal' : 'cardinal' }).resolvedOptions().pluralCategories
  return { required: cats.filter((c) => c !== 'many'), optional: cats.filter((c) => c === 'many') }
}
