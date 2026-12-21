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

-- settings (snapshot of config and lang for the MCP server).
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
