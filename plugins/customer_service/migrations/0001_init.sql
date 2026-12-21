-- Sources, objects, metrics and AI properties: one JSON document per row, in the order the user added them.
CREATE TABLE sources (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE objects (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE metrics (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

CREATE TABLE ai_properties (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- One value per AI property and record key. fixed is the value a person set; approved = 1 makes it a prompt example.
CREATE TABLE ai_values (
  prop TEXT NOT NULL,
  row_key TEXT NOT NULL,
  value TEXT,
  confidence REAL,
  feedback TEXT,
  fixed TEXT,
  approved INTEGER NOT NULL DEFAULT 0,
  input TEXT,
  at TEXT NOT NULL,
  PRIMARY KEY (prop, row_key)
) STRICT;
CREATE INDEX ai_values_feedback ON ai_values (prop, feedback);

-- Changes waiting for a person: low-confidence AI values, fixed AI values, criteria and metric changes.
CREATE TABLE approvals (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  target TEXT NOT NULL,
  status TEXT NOT NULL,
  at TEXT NOT NULL,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX approvals_status ON approvals (status, at DESC);

-- Imported rows live in tables named d_<source id>_<n>, created when a source is imported.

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

-- Alert rules: one JSON document per row, in the order the user added them.
CREATE TABLE rules (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- Alerts the rules raised. period is the metric bucket (anomaly, threshold) or the check slot (scheduled, report):
-- the unique key keeps one alert per rule and period.
CREATE TABLE alerts (
  id TEXT PRIMARY KEY,
  rule TEXT NOT NULL,
  period TEXT NOT NULL,
  at TEXT NOT NULL,
  status TEXT NOT NULL,
  data TEXT NOT NULL,
  UNIQUE (rule, period)
) STRICT;
CREATE INDEX alerts_at ON alerts (at DESC);
CREATE INDEX alerts_status ON alerts (status, at DESC);

-- Recommendations and idea lists: one JSON document per run. alert and metric keep the source for lookups.
CREATE TABLE recs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  at TEXT NOT NULL,
  status TEXT NOT NULL,
  alert TEXT NOT NULL DEFAULT '',
  metric TEXT NOT NULL DEFAULT '',
  data TEXT NOT NULL
) STRICT;
CREATE INDEX recs_at ON recs (at DESC);
CREATE INDEX recs_status ON recs (status);

-- Repeat decisions: one JSON document per decision, in the order they were added.
CREATE TABLE decisions (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- One row per record a decision has seen: the model's suggestion and what the person chose.
CREATE TABLE judgments (
  decision TEXT NOT NULL,
  key TEXT NOT NULL,
  status TEXT NOT NULL,
  at TEXT NOT NULL,
  decided_at TEXT NOT NULL DEFAULT '',
  data TEXT NOT NULL,
  PRIMARY KEY (decision, key)
) STRICT;
CREATE INDEX judgments_status ON judgments (decision, status, at DESC);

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

-- Settings snapshot for the MCP server, sync days, the default evidence scope and screen switches.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
