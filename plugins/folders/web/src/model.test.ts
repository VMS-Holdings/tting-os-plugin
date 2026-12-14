import assert from 'node:assert/strict'
import { test } from 'node:test'
import { format } from './i18n.ts'
import { emojiFile, layout, matches, Model, type Task, type Tree } from './model.ts'

const tree: Tree = {
  kinds: [
    { id: 'project', name: null, emoji: '📦', preset: 1 },
    { id: 'epic', name: null, emoji: '🎯', preset: 1 },
  ],
  folders: [
    { id: 'p', project: 'acme/web', parent_id: null, kind: 'project', name: 'web', emoji: null, archived_at: null, created_at: 0 },
    { id: 'e', project: 'acme/web', parent_id: 'p', kind: 'epic', name: 'Login', emoji: '🐞', archived_at: null, created_at: 0 },
    { id: 's', project: 'acme/web', parent_id: 'e', kind: 'epic', name: 'Old', emoji: null, archived_at: 5, created_at: 0 },
  ],
  links: [
    { task_id: 't1', folder_id: 'e' },
    { task_id: 't3', folder_id: 's' },
  ],
  cells: [],
}
const task = (id: string, status: Task['status'], project: string | null = null): Task => ({ id, ref: `#${id}`, title: id, status, project })
const tasks = [task('t1', 'in_review', 'acme/web'), task('t2', 'todo', 'acme/web'), task('t3', 'done', 'acme/web'), task('t4', 'todo')]

test('tasks show in their folder, else their project, else the desktop', () => {
  const m = new Model(tree, tasks)
  assert.equal(m.placeOf(tasks[0]!), 'e')
  assert.equal(m.placeOf(tasks[1]!), 'p')
  assert.equal(m.placeOf(tasks[2]!), 'p', 'archived folder: back to the project')
  assert.equal(m.placeOf(tasks[3]!), null)
  assert.deepEqual(m.openTasks('p').map((t) => t.id), ['t2'])
  assert.deepEqual(m.folders('e'), [], 'archived folders are hidden')
  assert.deepEqual(m.path('e').map((f) => f.id), ['p', 'e'])
})

test('status counts include subfolders and the archive lists closed tasks', () => {
  const m = new Model(tree, tasks)
  const c = m.counts('p')
  assert.equal(c.in_review, 1)
  assert.equal(c.todo, 1)
  assert.equal(c.done, 1)
  assert.deepEqual(m.archive().tasks.map((t) => t.id), ['t3'])
  assert.deepEqual(m.archive().folders.map((f) => f.id), ['s'])
  assert.equal(m.emojiOf(m.byId.get('p')!), '📦')
  assert.equal(m.emojiOf(m.byId.get('e')!), '🐞')
})

test('layout keeps saved cells and fills the first empty ones', () => {
  const l = layout(['a', 'b', 'c'], new Map([['b', { x: 0, y: 0 }]]), 2)
  assert.deepEqual(l.get('b'), { x: 0, y: 0 })
  assert.deepEqual(l.get('a'), { x: 1, y: 0 })
  assert.deepEqual(l.get('c'), { x: 0, y: 1 })
  assert.deepEqual(layout(['a'], new Map([['a', { x: 5, y: 0 }]]), 2).get('a'), { x: 0, y: 0 }, 'a cell past the edge moves in')
})

test('emoji files and filters', () => {
  assert.equal(emojiFile('📦'), '1f4e6')
  assert.equal(emojiFile('❤️'), '2764')
  assert.equal(emojiFile('🧑🏽‍🎨'), '1f9d1-1f3fd-200d-1f3a8')
  assert.ok(matches(tasks[0]!, { q: 'T1', status: 'all', topic: null }))
  assert.ok(!matches(tasks[0]!, { q: '', status: 'todo', topic: null }))
})

test('plural and placeholders', () => {
  const msg = '{count, plural, one {# task in {name}} other {# tasks in {name}}}'
  assert.equal(format(msg, { count: 1, name: 'web' }, 'en'), '1 task in web')
  assert.equal(format(msg, { count: 3, name: 'web' }, 'en'), '3 tasks in web')
  assert.equal(format('{count, plural, other {검토 대기 #개}}', { count: 2 }, 'ko'), '검토 대기 2개')
})
