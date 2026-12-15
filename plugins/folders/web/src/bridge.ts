// The postMessage bridge to the tting-os shell. The plugin draws only inside its frame; menus, confirmations and
// drag previews outside it are asked from the shell.

export interface Context {
  workspace: string | null
  q: string
  status: string
  topic: string | null
}

export interface Init {
  lang: string
  theme: 'light' | 'dark'
  tokens_css?: string
  locale_messages: Record<string, unknown>
  context: Context | null
}

/** A Finder file the shell copied into this plugin's data folder (needs `filesystem: data`). */
export interface DroppedFile {
  path: string
  name: string
  size: number
}

export type MenuItem = { id: string; label: string; danger?: boolean; disabled?: boolean } | { separator: true }

type Waiter = { resolve: (v: unknown) => void; reject: (e: Error) => void }
const waiting = new Map<number, Waiter>()
let seq = 0
type Msg = Record<string, unknown>
// WebKit can report a strict-mode tail-call postMessage as coming from the shell itself, so after `ready` the
// shell hands over a MessagePort and both sides talk over it. Shells without ports still get window messages.
let port: MessagePort | null = null
let started = false
let heard = false
let receive: (m: Msg) => void = () => {}

function toParent(msg: Msg): void {
  parent.postMessage(msg, '*')
}

function post(msg: Msg): void {
  if (port) port.postMessage(msg)
  else toParent(msg)
}

window.addEventListener('message', (e) => {
  if (e.source !== parent) return
  const m = (e.data ?? {}) as Msg
  if (m.kind === 'connect' && e.ports[0]) {
    port?.close()
    port = e.ports[0]
    port.onmessage = (ev) => receive((ev.data ?? {}) as Msg)
    if (started) port.postMessage({ kind: 'ready' })
    return
  }
  if (port) return
  if (m.kind === 'init') heard = true
  receive(m)
})

function start(): void {
  started = true
  if (port) {
    port.postMessage({ kind: 'ready' })
    return
  }
  const nonce = Math.random().toString(36).slice(2)
  let left = 40
  const ask = () => {
    if (port || heard || left-- <= 0) return
    toParent({ kind: 'ready', port: true, nonce })
    setTimeout(ask, 250)
  }
  ask()
}

function ask<T>(msg: Record<string, unknown>): Promise<T> {
  return new Promise((resolve, reject) => {
    waiting.set(++seq, { resolve: resolve as (v: unknown) => void, reject })
    post({ ...msg, seq })
  })
}

/** The plugin's own server (folders, kinds, cells). */
export const call = <T>(method: string, args: Record<string, unknown> = {}) => ask<T>({ kind: 'call', method, args })
/** An app RPC through the shell, checked against permissions.app. */
export const host = <T>(method: string, args: Record<string, unknown> = {}) => ask<T>({ kind: 'host', method, args })
export const menu = (x: number, y: number, items: MenuItem[]) => ask<string | null>({ kind: 'menu', x, y, items })
export const confirm = (title: string, body: string, confirmLabel: string, danger = false) =>
  ask<boolean>({ kind: 'confirm', title, body, confirm: confirmLabel, danger })
export const openTask = (ref: string) => post({ kind: 'open_task', ref })
export const toast = (text: string, level: 'info' | 'ok' | 'warn' | 'error' = 'info') => post({ kind: 'toast', text, level })
/** `ref` lets the shell's drop targets outside the frame (the status tabs) move the task. */
export const dragStart = (label: string, ref?: string) => post({ kind: 'drag_start', label, ref })
export const dragEnd = () => post({ kind: 'drag_end' })

type Handlers = {
  init: (m: Init) => void
  theme: (theme: 'light' | 'dark', tokensCss?: string) => void
  files: (items: DroppedFile[], x: number, y: number) => void
  context: (c: Context) => void
  event: (e: { kind: string; data: Record<string, unknown> }) => void
  tick: () => void
}

/** Files dropped straight on the frame: the shell stores them like its own drops. */
export const importFiles = (files: File[], x: number, y: number) => ask<{ items: DroppedFile[] }>({ kind: 'import_files', files, x, y })

export function connect(h: Handlers): void {
  receive = (m) => {
    const w = typeof m.seq === 'number' ? waiting.get(m.seq) : undefined
    switch (m.kind) {
      case 'init':
        h.init(m as unknown as Init)
        break
      case 'context':
        if (m.context) h.context(m.context as Context)
        break
      case 'theme':
        if (m.theme === 'light' || m.theme === 'dark') h.theme(m.theme, typeof m.tokens_css === 'string' ? m.tokens_css : undefined)
        break
      case 'files':
        if (Array.isArray(m.items)) h.files(m.items as DroppedFile[], Number(m.x ?? 0), Number(m.y ?? 0))
        break
      case 'event':
        h.event(m.event as { kind: string; data: Record<string, unknown> })
        break
      case 'tick':
        h.tick()
        break
      case 'result': {
        if (!w) break
        waiting.delete(m.seq as number)
        const err = m.error as { message?: string } | undefined
        if (m.ok) w.resolve(m.value)
        else w.reject(new Error(err?.message ?? 'error'))
        break
      }
      case 'menu_result':
        if (w) (waiting.delete(m.seq as number), w.resolve(m.id ?? null))
        break
      case 'confirm_result':
        if (w) (waiting.delete(m.seq as number), w.resolve(!!m.ok))
        break
    }
  }
  start()
}
