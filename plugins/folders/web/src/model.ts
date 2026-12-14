// Pure computations over the app's tasks and the plugin's folder tables.

export type Status = 'backlog' | 'todo' | 'in_progress' | 'in_review' | 'done' | 'canceled'
export const STATUSES: Status[] = ['backlog', 'todo', 'in_progress', 'in_review', 'done', 'canceled']
const CLOSED: Status[] = ['done', 'canceled']

export interface Task {
  id: string
  ref: string
  title: string | null
  status: Status | null
  project: string | null
  body?: string | null
  meta?: Record<string, unknown>
}
export interface Kind {
  id: string
  name: string | null
  emoji: string
  preset: number
}
export interface Folder {
  id: string
  project: string | null
  parent_id: string | null
  kind: string
  name: string
  emoji: string | null
  archived_at: number | null
  created_at: number
}
export interface Tree {
  kinds: Kind[]
  folders: Folder[]
  links: { task_id: string; folder_id: string }[]
  cells: { container: string; entry: string; x: number; y: number }[]
}

/** `null` is the desktop. */
export type Place = string | null
export const containerKey = (p: Place) => (p ? `folder:${p}` : 'desktop')
export const isOpen = (t: Task) => !CLOSED.includes(t.status ?? 'todo')

export class Model {
  readonly tree: Tree
  readonly tasks: Task[]
  readonly byId: Map<string, Folder>
  private readonly link: Map<string, string>
  private readonly projectFolder: Map<string, string>

  constructor(tree: Tree, tasks: Task[]) {
    this.tree = tree
    this.tasks = tasks
    this.byId = new Map(tree.folders.map((f) => [f.id, f]))
    this.link = new Map(tree.links.map((l) => [l.task_id, l.folder_id]))
    this.projectFolder = new Map(
      tree.folders.filter((f) => f.kind === 'project' && !f.archived_at && f.project).map((f) => [f.project as string, f.id]),
    )
  }

  /** Visible folders only: a folder under an archived one is hidden with it. */
  live(id: string): boolean {
    for (let f = this.byId.get(id); f; f = f.parent_id ? this.byId.get(f.parent_id) : undefined) if (f.archived_at) return false
    return this.byId.has(id)
  }

  /** Where a task shows: its folder, else its project's folder, else the desktop. */
  placeOf(t: Task): Place {
    const f = this.link.get(t.id)
    if (f && this.live(f)) return f
    return (t.project && this.projectFolder.get(t.project)) || null
  }

  folders(at: Place): Folder[] {
    return this.tree.folders.filter((f) => f.parent_id === at && !f.archived_at).sort((a, b) => a.name.localeCompare(b.name))
  }

  openTasks(at: Place): Task[] {
    return this.tasks.filter((t) => isOpen(t) && this.placeOf(t) === at)
  }

  /** Root first. */
  path(at: Place): Folder[] {
    const out: Folder[] = []
    for (let f = at ? this.byId.get(at) : undefined; f; f = f.parent_id ? this.byId.get(f.parent_id) : undefined) out.unshift(f)
    return out
  }

  subtree(id: string): Set<string> {
    const out = new Set([id])
    let grew = true
    while (grew) {
      grew = false
      for (const f of this.tree.folders) if (f.parent_id && out.has(f.parent_id) && !out.has(f.id)) (out.add(f.id), (grew = true))
    }
    return out
  }

  /** Tasks in the folder and every folder under it, done ones included. */
  tasksUnder(id: string): Task[] {
    const sub = this.subtree(id)
    return this.tasks.filter((t) => {
      const p = this.placeOf(t)
      return p !== null && sub.has(p)
    })
  }

  counts(id: string): Record<Status, number> {
    const c = Object.fromEntries(STATUSES.map((s) => [s, 0])) as Record<Status, number>
    for (const t of this.tasksUnder(id)) c[t.status ?? 'todo']++
    return c
  }

  kind(id: string): Kind | undefined {
    return this.tree.kinds.find((k) => k.id === id)
  }

  emojiOf(f: Folder): string {
    return f.emoji ?? this.kind(f.kind)?.emoji ?? '📁'
  }

  archive(): { tasks: Task[]; folders: Folder[] } {
    return {
      tasks: this.tasks.filter((t) => !isOpen(t)),
      folders: this.tree.folders.filter((f) => f.archived_at && f.kind !== 'project'),
    }
  }
}

/** Saved cells first, then the first empty cells in reading order. */
export function layout(entries: string[], saved: Map<string, { x: number; y: number }>, columns: number): Map<string, { x: number; y: number }> {
  const cols = Math.max(1, columns)
  const out = new Map<string, { x: number; y: number }>()
  const taken = new Set<string>()
  for (const e of entries) {
    const c = saved.get(e)
    if (c && c.x < cols && !taken.has(`${c.x},${c.y}`)) (out.set(e, c), taken.add(`${c.x},${c.y}`))
  }
  let i = 0
  for (const e of entries) {
    if (out.has(e)) continue
    while (taken.has(`${i % cols},${Math.floor(i / cols)}`)) i++
    const c = { x: i % cols, y: Math.floor(i / cols) }
    out.set(e, c)
    taken.add(`${c.x},${c.y}`)
  }
  return out
}

/** Noto Emoji file name: code points in hex without FE0F, joined by `-`. */
export function emojiFile(e: string): string {
  return [...e]
    .map((c) => c.codePointAt(0) ?? 0)
    .filter((cp) => cp !== 0xfe0f)
    .map((cp) => cp.toString(16))
    .join('-')
}

export function matches(t: Task, c: { q: string; status: string; topic: string | null }): boolean {
  const q = c.q.trim().toLowerCase()
  if (q && !`${t.title ?? ''} ${t.body ?? ''} ${t.ref}`.toLowerCase().includes(q)) return false
  if (c.status && c.status !== 'all' && t.status !== c.status) return false
  if (c.topic && t.meta?.topic !== c.topic) return false
  return true
}
