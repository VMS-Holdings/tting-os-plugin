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

export type MenuItem = { id: string; label: string; danger?: boolean; disabled?: boolean } | { separator: true }

type Waiter = { resolve: (v: unknown) => void; reject: (e: Error) => void }
const waiting = new Map<number, Waiter>()
let seq = 0
const post = (msg: Record<string, unknown>) => parent.postMessage(msg, '*')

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
export const dragStart = (label: string) => post({ kind: 'drag_start', label })
export const dragEnd = () => post({ kind: 'drag_end' })

type Handlers = {
  init: (m: Init) => void
  context: (c: Context) => void
  event: (e: { kind: string; data: Record<string, unknown> }) => void
  tick: () => void
}

export function connect(h: Handlers): void {
  window.addEventListener('message', (e) => {
    if (e.source !== parent) return
    const m = (e.data ?? {}) as Record<string, unknown>
    const w = typeof m.seq === 'number' ? waiting.get(m.seq) : undefined
    switch (m.kind) {
      case 'init':
        h.init(m as unknown as Init)
        break
      case 'context':
        if (m.context) h.context(m.context as Context)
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
  })
  post({ kind: 'ready' })
}
