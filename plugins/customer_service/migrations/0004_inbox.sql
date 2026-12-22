-- The to-do list of the plugin itself (0.3.0). A link is now a task kept here; the app gets one only when a rule or a person
-- asks for it (`in_app`). Tasks 0.2.0 made in the app stay linked.
-- turn: `reply` (the customer wrote last) or `wait`. done_by: `user`, `app`, `source` (the conversation ended) or `rule`.
-- seen_at: the customer's last message when the task was finished; a newer one opens it again (`again`).
-- base_at: what the due time counts from. draft_for: the customer message the draft answers.
-- hold: a person opened it again, so nothing but a person finishes it. pending_at: when the app was asked to make the task.
-- hold_end: how the conversation had ended when a person opened the task again; another end closes it.
-- app_on: a rule that sends to the app takes it now, so the app's task is open while this one is. by_hand: a person sent it, so no rule
-- finishes it there. keep_rule: the default rule of 0.2.0 that made the app's task and still decides over it.
-- app_status: `open`, `done` or '' as last seen in the app. app_seen: the fields the app holds after our last write.
ALTER TABLE cx_task_links ADD COLUMN in_app INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN turn TEXT NOT NULL DEFAULT 'reply';
ALTER TABLE cx_task_links ADD COLUMN last_customer_at TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN base_at TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN done_at TEXT;
ALTER TABLE cx_task_links ADD COLUMN done_by TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN seen_at TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN again INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN memo TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN draft_edited INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN draft_for TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN draft_tries INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN hold INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN hold_end TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN app_on INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN by_hand INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cx_task_links ADD COLUMN keep_rule TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN pending_at TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN app_status TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_task_links ADD COLUMN app_seen TEXT NOT NULL DEFAULT '{}';
UPDATE cx_task_links SET in_app = 1, app_seen = sent, app_status = CASE closed WHEN 1 THEN 'done' ELSE 'open' END WHERE task_ref <> '';
UPDATE cx_task_links SET in_app = 1 WHERE task_ref = '' AND pending = 1;
-- A task closed because no rule took it any more stays closed in the app.
UPDATE cx_task_links SET app_on = 1, keep_rule = CASE WHEN rule IN ('mine', 'angry') THEN rule ELSE '' END WHERE in_app = 1 AND NOT (closed = 1 AND reason = 'unmatched');
UPDATE cx_task_links SET pending_at = created_at WHERE pending = 1;
UPDATE cx_task_links SET done_at = updated_at, done_by = CASE reason WHEN 'unmatched' THEN 'rule' ELSE 'source' END WHERE closed = 1;
CREATE INDEX cx_task_links_open ON cx_task_links (closed, done_at);

-- Conversations the model failed on. down: nothing else worked in that run either, so a later success tries it again.
CREATE TABLE cx_ai_tries (
  ticket TEXT PRIMARY KEY,
  tries INTEGER NOT NULL,
  -- Attempts ever: one that keeps failing does not start over each time the model recovers.
  total INTEGER NOT NULL DEFAULT 1,
  down INTEGER NOT NULL DEFAULT 0,
  error TEXT NOT NULL DEFAULT '',
  at TEXT NOT NULL
) STRICT;

-- url: the conversation in its help desk. seen_at: the last scan that listed it, to notice what left the open lists.
ALTER TABLE cx_tickets ADD COLUMN url TEXT NOT NULL DEFAULT '';
ALTER TABLE cx_tickets ADD COLUMN seen_at TEXT NOT NULL DEFAULT '';
CREATE INDEX cx_tickets_open ON cx_tickets (source, created_at) WHERE close_eff IS NULL;

-- The time between the first answer and the close is not working time. Measured minutes stay.
UPDATE cx_tickets SET handle_min = NULL, cost = NULL WHERE work_min IS NULL;
-- Open Channel Talk chats are read once more: 0.2.0 kept private notes as replies and only the first messages of a long chat.
UPDATE cx_tickets SET updated_at = created_at WHERE source = 'channeltalk' AND close_eff IS NULL;
