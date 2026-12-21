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

-- settings (snapshot of config and lang for the MCP server), schedule state.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;

-- Imported rows live in tables named d_<source id>_<n>, created when a source is imported.
