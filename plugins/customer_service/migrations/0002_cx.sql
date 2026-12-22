-- Customer conversations from connected help desks and CSV files. Times are local wall-clock `YYYY-MM-DDTHH:MM:SS`.
-- The columns after `product` are derived by one function (cx::metrics::derive), so every screen reads the same values.
CREATE TABLE cx_tickets (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  ext_id TEXT NOT NULL,
  channel TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT '',
  tags TEXT NOT NULL DEFAULT '[]',
  customer_key TEXT NOT NULL DEFAULT '',
  customer_name TEXT,
  customer_email TEXT,
  customer_phone TEXT,
  first_speaker TEXT NOT NULL DEFAULT 'customer',
  start_agent TEXT NOT NULL DEFAULT '',
  end_agent TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  first_response_at TEXT,
  resolved_at TEXT,
  closed_at TEXT,
  last_message_at TEXT,
  reopens INTEGER NOT NULL DEFAULT 0,
  work_min REAL,
  csat REAL,
  csat_comment TEXT,
  subject TEXT NOT NULL DEFAULT '',
  body TEXT NOT NULL DEFAULT '',
  product TEXT NOT NULL DEFAULT '',
  inbound INTEGER NOT NULL DEFAULT 1,
  answered INTEGER NOT NULL DEFAULT 0,
  frt_min REAL,
  handle_min REAL,
  resolve_min REAL,
  close_eff TEXT,
  sla_met INTEGER,
  cost REAL,
  recontact INTEGER NOT NULL DEFAULT 0,
  agent_account TEXT NOT NULL DEFAULT '',
  UNIQUE (source, ext_id)
) STRICT;
CREATE INDEX cx_tickets_created ON cx_tickets (created_at);
CREATE INDEX cx_tickets_customer ON cx_tickets (customer_key, created_at);

CREATE TABLE cx_messages (
  ticket TEXT NOT NULL,
  seq INTEGER NOT NULL,
  at TEXT NOT NULL,
  sender TEXT NOT NULL,
  account TEXT NOT NULL DEFAULT '',
  text TEXT NOT NULL,
  PRIMARY KEY (ticket, seq)
) STRICT;

-- AI properties of one conversation. fixed: JSON object of the fields a person set; a new run keeps them.
CREATE TABLE cx_ai (
  ticket TEXT PRIMARY KEY,
  q_type TEXT,
  service_type TEXT,
  customer_type TEXT,
  angry INTEGER,
  sent_in TEXT,
  sent_out TEXT,
  summary TEXT NOT NULL DEFAULT '{}',
  keywords TEXT NOT NULL DEFAULT '[]',
  fixed TEXT NOT NULL DEFAULT '{}',
  at TEXT NOT NULL,
  error TEXT
) STRICT;
CREATE INDEX cx_ai_at ON cx_ai (at);

-- People who answer. Accounts of each help desk point at one person; bots and system accounts are left out.
CREATE TABLE cx_people (
  id TEXT PRIMARY KEY,
  pos INTEGER NOT NULL,
  name TEXT NOT NULL,
  affiliation TEXT NOT NULL DEFAULT 'inhouse',
  vendor TEXT NOT NULL DEFAULT '',
  excluded INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE cx_accounts (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  ext_id TEXT NOT NULL,
  name TEXT NOT NULL DEFAULT '',
  email TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT 'agent',
  person TEXT NOT NULL DEFAULT '',
  excluded INTEGER NOT NULL DEFAULT 0
) STRICT;

-- One row per help desk: settings, cursor and state as JSON. Secrets are plugin settings, never stored here.
CREATE TABLE cx_connectors (
  id TEXT PRIMARY KEY,
  data TEXT NOT NULL
) STRICT;

-- Sync runs. status: running, done, failed, rate_wait.
CREATE TABLE cx_runs (
  id TEXT PRIMARY KEY,
  connector TEXT NOT NULL,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  status TEXT NOT NULL,
  new_rows INTEGER NOT NULL DEFAULT 0,
  updated_rows INTEGER NOT NULL DEFAULT 0,
  manual INTEGER NOT NULL DEFAULT 0,
  error TEXT
) STRICT;
CREATE INDEX cx_runs_connector ON cx_runs (connector, started_at DESC);

-- Quality check of one conversation against criteria version `version`.
CREATE TABLE cx_qa (
  ticket TEXT PRIMARY KEY,
  version INTEGER NOT NULL,
  total REAL,
  items TEXT NOT NULL DEFAULT '[]',
  at TEXT NOT NULL,
  error TEXT
) STRICT;

-- Scores a person changed. A new check keeps them.
CREATE TABLE cx_qa_edits (
  id TEXT PRIMARY KEY,
  ticket TEXT NOT NULL,
  criterion TEXT NOT NULL,
  before REAL,
  after REAL NOT NULL,
  reason TEXT NOT NULL,
  at TEXT NOT NULL
) STRICT;
CREATE INDEX cx_qa_edits_ticket ON cx_qa_edits (ticket, at);

-- Orders, matched to conversations by customer key. Only the LTV loss reads them.
CREATE TABLE cx_orders (
  id TEXT PRIMARY KEY,
  customer_key TEXT NOT NULL,
  at TEXT NOT NULL,
  amount REAL NOT NULL,
  refunded INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX cx_orders_customer ON cx_orders (customer_key, at);

-- Dates a fix went out, shown on VOC trends.
CREATE TABLE cx_marks (
  id TEXT PRIMARY KEY,
  axis TEXT NOT NULL,
  value TEXT NOT NULL,
  day TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT ''
) STRICT;

-- The inquiry object of the data section reads this view, so its metrics use the derived columns above.
CREATE VIEW cx_inquiry_rows AS
SELECT t.id AS id, t.source AS source, t.channel AS channel, t.status AS status, t.created_at AS created_at,
  CASE t.first_speaker WHEN 'agent' THEN 'outbound' ELSE 'inbound' END AS direction,
  t.inbound AS inbound, t.answered AS answered, t.frt_min AS frt_min, t.handle_min AS handle_min,
  t.resolve_min AS resolve_min, t.sla_met AS sla_met, t.cost AS cost, t.csat AS csat, t.recontact AS recontact,
  t.answered * 100.0 AS answered_pct, coalesce(a.angry, 0) * 100.0 AS angry_pct, t.recontact * 100.0 AS recontact_pct,
  t.sla_met * 100.0 AS sla_pct, coalesce(a.angry, 0) AS angry, a.q_type AS q_type, a.service_type AS service_type, a.customer_type AS customer_type,
  a.sent_in AS sent_in, a.sent_out AS sent_out, p.name AS agent, p.affiliation AS affiliation, t.product AS product,
  t.subject AS subject
FROM cx_tickets t
LEFT JOIN cx_ai a ON a.ticket = t.id
LEFT JOIN cx_accounts acc ON acc.id = t.agent_account
LEFT JOIN cx_people p ON p.id = acc.person;
