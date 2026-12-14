-- Sources in the order the user added them.
CREATE TABLE sources (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  data TEXT NOT NULL
) STRICT;

-- Post ids already found, newest has the largest seq (the plugin keeps the last 5000).
CREATE TABLE seen (
  seq INTEGER PRIMARY KEY,
  id TEXT NOT NULL UNIQUE
) STRICT;

-- One row per article. data is the whole item; audio and video stay in items/<id>/.
CREATE TABLE items (
  id TEXT PRIMARY KEY,
  status TEXT NOT NULL,
  fetched_at TEXT NOT NULL,
  published_at TEXT,
  saved_at TEXT,
  data TEXT NOT NULL
) STRICT;
CREATE INDEX items_fetched ON items (fetched_at DESC, published_at DESC);

-- state, settings (snapshot of config · lang · vaults for the MCP server), legacy_imported.
CREATE TABLE kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
