// The Folders view: a desktop of folder and task icons, a path bar, an archive in the corner.
import * as React from 'react'
import * as bridge from './bridge'
import type { Context, Init } from './bridge'
import { Emoji, Picker } from './Emoji'
import { translator, type T } from './i18n'
import { containerKey, isOpen, layout, matches, Model, STATUSES, type Folder, type Place, type Status, type Task, type Tree } from './model'

const CELL = 104
const ICON = 44
const TASKS_LIMIT = 2000
const DRAG_TYPE = 'application/x-tting-folders'
type Drag = { type: 'folder' | 'task'; id: string }
type Dialog =
  | { kind: 'new'; parent: Place }
  | { kind: 'rename'; folder: Folder }
  | { kind: 'kind'; folder: Folder }
  | { kind: 'emoji'; folder: Folder }
  | { kind: 'info'; folder: Folder }

const ARCHIVE = 'archive'

export function App({ init }: { init: Init }) {
  const t = React.useMemo(() => translator(init.locale_messages, init.lang), [init])
  const [ctx, setCtx] = React.useState<Context>(init.context ?? { workspace: null, q: '', status: 'all', topic: null })
  const [tree, setTree] = React.useState<Tree | null>(null)
  const [tasks, setTasks] = React.useState<Task[]>([])
  const [at, setAt] = React.useState<Place | typeof ARCHIVE>(null)
  const [dialog, setDialog] = React.useState<Dialog | null>(null)
  const [error, setError] = React.useState<string | null>(null)
  const workspace = ctx.workspace ?? 'default'

  const fail = React.useCallback(
    (e: unknown) => {
      const code = e instanceof Error ? e.message : String(e)
      const known = t(`error.${code}`)
      bridge.toast(known === `error.${code}` ? t('error.generic', { message: code }) : known, 'error')
    },
    [t],
  )

  const reload = React.useCallback(async () => {
    try {
      const [tr, list] = await Promise.all([
        bridge.call<Tree>('tree', { workspace }),
        bridge.host<{ items: Task[] }>('app.tasks', { workspace, limit: TASKS_LIMIT }),
      ])
      setTree(tr)
      setTasks(list.items)
      setError(null)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    }
  }, [workspace])

  React.useEffect(() => {
    void reload()
  }, [reload])

  const placeRef = React.useRef<Place>(null)
  const addFiles = React.useCallback(
    async (files: bridge.DroppedFile[]) => {
      const to = placeRef.current
      const project = (to && tree?.folders.find((f) => f.id === to)?.project) ?? null
      try {
        for (const f of files) {
          const task = await bridge.host<Task>('app.capture', { workspace, kind: 'task', title: f.name, body: f.path, ...(project ? { project } : {}) })
          if (to) await bridge.call('task_place', { task_id: task.id, folder_id: to, project })
        }
        bridge.toast(t('ui.files_added', { count: files.length }), 'ok')
      } catch (e) {
        fail(e)
      }
      await reload()
    },
    [tree, workspace, t, fail, reload],
  )

  React.useEffect(() => {
    const h = { context: setCtx, event: () => void reload(), tick: () => void reload(), files: (items: bridge.DroppedFile[]) => void addFiles(items) }
    handlers.current = h
  }, [reload, addFiles])

  const run = React.useCallback(
    async (job: () => Promise<unknown>) => {
      try {
        await job()
      } catch (e) {
        fail(e)
      }
      await reload()
    },
    [fail, reload],
  )

  if (error && !tree) return <p className="state">{t('error.generic', { message: error })}</p>
  if (!tree) return <p className="state">{t('emoji.loading')}</p>
  const m = new Model(tree, tasks)
  const place: Place = at === ARCHIVE ? null : at && m.live(at) ? at : null
  placeRef.current = place
  const onFileDrop = (e: React.DragEvent) => {
    if (!e.dataTransfer.types.includes('Files')) return
    e.preventDefault()
    bridge.importFiles(Array.from(e.dataTransfer.files), e.clientX, e.clientY).then((r) => addFiles(r.items), fail)
  }

  const moveInto = (d: Drag, to: Place) =>
    run(async () => {
      if (d.type === 'folder') {
        if (d.id === to) return
        await bridge.call('folder_move', { id: d.id, parent_id: to })
      } else {
        const task = tasks.find((x) => x.id === d.id)
        await bridge.call('task_place', { task_id: d.id, folder_id: to, project: task?.project ?? null })
      }
    })

  const finish = (task: Task) => run(() => bridge.host('app.finish', { ref: task.ref }))
  const cancel = (task: Task) => run(() => bridge.host('app.move', { ref: task.ref, status: 'canceled' }))
  const archiveFolder = (f: Folder) =>
    run(async () => {
      const open = m.tasksUnder(f.id).filter(isOpen)
      if (open.length && !(await bridge.confirm(t('confirm.archive_title'), t('confirm.archive_body', { count: open.length }), t('menu.archive'), true))) return
      for (const task of open) await bridge.host('app.move', { ref: task.ref, status: 'canceled' })
      await bridge.call('folder_archive', { id: f.id, archived: true })
    })
  const dropOnArchive = (d: Drag) => {
    if (d.type === 'task') {
      const task = tasks.find((x) => x.id === d.id)
      if (task) void finish(task)
    } else {
      const f = m.byId.get(d.id)
      if (f && f.kind !== 'project') void archiveFolder(f)
    }
  }

  const folderMenu = async (e: React.MouseEvent, f: Folder) => {
    e.preventDefault()
    const project = f.kind === 'project'
    const id = await bridge.menu(e.clientX, e.clientY, [
      { id: 'open', label: t('menu.open') },
      { separator: true },
      { id: 'rename', label: t('menu.rename'), disabled: project },
      { id: 'emoji', label: t('menu.emoji') },
      { id: 'kind', label: t('menu.kind'), disabled: project },
      { id: 'info', label: t('menu.info') },
      { separator: true },
      ...(f.parent_id && !project ? [{ id: 'top', label: t('menu.to_desktop') }] : []),
      { id: 'archive', label: t('menu.archive'), disabled: project, danger: true },
    ])
    if (id === 'open') setAt(f.id)
    else if (id === 'rename') setDialog({ kind: 'rename', folder: f })
    else if (id === 'emoji') setDialog({ kind: 'emoji', folder: f })
    else if (id === 'kind') setDialog({ kind: 'kind', folder: f })
    else if (id === 'info') setDialog({ kind: 'info', folder: f })
    else if (id === 'top') void moveInto({ type: 'folder', id: f.id }, null)
    else if (id === 'archive') void archiveFolder(f)
  }

  const taskMenu = async (e: React.MouseEvent, task: Task) => {
    e.preventDefault()
    const inFolder = m.placeOf(task) !== null
    const id = await bridge.menu(e.clientX, e.clientY, [
      { id: 'open', label: t('menu.open') },
      { separator: true },
      ...(inFolder ? [{ id: 'top', label: t('menu.to_desktop') }] : []),
      { id: 'finish', label: t('menu.finish') },
      { id: 'cancel', label: t('menu.cancel'), danger: true },
    ])
    if (id === 'open') bridge.openTask(task.ref)
    else if (id === 'top') void moveInto({ type: 'task', id: task.id }, null)
    else if (id === 'finish') void finish(task)
    else if (id === 'cancel') void cancel(task)
  }

  const emptyMenu = async (e: React.MouseEvent) => {
    e.preventDefault()
    const id = await bridge.menu(e.clientX, e.clientY, [{ id: 'new', label: t('menu.new_folder') }])
    if (id === 'new') setDialog({ kind: 'new', parent: place })
  }

  return (
    <div className="app" data-theme-root onDragOver={(e) => e.dataTransfer.types.includes('Files') && e.preventDefault()} onDrop={onFileDrop}>
      <Crumbs m={m} at={at} t={t} onGo={setAt} onDrop={moveInto} />
      {at === ARCHIVE ? (
        <ArchiveView m={m} t={t} run={run} />
      ) : (
        <Desk
          m={m}
          t={t}
          place={place}
          workspace={workspace}
          ctx={ctx}
          onOpenFolder={setAt}
          onDrop={moveInto}
          onFolderMenu={folderMenu}
          onTaskMenu={taskMenu}
          onEmptyMenu={emptyMenu}
          run={run}
        />
      )}
      <ArchiveBin t={t} count={m.archive().tasks.length} active={at === ARCHIVE} onOpen={() => setAt(at === ARCHIVE ? null : ARCHIVE)} onDrop={dropOnArchive} />
      {dialog ? <DialogView dialog={dialog} m={m} t={t} lang={init.lang} workspace={workspace} onClose={() => setDialog(null)} run={run} /> : null}
    </div>
  )
}

/** Set by `App`; the bridge calls through it so handlers always see the latest state. */
export const handlers: {
  current: { context: (c: Context) => void; event: () => void; tick: () => void; files: (items: bridge.DroppedFile[]) => void } | null
} = { current: null }

const readDrag = (e: React.DragEvent): Drag | null => {
  try {
    const v = JSON.parse(e.dataTransfer.getData(DRAG_TYPE)) as Drag
    return v.type && v.id ? v : null
  } catch {
    return null
  }
}

function useDropTarget(onDrop: (d: Drag) => void) {
  const [over, setOver] = React.useState(false)
  return {
    over,
    props: {
      onDragOver: (e: React.DragEvent) => {
        if (!e.dataTransfer.types.includes(DRAG_TYPE)) return
        e.preventDefault()
        e.stopPropagation()
        setOver(true)
      },
      onDragLeave: () => setOver(false),
      onDrop: (e: React.DragEvent) => {
        setOver(false)
        const d = readDrag(e)
        if (!d) return
        e.preventDefault()
        e.stopPropagation()
        onDrop(d)
      },
    },
  }
}

const dragProps = (d: Drag, label: string, ref?: string) => ({
  draggable: true,
  onDragStart: (e: React.DragEvent) => {
    e.dataTransfer.setData(DRAG_TYPE, JSON.stringify(d))
    e.dataTransfer.effectAllowed = 'move'
    bridge.dragStart(label, ref)
  },
  onDragEnd: () => bridge.dragEnd(),
})

function Crumbs({ m, at, t, onGo, onDrop }: { m: Model; at: Place | typeof ARCHIVE; t: T; onGo: (p: Place | typeof ARCHIVE) => void; onDrop: (d: Drag, to: Place) => void }) {
  const path = at === ARCHIVE ? [] : m.path(at)
  return (
    <nav className="crumbs" aria-label={t('ui.path')}>
      <Crumb label={t('ui.desktop')} current={at === null} onClick={() => onGo(null)} onDrop={(d) => onDrop(d, null)} />
      {path.map((f, i) => (
        <React.Fragment key={f.id}>
          <span className="sep" aria-hidden>
            ›
          </span>
          <Crumb
            label={f.name}
            emoji={m.emojiOf(f)}
            current={i === path.length - 1}
            onClick={() => onGo(f.id)}
            onDrop={(d) => onDrop(d, f.id)}
          />
        </React.Fragment>
      ))}
      {at === ARCHIVE ? (
        <>
          <span className="sep" aria-hidden>
            ›
          </span>
          <Crumb label={t('ui.archive')} emoji="🗄️" current onClick={() => onGo(ARCHIVE)} />
        </>
      ) : null}
    </nav>
  )
}

function Crumb({ label, emoji, current, onClick, onDrop }: { label: string; emoji?: string; current: boolean; onClick: () => void; onDrop?: (d: Drag) => void }) {
  const drop = useDropTarget((d) => onDrop?.(d))
  return (
    <button type="button" className="crumb" data-current={current ? '' : undefined} data-over={drop.over ? '' : undefined} onClick={onClick} {...(onDrop ? drop.props : {})}>
      {emoji ? <Emoji char={emoji} size={16} /> : null}
      <span>{label}</span>
    </button>
  )
}

function Desk(p: {
  m: Model
  t: T
  place: Place
  workspace: string
  ctx: Context
  onOpenFolder: (id: string) => void
  onDrop: (d: Drag, to: Place) => void
  onFolderMenu: (e: React.MouseEvent, f: Folder) => void
  onTaskMenu: (e: React.MouseEvent, t: Task) => void
  onEmptyMenu: (e: React.MouseEvent) => void
  run: (job: () => Promise<unknown>) => Promise<void>
}) {
  const { m, t, place } = p
  const ref = React.useRef<HTMLDivElement>(null)
  const [width, setWidth] = React.useState(800)
  React.useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const ro = new ResizeObserver(([e]) => setWidth(e?.contentRect.width ?? 800))
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  const columns = Math.max(1, Math.floor(width / CELL))
  const folders = m.folders(place)
  const tasks = m.openTasks(place).filter((x) => matches(x, p.ctx))
  const container = containerKey(place)
  const entries = [...folders.map((f) => `folder:${f.id}`), ...tasks.map((x) => `task:${x.id}`)]
  const saved = new Map(m.tree.cells.filter((c) => c.container === container).map((c) => [c.entry, { x: c.x, y: c.y }]))
  const cells = layout(entries, saved, columns)
  const rows = Math.max(...[...cells.values()].map((c) => c.y + 1), 1)

  const onDropCell = (e: React.DragEvent) => {
    const d = readDrag(e)
    if (!d || !ref.current) return
    e.preventDefault()
    const r = ref.current.getBoundingClientRect()
    const x = Math.min(columns - 1, Math.max(0, Math.floor((e.clientX - r.left) / CELL)))
    const y = Math.max(0, Math.floor((e.clientY - r.top + ref.current.scrollTop) / CELL))
    const entry = `${d.type}:${d.id}`
    if (!entries.includes(entry)) return
    void p.run(() => bridge.call('cell_set', { workspace: p.workspace, container, entry, x, y }))
  }

  return (
    <div
      ref={ref}
      className="desk"
      onContextMenu={p.onEmptyMenu}
      onDragOver={(e) => e.dataTransfer.types.includes(DRAG_TYPE) && e.preventDefault()}
      onDrop={onDropCell}
      data-container={container}
    >
      <div className="grid" style={{ height: rows * CELL + CELL }}>
        {folders.map((f) => (
          <FolderIcon
            key={f.id}
            f={f}
            m={m}
            t={t}
            cell={cells.get(`folder:${f.id}`)}
            onOpen={() => p.onOpenFolder(f.id)}
            onMenu={(e) => p.onFolderMenu(e, f)}
            onDrop={(d) => p.onDrop(d, f.id)}
          />
        ))}
        {tasks.map((x) => (
          <TaskIcon key={x.id} task={x} t={t} cell={cells.get(`task:${x.id}`)} onMenu={(e) => p.onTaskMenu(e, x)} />
        ))}
      </div>
      {entries.length === 0 ? <p className="empty">{t('ui.empty')}</p> : null}
    </div>
  )
}

const cellStyle = (c: { x: number; y: number } | undefined): React.CSSProperties => ({ left: (c?.x ?? 0) * CELL, top: (c?.y ?? 0) * CELL, width: CELL })

function FolderIcon({ f, m, t, cell, onOpen, onMenu, onDrop }: { f: Folder; m: Model; t: T; cell?: { x: number; y: number }; onOpen: () => void; onMenu: (e: React.MouseEvent) => void; onDrop: (d: Drag) => void }) {
  const drop = useDropTarget(onDrop)
  const counts = m.counts(f.id)
  const review = counts.in_review
  return (
    <div
      className="icon"
      role="button"
      tabIndex={0}
      data-folder={f.id}
      data-over={drop.over ? '' : undefined}
      style={cellStyle(cell)}
      onDoubleClick={onOpen}
      onKeyDown={(e) => e.key === 'Enter' && onOpen()}
      onContextMenu={(e) => (e.stopPropagation(), onMenu(e))}
      {...dragProps({ type: 'folder', id: f.id }, f.name)}
      {...drop.props}
    >
      <span className="glyph">
        <Emoji char={m.emojiOf(f)} size={ICON} />
        {review ? (
          <span className="badge" aria-label={t('ui.review', { count: review })} title={t('ui.review', { count: review })}>
            {review}
          </span>
        ) : null}
      </span>
      <StatusBar counts={counts} t={t} />
      <span className="label">{f.name}</span>
    </div>
  )
}

function StatusBar({ counts, t }: { counts: Record<Status, number>; t: T }) {
  const total = STATUSES.reduce((n, s) => n + counts[s], 0)
  if (!total) return <span className="bar empty" aria-hidden />
  const title = STATUSES.filter((s) => counts[s]).map((s) => `${t(`status.${s}`)} ${counts[s]}`).join(' · ')
  return (
    <span className="bar" title={title} aria-label={title}>
      {STATUSES.filter((s) => counts[s]).map((s) => (
        <span key={s} className={`seg s-${s}`} style={{ flexGrow: counts[s] }} />
      ))}
    </span>
  )
}

function TaskIcon({ task, t, cell, onMenu }: { task: Task; t: T; cell?: { x: number; y: number }; onMenu: (e: React.MouseEvent) => void }) {
  const title = task.title || t('ui.untitled')
  return (
    <div
      className="icon task"
      role="button"
      tabIndex={0}
      data-task={task.id}
      data-status={task.status ?? 'todo'}
      style={cellStyle(cell)}
      title={`${title} · ${t(`status.${task.status ?? 'todo'}`)}`}
      onDoubleClick={() => bridge.openTask(task.ref)}
      onKeyDown={(e) => e.key === 'Enter' && bridge.openTask(task.ref)}
      onContextMenu={(e) => (e.stopPropagation(), onMenu(e))}
      {...dragProps({ type: 'task', id: task.id }, title, task.ref)}
    >
      <span className="glyph doc">
        <span className={`dot s-${task.status ?? 'todo'}`} aria-hidden />
        <span className="lines" aria-hidden />
      </span>
      <span className="label">{title}</span>
    </div>
  )
}

function ArchiveBin({ t, count, active, onOpen, onDrop }: { t: T; count: number; active: boolean; onOpen: () => void; onDrop: (d: Drag) => void }) {
  const drop = useDropTarget(onDrop)
  return (
    <button
      type="button"
      className="bin"
      data-over={drop.over ? '' : undefined}
      data-active={active ? '' : undefined}
      title={t('ui.archive_hint')}
      onClick={onOpen}
      {...drop.props}
    >
      <Emoji char="🗄️" size={32} />
      <span>{t('ui.archive')}</span>
      <span className="count">{count}</span>
    </button>
  )
}

function ArchiveView({ m, t, run }: { m: Model; t: T; run: (job: () => Promise<unknown>) => Promise<void> }) {
  const { tasks, folders } = m.archive()
  const taskMenu = async (e: React.MouseEvent, task: Task) => {
    e.preventDefault()
    const id = await bridge.menu(e.clientX, e.clientY, [
      { id: 'open', label: t('menu.open') },
      { id: 'restore', label: t('menu.restore') },
      { separator: true },
      { id: 'delete', label: t('menu.delete'), danger: true },
    ])
    if (id === 'open') bridge.openTask(task.ref)
    if (id === 'restore')
      void run(async () => {
        await bridge.host('app.move', { ref: task.ref, status: 'todo' })
        await bridge.call('task_restore', { task_id: task.id })
      })
    if (id === 'delete')
      void run(async () => {
        await bridge.host('app.delete', { ref: task.ref })
        await bridge.call('task_unlink', { task_id: task.id })
      })
  }
  const folderMenu = async (e: React.MouseEvent, f: Folder) => {
    e.preventDefault()
    const id = await bridge.menu(e.clientX, e.clientY, [{ id: 'restore', label: t('menu.restore') }])
    if (id === 'restore') void run(() => bridge.call('folder_archive', { id: f.id, archived: false }))
  }
  if (!tasks.length && !folders.length) return <p className="empty">{t('ui.archive_empty')}</p>
  return (
    <ul className="archive">
      {folders.map((f) => (
        <li key={f.id} onContextMenu={(e) => void folderMenu(e, f)} data-folder={f.id}>
          <Emoji char={m.emojiOf(f)} size={20} />
          <span className="title">{f.name}</span>
          <span className="meta">{kindLabel(m, f.kind, t)}</span>
        </li>
      ))}
      {tasks.map((x) => (
        <li key={x.id} onContextMenu={(e) => void taskMenu(e, x)} onDoubleClick={() => bridge.openTask(x.ref)} data-task={x.id}>
          <span className={`dot s-${x.status ?? 'done'}`} aria-hidden />
          <span className="title">{x.title || t('ui.untitled')}</span>
          <span className="meta">{t(`status.${x.status ?? 'done'}`)}</span>
        </li>
      ))}
    </ul>
  )
}

function kindLabel(m: Model, id: string, t: T): string {
  const k = m.kind(id)
  return k?.preset ? t(`folder_kind.${k.id}`) : (k?.name ?? id)
}

function DialogView({ dialog, m, t, lang, workspace, onClose, run }: { dialog: Dialog; m: Model; t: T; lang: string; workspace: string; onClose: () => void; run: (job: () => Promise<unknown>) => Promise<void> }) {
  const done = (job: () => Promise<unknown>) => void run(job).then(onClose)
  React.useEffect(() => {
    const esc = (e: KeyboardEvent) => e.key === 'Escape' && onClose()
    window.addEventListener('keydown', esc)
    return () => window.removeEventListener('keydown', esc)
  }, [onClose])
  let body: React.ReactNode
  if (dialog.kind === 'emoji') {
    const f = dialog.folder
    body = (
      <Picker
        lang={lang}
        t={t}
        onPick={(e) => done(() => bridge.call('folder_update', { id: f.id, emoji: e }))}
        onReset={f.emoji ? () => done(() => bridge.call('folder_update', { id: f.id, emoji: null })) : undefined}
      />
    )
  } else if (dialog.kind === 'info') body = <Info f={dialog.folder} m={m} t={t} lang={lang} onClose={onClose} />
  else body = <FolderForm dialog={dialog} m={m} t={t} lang={lang} workspace={workspace} onClose={onClose} done={done} />
  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog">{body}</div>
    </div>
  )
}

function FolderForm({ dialog, m, t, lang, workspace, onClose, done }: { dialog: Exclude<Dialog, { kind: 'emoji' | 'info' }>; m: Model; t: T; lang: string; workspace: string; onClose: () => void; done: (job: () => Promise<unknown>) => void }) {
  const current = dialog.kind === 'new' ? null : dialog.folder
  const [name, setName] = React.useState(current?.name ?? '')
  const [kind, setKind] = React.useState(current?.kind ?? 'folder')
  const [emoji, setEmoji] = React.useState<string | null>(null)
  const [newKind, setNewKind] = React.useState('')
  const [picking, setPicking] = React.useState(false)
  const kinds = m.tree.kinds.filter((k) => k.id !== 'project')
  const NEW = '__new'
  const showName = dialog.kind !== 'kind'
  const showKind = dialog.kind !== 'rename'
  const submit = (e: React.FormEvent) => {
    e.preventDefault()
    done(async () => {
      let k = kind
      if (kind === NEW) k = (await bridge.call<{ id: string }>('kind_create', { workspace, name: newKind, emoji: emoji ?? '📁' })).id
      if (dialog.kind === 'new') await bridge.call('folder_create', { workspace, parent_id: dialog.parent, kind: k, name, emoji: kind === NEW ? null : emoji })
      else await bridge.call('folder_update', { id: dialog.folder.id, ...(showName ? { name } : {}), ...(showKind ? { kind: k } : {}) })
    })
  }
  if (picking) return <Picker lang={lang} t={t} onPick={(e) => (setEmoji(e), setPicking(false))} />
  const title = dialog.kind === 'new' ? t('dialog.new_folder') : dialog.kind === 'rename' ? t('dialog.rename') : t('dialog.kind')
  return (
    <form onSubmit={submit} className="form">
      <h2>{title}</h2>
      {showName ? (
        <label className="field">
          <span>{t('dialog.name')}</span>
          <input className="input" value={name} maxLength={120} autoFocus onChange={(e) => setName(e.target.value)} />
        </label>
      ) : null}
      {showKind ? (
        <label className="field">
          <span>{t('dialog.kind')}</span>
          <select className="input" value={kind} onChange={(e) => setKind(e.target.value)}>
            {kinds.map((k) => (
              <option key={k.id} value={k.id}>
                {k.emoji} {kindLabel(m, k.id, t)}
              </option>
            ))}
            <option value={NEW}>{t('dialog.new_kind')}</option>
          </select>
        </label>
      ) : null}
      {kind === NEW ? (
        <label className="field">
          <span>{t('dialog.kind_name')}</span>
          <input className="input" value={newKind} maxLength={120} onChange={(e) => setNewKind(e.target.value)} />
        </label>
      ) : null}
      {dialog.kind === 'new' ? (
        <button type="button" className="button ghost emoji-choose" onClick={() => setPicking(true)}>
          <Emoji char={emoji ?? m.kind(kind)?.emoji ?? '📁'} size={20} />
          {t('menu.emoji')}
        </button>
      ) : null}
      <div className="actions">
        <button type="button" className="button ghost" onClick={onClose}>
          {t('dialog.cancel')}
        </button>
        <button type="submit" className="button primary" disabled={(showName && !name.trim()) || (kind === NEW && !newKind.trim())}>
          {dialog.kind === 'new' ? t('dialog.create') : t('dialog.save')}
        </button>
      </div>
    </form>
  )
}

function Info({ f, m, t, lang, onClose }: { f: Folder; m: Model; t: T; lang: string; onClose: () => void }) {
  const counts = m.counts(f.id)
  const total = STATUSES.reduce((n, s) => n + counts[s], 0)
  return (
    <div className="form info" data-info={f.id}>
      <h2>
        <Emoji char={m.emojiOf(f)} size={28} /> {f.name}
      </h2>
      <dl>
        <dt>{t('info.kind')}</dt>
        <dd>{kindLabel(m, f.kind, t)}</dd>
        <dt>{t('info.project')}</dt>
        <dd>{f.project ?? t('info.none')}</dd>
        <dt>{t('info.created')}</dt>
        <dd>{new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(f.created_at)}</dd>
      </dl>
      <p className="meta">{t('info.tasks', { count: total })}</p>
      <StatusBar counts={counts} t={t} />
      <ul className="legend">
        {STATUSES.map((s) => (
          <li key={s}>
            <span className={`dot s-${s}`} aria-hidden />
            <span>{t(`status.${s}`)}</span>
            <span className="num">{counts[s]}</span>
          </li>
        ))}
      </ul>
      <div className="actions">
        <button type="button" className="button primary" onClick={onClose}>
          {t('info.close')}
        </button>
      </div>
    </div>
  )
}
