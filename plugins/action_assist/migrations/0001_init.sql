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

-- settings snapshot, default evidence scope.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
