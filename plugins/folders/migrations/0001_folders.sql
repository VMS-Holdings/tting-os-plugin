CREATE TABLE window_folder_kinds (
  id        TEXT PRIMARY KEY,
  workspace TEXT,
  name      TEXT,
  emoji     TEXT NOT NULL,
  sort      INTEGER NOT NULL DEFAULT 0
) STRICT;

INSERT INTO window_folder_kinds (id, workspace, name, emoji, sort) VALUES
  ('project',   NULL, NULL, '📦', 10),
  ('epic',      NULL, NULL, '🎯', 20),
  ('story',     NULL, NULL, '📖', 30),
  ('sprint',    NULL, NULL, '🏃', 40),
  ('milestone', NULL, NULL, '🚩', 50),
  ('folder',    NULL, NULL, '📁', 60);

CREATE TABLE window_folders (
  id          TEXT PRIMARY KEY,
  workspace   TEXT NOT NULL,
  project     TEXT,
  parent_id   TEXT REFERENCES window_folders (id),
  kind        TEXT NOT NULL DEFAULT 'folder' REFERENCES window_folder_kinds (id),
  name        TEXT NOT NULL,
  emoji       TEXT,
  archived_at INTEGER,
  created_at  INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER)),
  updated_at  INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER))
) STRICT;

CREATE UNIQUE INDEX window_folders_name
  ON window_folders (workspace, ifnull(project, ''), ifnull(parent_id, ''), name);

CREATE TABLE window_task_folders (
  task_id   TEXT PRIMARY KEY,
  folder_id TEXT NOT NULL REFERENCES window_folders (id)
) STRICT;

CREATE TABLE window_icon_cells (
  workspace TEXT NOT NULL,
  container TEXT NOT NULL,
  entry     TEXT NOT NULL,
  cell_x    INTEGER NOT NULL,
  cell_y    INTEGER NOT NULL,
  PRIMARY KEY (workspace, container, entry)
) STRICT;
