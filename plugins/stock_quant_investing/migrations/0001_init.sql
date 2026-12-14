-- One report per market and day (signals, articles, daily bars).
CREATE TABLE reports (
  date TEXT NOT NULL,
  market TEXT NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (date, market)
) STRICT;

-- Watchlist in the order stocks were added.
CREATE TABLE watchlist (
  ticker TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- state (last scheduled run per market), quant_registry, quant_paper, legacy_imported.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
