-- Conversations made into the user's own tasks in the app (`app.capture`). One task per conversation.
-- sent: the task fields last sent, so an update only sends what changed and keeps what the user edited in the app.
CREATE TABLE cx_task_links (
  ticket TEXT PRIMARY KEY,
  rule TEXT NOT NULL,
  task_ref TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  sent TEXT NOT NULL DEFAULT '{}',
  draft TEXT NOT NULL DEFAULT '',
  closed INTEGER NOT NULL DEFAULT 0,
  due TEXT,
  priority TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  error TEXT,
  -- Due time (the app takes a day only), why the task was closed (closed, unmatched) and a capture whose reply named no task.
  due_at TEXT,
  reason TEXT NOT NULL DEFAULT '',
  pending INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX cx_task_links_created ON cx_task_links (created_at);
