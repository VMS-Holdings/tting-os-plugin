-- Times are UTC text (RFC 3339). Money is in the base currency unless a currency column sits next to it.
-- Keys of shops, suppliers and help desks are never stored here: the app keeps them.
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;

-- rate: what one unit of `cur` costs in `base`.
CREATE TABLE fx_rates (
  base TEXT NOT NULL, cur TEXT NOT NULL, day TEXT NOT NULL, rate REAL NOT NULL, source TEXT NOT NULL,
  PRIMARY KEY (base, cur, day)
) STRICT, WITHOUT ROWID;

CREATE TABLE jobs (
  id TEXT PRIMARY KEY,
  is_on INTEGER NOT NULL DEFAULT 1,
  last_at TEXT,
  -- What it did: how many of what, by name.
  result TEXT NOT NULL DEFAULT '{}',
  error TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE suppliers (
  id TEXT PRIMARY KEY, no TEXT NOT NULL UNIQUE, name TEXT NOT NULL, currency TEXT NOT NULL,
  way TEXT NOT NULL, -- api, file, page, hand
  local_fee REAL NOT NULL DEFAULT 0, intl_fee REAL NOT NULL DEFAULT 0,
  send TEXT NOT NULL, -- direct: to the buyer, ours: to our warehouse
  how TEXT NOT NULL, -- sheet, site
  tel TEXT NOT NULL DEFAULT '', gone INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
) STRICT;

CREATE TABLE sources (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, supplier_id TEXT REFERENCES suppliers (id),
  config TEXT NOT NULL DEFAULT '{}', every TEXT NOT NULL, is_on INTEGER NOT NULL DEFAULT 1,
  last_at TEXT, got INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL
) STRICT;

CREATE TABLE finds (
  id TEXT PRIMARY KEY, source_id TEXT REFERENCES sources (id) ON DELETE SET NULL,
  supplier_id TEXT NOT NULL REFERENCES suppliers (id), no TEXT NOT NULL, name TEXT NOT NULL, url TEXT NOT NULL DEFAULT '',
  price REAL NOT NULL, local_fee REAL NOT NULL DEFAULT 0, intl_fee REAL NOT NULL DEFAULT 0, moq INTEGER NOT NULL DEFAULT 1,
  stock INTEGER, options TEXT NOT NULL DEFAULT '[]', images TEXT NOT NULL DEFAULT '[]',
  img TEXT NOT NULL DEFAULT 'ask', -- ok, ask, no
  state TEXT NOT NULL DEFAULT 'new', -- new, kept, dropped
  same_id TEXT, product_id TEXT, at TEXT NOT NULL, seen_at TEXT NOT NULL,
  UNIQUE (supplier_id, no)
) STRICT;
CREATE INDEX finds_state ON finds (state, at);

CREATE TABLE products (
  id TEXT PRIMARY KEY, no TEXT NOT NULL UNIQUE, name TEXT NOT NULL, raw_name TEXT NOT NULL DEFAULT '', descr TEXT NOT NULL DEFAULT '',
  category TEXT NOT NULL DEFAULT '', brand TEXT NOT NULL DEFAULT '', origin TEXT NOT NULL DEFAULT '', img TEXT NOT NULL DEFAULT 'ask',
  way_id TEXT,
  -- Who wrote the name and the description: '' nobody yet, ai, hand. Text by hand is never replaced.
  name_by TEXT NOT NULL DEFAULT '', descr_by TEXT NOT NULL DEFAULT '', ai_tries INTEGER NOT NULL DEFAULT 0,
  gone INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE skus (
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products (id), code TEXT NOT NULL UNIQUE, name TEXT NOT NULL,
  stock INTEGER NOT NULL DEFAULT 0, pos INTEGER NOT NULL DEFAULT 0, gone INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX skus_product ON skus (product_id, pos);

-- The first offer that is not sold out or ended is the one we buy from.
CREATE TABLE offers (
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products (id), supplier_id TEXT NOT NULL REFERENCES suppliers (id),
  pos INTEGER NOT NULL, no TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '', price REAL NOT NULL,
  local_fee REAL NOT NULL DEFAULT 0, intl_fee REAL NOT NULL DEFAULT 0, moq INTEGER NOT NULL DEFAULT 1,
  stock INTEGER, state TEXT NOT NULL DEFAULT 'ok', -- ok, out, ended
  was REAL, read_at TEXT, error TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX offers_product ON offers (product_id, pos);
-- extra: added to the offer's price for this option. key: the supplier's own key of the option.
CREATE TABLE offer_skus (
  offer_id TEXT NOT NULL REFERENCES offers (id) ON DELETE CASCADE, sku_id TEXT NOT NULL REFERENCES skus (id),
  key TEXT NOT NULL DEFAULT '', extra REAL NOT NULL DEFAULT 0, stock INTEGER, PRIMARY KEY (offer_id, sku_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE price_history (offer_id TEXT NOT NULL REFERENCES offers (id) ON DELETE CASCADE, at TEXT NOT NULL, price REAL NOT NULL, PRIMARY KEY (offer_id, at)) STRICT, WITHOUT ROWID;

-- file: a name under the plugin's `images` folder, with a small copy in `thumb` (data URL). url: where the supplier shows it.
CREATE TABLE images (
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products (id), pos INTEGER NOT NULL, url TEXT NOT NULL DEFAULT '', file TEXT NOT NULL DEFAULT '', thumb TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX images_product ON images (product_id, pos);

CREATE TABLE channels (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, -- shopify, naver, coupang, sheet
  name TEXT NOT NULL, seller TEXT NOT NULL DEFAULT '', currency TEXT NOT NULL, fee REAL NOT NULL DEFAULT 0, is_on INTEGER NOT NULL DEFAULT 0,
  config TEXT NOT NULL DEFAULT '{}', cursor TEXT NOT NULL DEFAULT 'null', last_at TEXT, error TEXT NOT NULL DEFAULT '', detail TEXT NOT NULL DEFAULT '',
  pos INTEGER NOT NULL, gone INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE listings (
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products (id), channel_id TEXT NOT NULL REFERENCES channels (id),
  ext_id TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '',
  -- price_by: '' follows the calculated price, hand stays as typed. sent_price: what the shop shows.
  price REAL NOT NULL, price_by TEXT NOT NULL DEFAULT '', sent_price REAL,
  state TEXT NOT NULL, -- wait, on, halt, off, check
  -- 1: changed here, and the shop's file with the change is not uploaded yet.
  in_file INTEGER NOT NULL DEFAULT 0,
  why TEXT NOT NULL DEFAULT '', detail TEXT NOT NULL DEFAULT '', sent_at TEXT, created_at TEXT NOT NULL,
  UNIQUE (product_id, channel_id)
) STRICT;
CREATE TABLE listing_skus (
  listing_id TEXT NOT NULL REFERENCES listings (id) ON DELETE CASCADE, sku_id TEXT NOT NULL REFERENCES skus (id), ext_id TEXT NOT NULL,
  is_on INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (listing_id, sku_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE buyers (
  id TEXT PRIMARY KEY, no TEXT NOT NULL UNIQUE, name TEXT NOT NULL, tel TEXT NOT NULL DEFAULT '', email TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '', first_at TEXT NOT NULL, last_at TEXT NOT NULL, erased_at TEXT
) STRICT;
-- kind: a channel's id for its own keys of the person.
CREATE TABLE buyer_keys (kind TEXT NOT NULL, value TEXT NOT NULL, buyer_id TEXT NOT NULL REFERENCES buyers (id), PRIMARY KEY (kind, value)) STRICT, WITHOUT ROWID;
CREATE TABLE not_same (a TEXT NOT NULL, b TEXT NOT NULL, PRIMARY KEY (a, b)) STRICT, WITHOUT ROWID;

-- rate: the channel's currency in the base currency when the order came in.
CREATE TABLE orders (
  id TEXT PRIMARY KEY, channel_id TEXT NOT NULL REFERENCES channels (id), ext_id TEXT NOT NULL, no TEXT NOT NULL, at TEXT NOT NULL,
  buyer_id TEXT NOT NULL REFERENCES buyers (id), currency TEXT NOT NULL, rate REAL NOT NULL,
  to_name TEXT NOT NULL DEFAULT '', to_tel TEXT NOT NULL DEFAULT '', zip TEXT NOT NULL DEFAULT '', address TEXT NOT NULL DEFAULT '',
  area TEXT NOT NULL DEFAULT '', far INTEGER NOT NULL DEFAULT 0, memo TEXT NOT NULL DEFAULT '',
  UNIQUE (channel_id, ext_id)
) STRICT;
CREATE INDEX orders_at ON orders (at);
CREATE INDEX orders_buyer ON orders (buyer_id);

-- in_file: 1 until the shop's file with this shipment is saved. detail: why the shop did not take the shipment.
-- amount: in the base currency. cost: fixed when it is bought or leaves our warehouse; before that it is worked out from today.
CREATE TABLE order_lines (
  id TEXT PRIMARY KEY, order_id TEXT NOT NULL REFERENCES orders (id), ext_id TEXT NOT NULL, given TEXT NOT NULL, given_option TEXT NOT NULL DEFAULT '',
  qty INTEGER NOT NULL, amount REAL NOT NULL, product_id TEXT REFERENCES products (id), sku_id TEXT REFERENCES skus (id),
  state TEXT NOT NULL, -- link, buy, bought, ship, moving, done, cancel
  way_id TEXT, way_by TEXT NOT NULL DEFAULT 'rule', carrier TEXT NOT NULL DEFAULT '', track TEXT NOT NULL DEFAULT '',
  sent_at TEXT, done_at TEXT, cost REAL, raw TEXT NOT NULL DEFAULT '[]', in_file INTEGER NOT NULL DEFAULT 0, detail TEXT NOT NULL DEFAULT '',
  UNIQUE (order_id, ext_id)
) STRICT;
CREATE INDEX lines_state ON order_lines (state);
CREATE INDEX lines_sku ON order_lines (sku_id);

-- A shop's product name joined by hand once is joined by itself after that.
CREATE TABLE goods_links (
  channel_id TEXT NOT NULL, given TEXT NOT NULL, given_option TEXT NOT NULL, product_id TEXT NOT NULL, sku_id TEXT NOT NULL,
  PRIMARY KEY (channel_id, given, given_option)
) STRICT, WITHOUT ROWID;

CREATE TABLE purchase_orders (
  id TEXT PRIMARY KEY, no TEXT NOT NULL UNIQUE, supplier_id TEXT NOT NULL REFERENCES suppliers (id), currency TEXT NOT NULL,
  foreign_total REAL NOT NULL, rate REAL NOT NULL, base_total REAL NOT NULL, at TEXT NOT NULL
) STRICT;
-- Prices and the rate are filled when it is ordered and never change after that.
CREATE TABLE purchase_lines (
  id TEXT PRIMARY KEY, no TEXT NOT NULL UNIQUE, purchase_id TEXT REFERENCES purchase_orders (id), line_id TEXT REFERENCES order_lines (id),
  product_id TEXT NOT NULL REFERENCES products (id), sku_id TEXT NOT NULL REFERENCES skus (id), supplier_id TEXT REFERENCES suppliers (id),
  offer_no TEXT NOT NULL DEFAULT '', qty INTEGER NOT NULL, price REAL, local_fee REAL, intl_fee REAL, currency TEXT, rate REAL,
  state TEXT NOT NULL, -- buy, bought, in
  created_at TEXT NOT NULL, at TEXT, in_at TEXT
) STRICT;
CREATE INDEX purchase_line ON purchase_lines (line_id);
CREATE INDEX purchase_state ON purchase_lines (state);

CREATE TABLE ship_ways (
  id TEXT PRIMARY KEY, code TEXT NOT NULL DEFAULT '', name TEXT NOT NULL DEFAULT '', sender TEXT NOT NULL, -- supplier, ours
  carrier TEXT NOT NULL DEFAULT '', fee REAL NOT NULL DEFAULT 0, free REAL, far REAL, days INTEGER NOT NULL DEFAULT 1, pack INTEGER NOT NULL DEFAULT 0,
  pos INTEGER NOT NULL, gone INTEGER NOT NULL DEFAULT 0
) STRICT;
-- Read from the top; the first rule that fits decides. term '' fits everything and stays last.
CREATE TABLE ship_rules (
  id TEXT PRIMARY KEY, pos INTEGER NOT NULL, term TEXT NOT NULL, value TEXT NOT NULL DEFAULT '', way_id TEXT NOT NULL REFERENCES ship_ways (id), is_on INTEGER NOT NULL DEFAULT 1
) STRICT;

CREATE TABLE inlets (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, -- channel, mail, freshdesk, file
  name TEXT NOT NULL, who TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '', config TEXT NOT NULL DEFAULT '{}', is_on INTEGER NOT NULL DEFAULT 1,
  cursor TEXT NOT NULL DEFAULT 'null', last_at TEXT, error TEXT NOT NULL DEFAULT '', detail TEXT NOT NULL DEFAULT '', gone INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
) STRICT;
CREATE TABLE inquiries (
  id TEXT PRIMARY KEY, inlet_id TEXT NOT NULL REFERENCES inlets (id), ext_id TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'other', kind_by TEXT NOT NULL DEFAULT '',
  subject TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '', at TEXT NOT NULL,
  who_name TEXT NOT NULL DEFAULT '', who_tel TEXT NOT NULL DEFAULT '', who_email TEXT NOT NULL DEFAULT '',
  buyer_id TEXT REFERENCES buyers (id), line_id TEXT REFERENCES order_lines (id), product_id TEXT REFERENCES products (id),
  state TEXT NOT NULL DEFAULT 'new', -- new, sent, done
  -- draft_by: ai or hand. draft_for: the message it answers.
  draft TEXT NOT NULL DEFAULT '', draft_by TEXT NOT NULL DEFAULT '', draft_for TEXT NOT NULL DEFAULT '', ai_tries INTEGER NOT NULL DEFAULT 0, task_ref TEXT NOT NULL DEFAULT '',
  UNIQUE (inlet_id, ext_id)
) STRICT;
CREATE INDEX inquiries_state ON inquiries (state, at);
CREATE TABLE inquiry_messages (
  id TEXT PRIMARY KEY, inquiry_id TEXT NOT NULL REFERENCES inquiries (id), ext_id TEXT NOT NULL, at TEXT NOT NULL, me INTEGER NOT NULL, text TEXT NOT NULL, file INTEGER NOT NULL DEFAULT 0,
  UNIQUE (inquiry_id, ext_id)
) STRICT;
