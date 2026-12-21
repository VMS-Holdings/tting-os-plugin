# data_link API

Other plugins call these methods with `host.plugins.call("data_link", method, args)`. The UI uses the same methods.

- Every method takes one JSON object `args` and returns one JSON value.
- Errors meant for people have code `-32000` and a locale key as the message (`error.no_metric`, `error.pg_timeout`, ...). Look the key up in `locales/<lang>.json`.
- Ids are 16 hex characters. Wherever a method takes `metric` or `object`, an id or the exact name works.
- Dates are `YYYY-MM-DD`. Times inside records are `YYYY-MM-DD HH:MM:SS` in the source's own clock.
- Methods that take a while (`refresh_source`, `run_ai_property`, `test_ai_property`) start a background job and return at once. Poll `jobs` or `overview`.

## Metric query (the contract other plugins use)

### `metrics`

Args: `{ "object"?: string }`

```json
{ "metrics": [
  { "id": "5f47a21516e0dc85", "name": "첫 응답 시간 P90", "kind": "p90", "calc": "aggregate",
    "object": "bb560549b4f9232a", "object_name": "문의",
    "agg": "percentile", "percentile": 90, "field": "첫 응답 분",
    "filters": [{ "field": "채널", "op": "in", "values": ["채널톡", "이메일", "전화"] }],
    "time": null, "grain": "day", "by": ["채널"], "unit": "분", "good_direction": "down",
    "target": 30, "sla": null, "derived": null, "description": "", "updated_at": "2026-12-21T05:22:53Z" }
] }
```

- `kind` is a short label: `count`, `sum`, `avg`, `count_distinct`, `p50` to `p99`, `sla`, `derived`.
- `by` lists the fields the metric is meant to be split by. `query` accepts any field of the object.
- `time: null` means the object's time column.

### `metric`

Args: `{ "id": string }` (id or name). Returns one metric in the same shape.

### `query`

Args:

```json
{ "metric": "첫 응답 시간 P90", "from": "2026-12-15", "to": "2026-12-21", "grain": "day",
  "by": "채널", "filters": [{ "field": "상태", "op": "ne", "values": ["스팸"] }] }
```

- `metric` (required unless `definition` is given). `definition` takes an unsaved metric object, which the metric editor uses for its preview.
- `from`, `to`: inclusive. Defaults by grain: hour 1 day, day 30 days, week 12 weeks from Monday, month 12 months.
- `grain`: `hour`, `day`, `week` (weeks start Monday), `month`. Default is the metric's grain.
- `by`: one field. The 50 groups with the largest totals are kept.
- `filters`: added to the metric's own filters with AND.

Result:

```json
{ "metric": { "id": "5f47a21516e0dc85", "name": "첫 응답 시간 P90" },
  "series": [
    { "t": "2026-12-15", "value": 49.4, "by": "이메일" },
    { "t": "2026-12-15", "value": 43.8, "by": "전화" },
    { "t": "2026-12-15", "value": 65.6, "by": "채널톡" }
  ],
  "total": 59.4, "unit": "분", "good_direction": "down", "grain": "day",
  "from": "2026-12-15", "to": "2026-12-21", "by": "채널", "target": 30 }
```

- `t` is the start of the bucket: `2026-12-15`, `2026-12-15T09:00` for hours, the Monday for weeks, `2026-12-01` for months.
- `total` is the metric over the whole range (not the sum of points for averages, percentiles, SLA and ratios).
- Without `by`, count, sum and unique count fill empty buckets with 0. Other kinds leave them out.
- `target` and `sla_goal` appear only when set.
- SLA metrics return the percent of records whose end time came within the limit. Records without a start or end time are left out.
- Derived metrics: `ratio` is a / b x scale and skips buckets where b is 0 or missing. `diff` is a - b. `sum` is a + b.

### `records`

Args:

```json
{ "object": "문의", "columns": ["문의ID", "채널", "첫 응답 분", "ai:c19f08beaba596ce"],
  "filters": [{ "field": "채널", "op": "in", "values": ["전화"] }],
  "q": "환불", "sort": { "field": "첫 응답 분", "dir": "desc" }, "limit": 50, "offset": 0 }
```

- `columns` default: every column. AI property values are fields named `ai:<id>`.
- `limit` is capped at 1000. `q` looks in text fields.

```json
{ "object": "bb560549b4f9232a", "key": "문의ID",
  "columns": ["문의ID", "채널", "첫 응답 분"],
  "rows": [{ "문의ID": "Q-184002", "채널": "전화", "첫 응답 분": 41 }],
  "total": 99 }
```

### `distinct`

Args: `{ "object": "문의", "field": "채널", "limit"?: 50 }`

```json
{ "values": [{ "value": "채널톡", "count": 192 }, { "value": "전화", "count": 99 }] }
```

### `format_value`

Args: `{ "value": 1285000000, "unit": "원", "lang"?: "ko" }` returns `{ "text": "12.85억원" }`.

- Korean: more than 8 digits use 조, 억 and 만 with two decimals.
- Other languages use compact numbers (`1.29B`).

### Filters

`{ "field": string, "op": string, "values": string[] }`

- `field`: a column name or `ai:<id>`.
- `op`: `eq`, `ne`, `in`, `not_in`, `gt`, `gte`, `lt`, `lte`, `contains`, `empty`, `not_empty`.
- Values are bound as parameters. Column names are quoted. Plugins never send SQL.

## Sources

### `overview`

Args: `{}`. Returns everything the screen needs:

```json
{ "sources": [], "objects": [], "ai_properties": [], "metrics": [],
  "approvals": { "pending": 4, "approved": 0, "rejected": 0 },
  "jobs": [{ "id": "sync:f172a948d58e72b2", "kind": "sync", "target": "f172a948d58e72b2", "done": 0, "total": 0, "started_at": "..." }],
  "lang": "ko", "postgres_url_set": null }
```

`postgres_url_set` is `null` without a Postgres source, otherwise whether the setting has a value.

### `sources`

```json
{ "sources": [
  { "id": "f172a948d58e72b2", "name": "문의 내역", "kind": "csv_file", "url": null, "file": "f172a948d58e72b2.csv",
    "file_size": 46328, "sheets": [], "schedule": "manual", "time": "06:00", "header": true, "schema": null,
    "status": "ok", "progress": null, "error": null, "synced_at": "2026-12-21T05:22:53Z", "added_at": "2026-12-21T05:22:53Z",
    "rows": 379, "tables": [{ "name": "문의 내역", "rows": 379, "columns": [{ "name": "문의ID", "kind": "text" }] }] }
] }
```

`status`: `ok`, `syncing`, `error`. `error` is a locale key or `HTTP <code>`.

### `add_source`

Args by kind. All take `name` and `header` (first row has column names, default true).

| kind | args |
|---|---|
| `csv_file` | `path` (a file under the plugin data folder, such as a drop) or `text` |
| `csv_url` | `url`, `schedule` (`daily` or `manual`), `time` (`HH:MM`). Google Sheets edit links become CSV export links |
| `xlsx` | `path`, `sheets` (empty for all sheets) |
| `manual` | `columns: [{ name, kind }]`, `rows: string[][]` |
| `postgres` | `schema` (default `public`). Uses the `postgres_url` secret. One Postgres source at most |

The first read runs before the method returns, so a wrong address is reported right away. Returns the source.

### `update_source`

Args: `{ "id", "name"?, "url"?, "schedule"?, "time"?, "header"?, "schema"? }`. Returns the source.

### `remove_source`

Args: `{ "id" }`. Deletes its tables, objects, metrics and AI properties. Returns `null`.

### `refresh_source`

Args: `{ "id"? }`. Without `id`, every source. Returns `{ "started": ["f172a948d58e72b2"] }`.

### `peek`

Args: `{ "url", "header"? }`. Reads a CSV address once without saving. Returns `{ "columns": [{ name, kind }], "rows": [[...]], "total": 3 }`.

### `xlsx_sheets`

Args: `{ "path" }`. Returns `{ "sheets": ["Sheet1", "Sheet2"] }`.

### `save_manual`

Args: `{ "id", "name"?, "columns": [{ name, kind }], "rows": string[][] }`. Replaces a typed-in table. Returns the source.

### `preview`

Args: `{ "source", "table"?, "limit"? }` or `{ "object", "limit"? }`. Limit up to 200.

```json
{ "source": "f172a948d58e72b2", "table": "문의 내역", "total": 379,
  "columns": [{ "name": "문의ID", "kind": "text" }, { "name": "접수 시각", "kind": "date" }],
  "rows": [["Q-184001", "2026-12-01 02:47:00"]] }
```

## Ontology

### `objects`

```json
{ "objects": [
  { "id": "bb560549b4f9232a", "name": "문의", "source": "f172a948d58e72b2", "source_name": "문의 내역", "source_kind": "csv_file",
    "table": "문의 내역", "key": "문의ID", "time": "접수 시각", "status_column": "상태", "states": ["접수", "응대 중", "종결"],
    "properties": [{ "column": "채널", "name": "채널", "kind": "category", "group": "" }],
    "relations": [{ "column": "상담원", "to": "0cbddbda30014567" }],
    "rows": 379, "metrics": [{ "id": "ecc34afd9bcaab47", "name": "문의 수" }],
    "ai_properties": [{ "id": "c19f08beaba596ce", "name": "VOC 분류", "kind": "classify", "inputs": ["본문"], "group": "" }],
    "updated_at": "2026-12-21T05:22:53Z" }
] }
```

Property kinds: `number`, `text`, `date`, `category`.

### `draft_object`

Args: `{ "source", "table"? }`. Returns an unsaved object with the key, time column and category columns guessed.

### `save_object`

Args: `{ "object": {...} }` (shape above, `id` empty for a new one). Returns the saved object.

### `delete_object`

Args: `{ "id" }`. Deletes its metrics and AI properties too.

## Metrics

### `save_metric`

Args: `{ "metric": {...}, "propose"?: bool, "requested_by"?: string }`

```json
{ "metric": { "name": "환불률", "calc": "derived", "object": "주문",
  "derived": { "op": "ratio", "a": "환불 주문 수", "b": "주문 수", "scale": 100 },
  "unit": "%", "good_direction": "down", "target": 5, "grain": "day" } }
```

- `agg`: `count`, `sum`, `avg`, `count_distinct`, `percentile` (with `percentile` 50, 90, 95 or 99), `sla` (with `sla: { start, end, minutes, goal? }`).
- `agg` also accepts `p90` and the like. Derived `a` and `b` accept ids or names.
- The definition is checked by building its SQL. A bad field returns `error.unknown_field`.
- With `propose: true` the metric is not saved. A metric change request is created and `{ "approval": {...} }` is returned. Agents should use this.

### `delete_metric`

Args: `{ "id" }`. Fails with `error.metric_in_use` when a derived metric uses it.

### `suggest_metrics`

Args: `{ "objects"?: string[], "object"?: string }`. Asks the model for 3 to 8 metrics. Nothing is saved.

```json
{ "candidates": [
  { "name": "평균 첫 응답 시간", "description": "접수부터 첫 응답까지 걸린 평균 분", "kind": "avg", "calc": "aggregate",
    "object": "bb560549b4f9232a", "object_name": "문의", "agg": "avg", "field": "첫 응답 분",
    "unit": "분", "good_direction": "down", "preview": 30.09, "preview_text": "30.09분" }
] }
```

Save picked candidates with `save_metric` (plain metrics before derived ones).

## AI properties

### `ai_properties`

Args: `{ "object"? }`.

```json
{ "ai_properties": [
  { "id": "c19f08beaba596ce", "name": "VOC 분류", "object": "bb560549b4f9232a", "object_name": "문의",
    "kind": "classify", "inputs": ["본문"], "prompt": "...",
    "categories": [{ "value": "배송 지연", "rule": "약속한 도착일이 지났거나 배송 조회가 멈춤" }],
    "target_lang": null, "model": "auto", "run": "new", "time": "07:00", "group": "", "threshold": 0.6,
    "values": 379, "feedback": 4, "accuracy": 75, "pending": "7a1c700e67657b6e", "running": false,
    "last_run_at": "2026-12-21T05:22:58Z", "last_test": { "count": 100, "before": 75, "after": 75, "changed": 0, "rerun": 379 } }
] }
```

- `kind`: `classify`, `sentiment` (positive, neutral, negative), `yesno` (yes, no), `summary`, `translate`.
- `run`: `new` (after each sync, new rows only), `daily` (at `time`), `manual`.
- `pending` is the id of an open criteria change request.

### `ai_property`

Args: `{ "id" }`. Same shape plus `counts_7d: [{ value, count }]` and `draft` (the pending definition, or `null`).

### `save_ai_property`

Args: `{ "property": {...}, "apply"?: bool }`

- A new property runs right away when `run` is `new`.
- When the kind, inputs, prompt or criteria of a property that already has values change, the change waits as a criteria change request. The result is `{ "approval": {...}, "property": {...} }`. `apply: true` saves without a request.

### `delete_ai_property`

Args: `{ "id" }`. Deletes its values.

### `run_ai_property`

Args: `{ "id", "all"?: bool }`. Without `all`, only rows without a value. With `all`, every row except ones with feedback. Batches of 20 through `host.model_json`. Returns `{ "started": true }`.

### `test_ai_property`

Args: `{ "id", "draft"?: {...} }`. Runs the draft (or the pending definition) on up to 100 records, rows with feedback first. The result goes to `last_test` and to the open request.

### `ai_results`

Args: `{ "id", "filter"?: "wrong" | "unchecked" | "low", "limit"?: 50, "offset"?: 0 }`

```json
{ "property": "c19f08beaba596ce", "kind": "classify", "allowed": ["배송 지연", "환불 요청"], "total": 379,
  "accuracy": 75, "feedback": 4,
  "rows": [{ "key": "Q-184042", "input": "본문: 배송 조회가 멈춰 있어요", "value": "배송 지연", "confidence": 0.58,
             "feedback": "fixed", "fixed": "환불 요청", "approved": false, "at": "..." }] }
```

### `feedback`

Args: `{ "property", "key", "verdict": "ok" | "fixed" | "clear", "value"? }`

- `fixed` needs `value` and adds the record to the property's fixed values request.
- Approved fixed values become examples in later prompts.

## Approvals

### `approvals`

Args: `{ "status"?: "pending" | "approved" | "rejected" }`

```json
{ "approvals": [
  { "id": "3685f57e8aebe80f", "kind": "fixed_value", "target": "c19f08beaba596ce", "target_name": "VOC 분류",
    "object_name": "문의", "requested_by": "feedback", "status": "pending", "at": "2026-12-21T05:22:59Z",
    "before": null, "after": null, "note": "", "test": null,
    "items": [{ "key": "Q-184042", "input": "본문: 배송 조회가 멈춰 있어요", "before": "배송 지연", "after": "환불 요청", "confidence": 0.58 }] }
], "counts": { "pending": 4, "approved": 0, "rejected": 0 } }
```

Kinds:

- `low_confidence`: AI values under the threshold. Approving keeps them.
- `fixed_value`: values people fixed. Approving makes them prompt examples.
- `criteria_change`: an AI property definition. `before` and `after` hold the two definitions.
- `metric_change`: a metric definition proposed with `propose: true`.

### `approve`, `reject`

Args: `{ "id", "note"? }`. Returns `{ "approval": {...} }`.

- Approving a criteria change saves the definition, deletes values not fixed by a person and runs the property again (unless `run` is `manual`).
- Rejecting low confidence values deletes the unchecked ones. Rejecting fixed values clears that feedback.

## Jobs

### `jobs`

Args: `{}`. Returns `{ "jobs": [{ id, kind, target, done, total, started_at }] }`.

## MCP tools

The `mcp` server (`bin/data_link mcp`) reads the plugin database directly.

| tool | args | returns |
|---|---|---|
| `data_link_metrics` | `object?` | the metric list as above, plus a text summary |
| `data_link_query` | `metric`, `from?`, `to?`, `grain?`, `by?`, `filters?` | the `query` result, plus a summary such as `매출 2026-12-01..2026-12-21 (week): 41.58억원` |
| `data_link_records` | `object`, `filters?`, `q?`, `columns?`, `sort?`, `limit?` (200 at most), `offset?` | the `records` result |

Postgres metrics work in MCP when the app sends the `postgres_url` secret on the first stdin line.
