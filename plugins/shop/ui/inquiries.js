// Inquiries: the list, the talk, and the order it is about. The connections belong to this plugin.
const KINDS = ['ship', 'quality', 'change', 'refund', 'product', 'other']
const INLET = {
  channel: { reply: 'send', need: [['access_key', 'text'], ['access_secret', 'password']] },
  mail: { reply: 'send', need: [['address', 'text'], ['password', 'password']], more: [['imap', 'text'], ['smtp', 'text']] },
  freshdesk: { reply: 'send', need: [['domain', 'text'], ['api_key', 'password']] },
  file: { reply: 'copy', need: [['url', 'text']] },
}
const inletOf = (id) => by(M.inlets, id)
const inletName = (id) => inletOf(id)?.name ?? '-'

SCREENS.asks = (() => {
  const STEP = ['new', 'sent', 'done']
  const S = () => { const s = st('asks'); if (!s.text) Object.assign(s, { step: 'new', kind: '', i: '', q: '', typed: '', buyer: '', id: null, text: {} }); return s }
  const lastSaid = (q) => q.talk.filter((m) => !m.me).at(-1)?.text ?? q.subject
  const pass = (q, s) => (!s.kind || q.kind === s.kind) && (!s.i || q.inlet_id === s.i) && (!s.buyer || q.buyer_id === s.buyer)
    && (!s.q || flat([q.subject, ...q.talk.map((m) => m.text), q.product, q.who, q.buyer_no, q.order?.no].join(' ')).includes(flat(s.q)))
  const listed = (s) => L.asks.filter((q) => pass(q, s) && (!s.step || q.state === s.step)).sort((a, b) => b.at.localeCompare(a.at))
  const who = (q) => q.who || t('ask.no_name')
  /** After an answer the next one in the list comes up. */
  function next(id) { const s = S(), rows = listed(s), i = rows.findIndex((q) => q.id === id); return (rows[i + 1] ?? rows[i - 1])?.id ?? null }
  const textOf = (q) => S().text[q.id] ?? q.draft
  function keep(q) {
    const s = S(), text = s.text[q.id]
    if (text == null || text === q.draft) return
    call('inquiries.draft_set', { id: q.id, text }).then(() => { q.draft = text; if (s.text[q.id] === text) delete s.text[q.id] }, () => {})
  }
  async function end(q, method, args, say) {
    const to = next(q.id)
    if (!await send(method, args)) return
    const s = S()
    delete s.text[q.id]
    s.id = to
    toast(say)
    draw()
  }
  async function answer(q) {
    const text = textOf(q).trim(), i = inletOf(q.inlet_id)
    if (!text) return toast(t('ask.no_text'), 'info')
    if (!i) return toast(t('ask.no_inlet'), 'info')
    if (INLET[i.kind].reply === 'send') return end(q, 'inquiries.send', { id: q.id, text }, t('ask.sent', { name: i.name }))
    keep(q)
    copyText(text, t('ask.copied'))
    if (q.url || i.url) openUrl(q.url || i.url)
  }
  const answered = (q) => { const text = textOf(q).trim(); return text ? end(q, 'inquiries.finish', { id: q.id, state: 'sent', text }, t('ask.moved')) : toast(t('ask.no_text'), 'info') }
  async function rewrite(q) {
    if (S().text[q.id]?.trim() && S().text[q.id] !== q.draft && !await confirmAsk(t('ask.rewrite_ask'), t('ask.rewrite_text'), t('ask.rewrite'))) return
    const r = await act('draft' + q.id, () => call('inquiries.draft_write', { id: q.id }))
    if (r?.text) { delete S().text[q.id]; toast(t('ask.rewritten')); draw() }
  }
  async function task(q) { const r = await send('inquiries.task', { id: q.id }); if (r) toast(t('ask.tasked')) }
  async function pull() {
    if (!M.inlets.some((i) => i.on && i.kind !== 'file')) return M.inlets.length ? toast(t('ask.no_auto'), 'info') : open('inlets')
    const r = await send('inquiries.pull')
    if (r && !r.running) r.error ? toast(said(r.error) ?? r.error, 'error') : toast(r.n ? t('ask.got', { n: r.n }) : t('ask.got_none'), r.n ? 'ok' : 'info')
  }
  function pastePop() {
    const files = M.inlets.filter((i) => i.kind === 'file')
    if (!files.length) return popup(t('ask.paste'), () => h('div', { class: 'none' }, t('ask.no_file_inlet'), ' ', btn(t('inlets.add'), () => { closePop(); inletPop(null, 'file') })), { w: 480 })
    const n = { i: files[0].id, text: '' }
    async function go() {
      if (!n.text.trim()) return toast(t('error.need_text'), 'info')
      const r = await send('inquiries.paste', { inlet_id: n.i, text: n.text.trim() })
      if (r) { closePop(); Object.assign(S(), { step: 'new', kind: '', i: '', q: '', typed: '', buyer: '', id: r.id }); draw() }
    }
    popup(t('ask.paste'), () => formTable([[[t('ask.inlet'), select(n.i, files.map((i) => [i.id, i.name]), (v) => { n.i = v }, { 'aria-label': t('ask.inlet') })]], [[t('ask.content'), area(n.text, (v) => { n.text = v }, { 'data-k': 'paste', 'aria-label': t('ask.content') }), true]]]),
      { foot: () => [workBtn('inquiries.paste', t('ask.put'), go, 'accent'), btn(t('common.close'), () => closePop())] })
  }
  function talk(q) {
    const i = inletOf(q.inlet_id), direct = !i || INLET[i.kind].reply === 'send', busy = BUSY.has('draft' + q.id)
    return h('div', { class: 'cstalk' },
      h('div', { class: 'cshead' }, h('b', {}, who(q)), h('span', { class: 'sub' }, inletName(q.inlet_id)), q.url ? link(t('ask.open'), () => openUrl(q.url)) : null,
        h('span', { class: 'line end' }, select(q.kind, KINDS.map((k) => [k, t('kind.' + k)]), (v) => send('inquiries.kind_set', { id: q.id, kind: v }), { 'aria-label': t('ask.kind') }))),
      h('div', { class: 'talk', 'data-scroll': 'talk' + q.id }, q.subject ? h('div', { class: 'subject' }, q.subject) : null, q.talk.map((m) => h('div', { class: 'bubble' + (m.me ? ' me' : '') }, h('div', { class: 'said' }, m.text || (m.file ? t('ask.file_only') : '')), m.file ? h('span', { class: 'photo' }, svg('image', 14), t('ask.file')) : null, h('small', {}, m.at)))),
      q.state === 'new' ? h('div', { class: 'reply' }, area(textOf(q), (v) => { S().text[q.id] = v }, { 'aria-label': t('ask.answer'), 'data-k': 'reply' + q.id, placeholder: busy ? t('ask.writing') : t('ask.answer'), onblur: () => { if (!HOLD.draw) keep(q) } }), h('div', { class: 'line' },
        workBtn('inquiries.send', direct ? t('ask.send') : t('ask.copy_open'), () => answer(q), 'accent'), direct ? null : workBtn('inquiries.finish', t('ask.did'), () => answered(q)), workBtn('draft' + q.id, q.draft ? t('ask.rewrite') : t('ask.write'), () => rewrite(q)),
        q.task ? btn(t('ask.open_task'), () => openTask(q.task)) : workBtn('inquiries.task', t('ask.task'), () => task(q)), workBtn('inquiries.finish', t('ask.end'), () => end(q, 'inquiries.finish', { id: q.id, state: 'done' }, t('ask.ended')))))
        : h('div', { class: 'reply' }, h('div', { class: 'line' }, workBtn('inquiries.reopen', t('ask.reopen'), async () => { if (await send('inquiries.reopen', { id: q.id })) { Object.assign(S(), { step: 'new', id: q.id }); draw() } }), q.task ? btn(t('ask.open_task'), () => openTask(q.task)) : null)))
  }
  function side(q) {
    const o = q.order, p = product(q.product_id), offer = p && offerOf(p), b = X.buyers?.get(q.buyer_id)
    return h('div', { class: 'csside' },
      h('h3', {}, t('orders.order')), o ? infoTable([[[t('orders.no'), [shopName(o.channel_id), h('div', {}, link(o.no, () => orderPop(q.line_id)))]]], [[t('sell.goods'), [o.name, sub(`${optionName(o.option)} · ${comma(o.qty)}`)]]], [[t('orders.amount'), money(o.amount)]], [[t('orders.step'), orderBadge(o.state)]], [[t('ship.track'), o.track ? [carrierName(o.carrier), h('div', {}, o.track)] : '-']]]) : h('div', { class: 'meta' }, t('ask.no_order')),
      h('h3', {}, t('buyers.buyer')), q.buyer_id ? infoTable([[[t('buyers.name'), link(who(q), () => buyerPop(q.buyer_id))]], b ? [[t('buyers.orders'), `${t('buyers.times', { n: b.count })} · ${money(b.spent)}`]] : null, q.note ? [[t('buyers.note'), q.note]] : null]) : h('div', { class: 'meta' }, t('ask.no_buyer')),
      p ? [h('h3', {}, t('sell.goods')), infoTable([[[t('pool.name'), link(p.name, () => open('edit', p.id))]], [[t('pool.here'), comma(hereOf(p))]], [[t('ask.supplier_stock'), stockText(offer?.stock)]]])] : null)
  }
  function view() {
    const s = S(), rows = L.asks.filter((q) => pass(q, s)), list = listed(s)
    const q = list.find((x) => x.id === s.id) ?? list[0]
    const set = (k) => (v) => { s[k] = v; s.id = null; draw() }
    const search = () => { s.q = s.typed.trim(); s.id = null; draw() }
    return [
      condTable([[[t('grid.picks'), [select(s.i, [['', t('ask.all_inlets')], ...M.inlets.map((i) => [i.id, i.name])], set('i'), { 'aria-label': t('ask.inlet') }), select(s.kind, [['', t('ask.all_kinds')], ...KINDS.map((k) => [k, t('kind.' + k)])], set('kind'), { 'aria-label': t('ask.kind') }),
        input(s.typed, (v) => { s.typed = v }, { class: 'q', 'data-k': 'asks-q', 'aria-label': t('grid.word'), placeholder: t('ask.words'), onkeydown: (e) => e.key === 'Enter' && !e.isComposing && search() }), btn([svg('search', 13), t('grid.search')], search, 'accent', { 'data-search': true }),
        s.q || s.kind || s.i || s.buyer ? btn(t('grid.reset'), () => { Object.assign(s, { kind: '', i: '', q: '', typed: '', buyer: '', id: null }); draw() }) : null, s.buyer ? badge(X.buyers?.get(s.buyer)?.no ?? t('buyers.buyer')) : null]]]], 1),
      stepBar(t('ask.state'), [...STEP.map((k) => [k, t('ask.states.' + k)]), ['', t('grid.all')]], s.step, (v) => v ? rows.filter((x) => x.state === v).length : rows.length, set('step')),
      h('div', { class: 'tools' }, h('div', { class: 'line' }, workBtn('inquiries.pull', t('ask.pull'), pull), btn(t('ask.paste'), pastePop)), h('div', { class: 'line end' }, btn(nameOf('inlets'), () => open('inlets')))),
      M.inlets.length || L.asks.length ? h('div', { class: 'cs' },
        h('div', { class: 'cslist', 'data-scroll': 'cslist' }, list.length ? list.map((x) => h('button', { type: 'button', class: 'csrow' + (x === q ? ' on' : ''), 'aria-pressed': String(x === q), onclick: () => { s.id = x.id; draw() } }, h('div', { class: 'cstop' }, h('b', {}, who(x)), h('span', {}, x.at.startsWith(M.today) ? x.at.slice(11) : x.at.slice(5, 10))), h('div', { class: 'cstext' }, lastSaid(x)), h('div', { class: 'cstag' }, badge(t('kind.' + x.kind)), h('span', { class: 'sub' }, inletName(x.inlet_id))))) : h('div', { class: 'none' }, t('ask.empty'))),
        q ? talk(q) : h('div', { class: 'none' }, t('ask.none_picked')), q ? side(q) : null) : h('div', { class: 'none' }, t('ask.start'), ' ', btn(t('inlets.add'), () => inletPop(null)))]
  }
  return { needs: ['asks', 'products', 'buyers'], view, preset: (set) => { const s = S(); Object.assign(s, { step: 'new', kind: '', i: '', q: '', typed: '', buyer: '', id: null }, set) } }
})()

/** What to do at each mail service before it lets another program in. */
const MAIL_HELP = [[/@(gmail|googlemail)\.com$/, 'gmail', 'https://myaccount.google.com/apppasswords'], [/@naver\.com$/, 'naver', 'https://mail.naver.com/'], [/@(daum|hanmail)\.net$/, 'daum', 'https://mail.daum.net/'], [/@kakao\.com$/, 'kakao', 'https://mail.kakao.com/'], [/@(icloud|me|mac)\.com$/, 'icloud', 'https://account.apple.com/'],
  [/@yahoo\.co\.jp$/, 'yahoo_jp', 'https://mail.yahoo.co.jp/'], [/@(yahoo\.|ymail\.com|rocketmail\.com|aol\.com)/, 'yahoo', 'https://login.yahoo.com/account/security'], [/@(qq|foxmail|163|126|yeah)\.(com|net)$/, 'code', null], [/@fastmail\.com$/, 'fastmail', 'https://app.fastmail.com/settings/security'], [/@(outlook|hotmail|live|msn)\./, 'outlook', null]]
function mailHelp(address) {
  const m = MAIL_HELP.find(([re]) => re.test(address.trim().toLowerCase()))
  if (!m) return hint(t(address.includes('@') ? 'inlets.mail.other' : 'inlets.mail.any'))
  return h('div', { class: 'hint' + (m[1] === 'outlook' ? ' danger' : '') }, t('inlets.mail.' + m[1]), m[2] ? [' ', link(t('inlets.mail.open'), () => openUrl(m[2]))] : null)
}
const HELP_URL = { channel: 'https://desk.channel.io/', freshdesk: 'https://support.freshdesk.com/support/solutions/articles/215517-how-to-find-your-api-key' }

function inletPop(i, kind = 'channel') {
  const n = { kind: i?.kind ?? kind, name: i?.name ?? '', v: { ...(i?.config ?? {}) }, who: '' }
  const fields = () => [...INLET[n.kind].need.map((x) => [...x, true]), ...(INLET[n.kind].more ?? []).map((x) => [...x, false])]
  const values = () => Object.fromEntries([...fields().map(([k]) => [k, (n.v[k] ?? '').trim()]), ...(n.kind === 'file' ? [['mall', n.v.mall ?? '']] : [])].filter((x) => x[1]))
  const lacks = () => INLET[n.kind].need.some(([k, type]) => !(n.v[k] ?? '').trim() && !(i && type === 'password'))
  const args = () => ({ id: i?.id, kind: n.kind, name: n.name.trim(), values: values() })
  async function test() {
    if (lacks()) return toast(t('error.need_values'), 'info')
    const r = await send('inquiries.inlet_check', args())
    if (r && !r.running) { n.who = r.who || t('inlets.connected'); draw() }
  }
  async function save() {
    if (lacks()) return toast(t('error.need_values'), 'info')
    const r = await send('inquiries.inlet_save', args())
    if (!r) return
    closePop()
    if (r.running) return
    toast(t('common.saved'))
    if (!i && n.kind !== 'file') send('inquiries.pull', { ids: [r.id] })
  }
  async function remove() { if (await confirmAsk(t('inlets.remove_ask', { name: i.name }), t('inlets.remove_text'), t('inlets.remove'), true) && await send('inquiries.inlet_remove', { id: i.id })) { closePop(); toast(t('inlets.removed')) } }
  popup(i ? `${t('ask.inlet')} · ${i.name}` : t('inlets.add'), () => [formTable([
    [[t('inlets.kind'), i ? t(`inlet.${n.kind}.name`) : h('div', { class: 'kinds' }, Object.entries(INLET).map(([k, x]) => h('button', { type: 'button', class: n.kind === k ? 'on' : '', 'aria-pressed': String(n.kind === k), onclick: () => { n.kind = k; n.who = ''; draw() } }, h('b', {}, t(`inlet.${k}.name`)), sub(t('inlets.reply.' + x.reply)))))]],
    ...fields().map(([k, type, must]) => [[t('inlets.field.' + k), [input(n.v[k] ?? '', (v) => { n.v[k] = v; n.who = ''; if (k === 'address') draw() }, { type, class: 'long', autocomplete: 'off', spellcheck: 'false', 'data-k': 'in-' + k, 'aria-label': t('inlets.field.' + k), placeholder: i && type === 'password' ? t('inlets.kept') : has('inlets.eg.' + k) ? t('inlets.eg.' + k) : '' }),
      k === 'password' ? mailHelp(n.v.address ?? '') : null], must]]),
    n.kind === 'file' ? [[t('inlets.mall'), [select(n.v.mall ?? '', [['', t('inlets.mall_auto')], ['naver', t('channel.naver')], ['coupang', t('channel.coupang')]], (v) => { n.v.mall = v }, { 'aria-label': t('inlets.mall') }), hint(t('inlets.mall_hint'))]]] : null,
    [[t('inlets.name'), input(n.name, (v) => { n.name = v }, { 'data-k': 'in-name', 'aria-label': t('inlets.name'), placeholder: t(`inlet.${n.kind}.name`) })]],
    n.kind === 'file' ? null : [[t('inlets.check'), [workBtn('inquiries.inlet_check', t('inlets.check'), test), n.who ? [badge(t('inlets.connected'), 'okay'), n.who === t('inlets.connected') ? null : n.who] : null]]],
  ]), has('inlets.steps.' + n.kind) ? hint(t('inlets.steps.' + n.kind), HELP_URL[n.kind] ? [' ', link(t('inlets.where'), () => openUrl(HELP_URL[n.kind]))] : null) : null],
  { w: 640, foot: () => [workBtn('inquiries.inlet_save', t('common.save'), save, 'accent'), i ? btn(t('inlets.remove'), remove, 'danger') : null, btn(t('common.close'), () => closePop())] })
}

SCREENS.inlets = (() => {
  async function pull(rows, clear) {
    const list = rows.filter((r) => r.kind !== 'file')
    if (!list.length) return toast(t('ask.no_auto'), 'info')
    const r = await send('inquiries.pull', { ids: idsOf(list) })
    if (!r) return
    clear?.()
    draw()
    if (!r.running) r.error ? toast(said(r.error) ?? r.error, 'error') : toast(r.n ? t('ask.got', { n: r.n }) : t('ask.got_none'), r.n ? 'ok' : 'info')
  }
  async function file(i, path) {
    const r = await readSheet('inquiries.file', (p, password) => call('inquiries.file', { inlet_id: i.id, path: p, password }), path)
    if (r?.n != null) toast(r.n ? t('ask.got', { n: r.n }) : t('ask.file_same', { n: r.all }), r.n ? 'ok' : 'info')
  }
  const spec = () => ({
    rows: M.inlets, empty: [t('inlets.empty'), ' ', btn(t('inlets.add'), () => inletPop(null))],
    tools: (rows, clear) => [workBtn('inquiries.pull', t('ask.pull_picked'), need(rows, () => pull(rows, clear)), 'accent')], right: [btn([svg('plus', 13), t('inlets.add')], () => inletPop(null))],
    cols: [
      { h: [t('inlets.name'), t('inlets.account')], cls: 'wide', cell: (r) => [link(r.name, () => inletPop(r), { class: 'link b' }), sub(r.who)] },
      { h: t('inlets.kind'), cell: (r) => t(`inlet.${r.kind}.name`) },
      { h: t('inlets.answer'), cell: (r) => t('inlets.reply.' + INLET[r.kind].reply) },
      { h: t('inlets.last'), cls: 'some', cell: (r) => [r.last_at ?? '-', r.error ? h('div', { class: 'sub danger' }, said(r.error) ?? r.error) : null] },
      { h: t('ask.states.new'), cls: 'r', cell: (r) => r.wait ? link(comma(r.wait), () => open('asks', { i: r.id })) : '-' },
      { h: t('common.use'), cls: 'c', cell: (r) => sw(r.on, () => send('inquiries.inlet_on', { id: r.id, on: !r.on }), t('common.use_of', { name: r.name })) },
      { h: t('grid.work'), cls: 'c', cell: (r) => h('div', { class: 'line nowrap mid' }, r.kind === 'file' ? workBtn('inquiries.file', [svg('upload', 13), t('ask.up_file')], () => file(r)) : null, btn(t('common.edit'), () => inletPop(r))) },
    ],
  })
  return { needs: [], view: () => grid('inlets', spec()), files: ([f]) => { const list = M.inlets.filter((i) => i.kind === 'file'); list.length === 1 ? file(list[0], f.path) : toast(t(list.length ? 'ask.drop_many' : 'ask.no_file_inlet'), 'info') } }
})()
