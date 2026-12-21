-- Dashboards and saved record views: one JSON document per row, in the order the user made them.
CREATE TABLE dashboards (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE views (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- Metrics pinned to the Today screen, in order.
CREATE TABLE pins (
  metric TEXT PRIMARY KEY,
  pos INTEGER NOT NULL
) STRICT;

-- Files written to <data>/exports/. status: running, done, failed.
CREATE TABLE exports (
  id TEXT PRIMARY KEY,
  at TEXT NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  status TEXT NOT NULL,
  progress INTEGER NOT NULL DEFAULT 0,
  path TEXT,
  error TEXT
) STRICT;

CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
