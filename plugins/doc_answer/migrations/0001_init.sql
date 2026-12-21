-- Document scopes: a vault folder or one added file. enabled = 1 means questions search it.
CREATE TABLE scopes (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  kind TEXT NOT NULL,
  vault TEXT,
  folder TEXT,
  path TEXT,
  name TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  status TEXT NOT NULL DEFAULT 'pending',
  error TEXT,
  changed INTEGER NOT NULL DEFAULT 0,
  scanned_at TEXT,
  indexed_at TEXT,
  added_at TEXT NOT NULL
) STRICT;

-- One indexed file per scope. hash is the SHA-256 of the file; a file whose hash is unchanged is not read again.
CREATE TABLE docs (
  id INTEGER PRIMARY KEY,
  scope TEXT NOT NULL,
  path TEXT NOT NULL,
  rel TEXT NOT NULL,
  hash TEXT NOT NULL,
  size INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  status TEXT NOT NULL,
  error TEXT,
  paras INTEGER NOT NULL DEFAULT 0,
  indexed_at TEXT NOT NULL,
  UNIQUE (scope, path)
) STRICT;

-- Paragraphs. The trigram tokenizer matches any 3 characters, so Korean and Japanese work without word splitting.
CREATE VIRTUAL TABLE paras USING fts5(text, doc UNINDEXED, scope UNINDEXED, pos UNINDEXED, loc UNINDEXED, tokenize = 'trigram');

CREATE TABLE questions (
  id TEXT PRIMARY KEY,
  question TEXT NOT NULL,
  data TEXT NOT NULL,
  at TEXT NOT NULL
) STRICT;

-- FAQ and reply script items made from records: one JSON document per row.
CREATE TABLE kms_items (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
