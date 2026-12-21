# metric_alert API

Other plugins call these methods with `host.plugins.call("metric_alert", method, args)`. The UI uses the same methods.

- Every method takes one JSON object `args` and returns one JSON value.
- Errors meant for people have code `-32000` and a locale key as the message (`error.not_found`, `error.need_metric`, ...). Look the key up in `locales/<lang>.json`. Errors that came from data_link are `data_link:<data_link key>` (`data_link:error.no_metric`), or `error.data_link` when data_link did not answer.
- Ids are 16 hex characters. Times are RFC 3339 UTC (`2026-12-22T00:05:00Z`).
- Metric values come from data_link `query`. A rule names metrics by data_link metric id.

## Alerts (what action_assist reads)

### `alerts`

Args: `{ "since"?: string, "status"?: "new" | "acked", "rule"?: string, "limit"?: number }`

- `since`: RFC 3339 UTC. Only alerts raised at or after it.
- `limit`: 1 to 500, default 200. Newest first.

```json
{ "alerts": [
  { "id": "fc639d5e08946af5", "rule": "825cf8ed9277dc40", "rule_name": "첫 응답 지연", "kind": "anomaly",
    "at": "2026-12-22T00:05:00Z", "period": "2026-12-21", "status": "new", "acked_at": null,
    "title": "첫 응답 지연",
    "text": "첫 응답 시간 P90 70.2분, 직전 14일 평균 대비 +21.6% (표준편차 1.31배)",
    "summary": ["첫 응답 시간 P90 70.2분, 직전 14일 평균 대비 +21.6% (표준편차 1.31배)"],
    "items": [{ "metric": "5f47a21516e0dc85", "name": "첫 응답 시간 P90", "unit": "분", "good_direction": "down",
                "value": 70.2, "prev": 57.71, "change_pct": 21.63, "t": "2026-12-21", "target": 30, "error": null }],
    "basis": { "method": "stddev", "limit": 1, "mean": 57.71, "sd": 9.52, "n": 14, "change_pct": 21.63, "z": 1.31, "direction": "up" },
    "filters": [], "grain": "day", "baseline": 14,
    "series": [{ "t": "2026-12-20", "value": 42.9 }, { "t": "2026-12-21", "value": 70.2 }],
    "deliveries": [{ "kind": "app", "ok": true, "at": "2026-12-22T00:05:01Z", "error": null, "ref": null }],
    "timezone": "Asia/Seoul", "manual": false }
], "counts": { "new": 6, "acked": 1, "all": 7 } }
```

- `kind`: `anomaly`, `threshold`, `scheduled`, `report`.
- `period`: the metric bucket that was checked (`2026-12-21`, `2026-12-21T09:00`, the Monday for weeks) for anomaly and threshold alerts, the check slot (`2026-12-22`) for scheduled and report alerts, `run:<time>` when a person ran the rule. One rule raises one alert per period.
- `items`: the watched metric (anomaly, threshold) or every metric of the rule (scheduled, report). `prev` is the average the anomaly was compared with, or the previous bucket for scheduled and report rules. `change_pct` is against `prev`.
- `basis`: how the anomaly or threshold was judged. `method` is `stddev`, `percent`, `gt` or `lt`; `limit` is the multiple, the percent or the threshold. `null` for scheduled and report alerts.
- `filters`: the data_link filters the rule adds to the metric. Pass them to data_link `query` to look at the same slice.
- `series`: up to 30 buckets ending with the checked one.
- `summary`: the lines sent to Slack. Reports carry the model's three lines here.
- `text`, `title`, `summary` are written in the app language of the moment the alert was raised.

### `alert`

Args: `{ "id": string }`. Returns one alert in the same shape. `error.not_found` when it is gone.

### `ack`

Args: `{ "id"?: string, "ids"?: string[], "all"?: true }`. Marks new alerts as acknowledged.

```json
{ "acked": 1, "counts": { "new": 5, "acked": 2, "all": 7 } }
```

### `resend`

Args: `{ "id": string, "kind": "slack" | "task" }`. Sends the alert again to that destination and returns the alert with the new delivery result.

## Rules

### `rules`

Args: `{}`. Returns `{ "rules": [rule] }` in the order they were added.

### `rule`

Args: `{ "id" }`. Returns one rule.

### `save_rule`

Args: `{ "rule": {...} }` (`id` empty for a new one). Returns the saved rule.

```json
{ "rule": {
  "name": "매출 급감", "kind": "anomaly", "enabled": true,
  "metrics": ["6f38f10fcba2d56d"], "filters": [{ "field": "상태", "op": "eq", "values": ["결제 완료"] }],
  "grain": "day", "baseline": 14, "method": "percent", "value": -10, "direction": "both",
  "op": "gt", "check": "hourly", "time": "09:00", "weekday": 1, "window_from": "09:00", "window_to": "22:00",
  "timezone": "Asia/Seoul", "repeat_hours": 24,
  "dest": { "slack": true, "task": true, "project": "" } } }
```

| field | meaning |
|---|---|
| `kind` | `scheduled`, `anomaly`, `threshold`, `report` |
| `metrics` | data_link metric ids. Anomaly and threshold keep the first; scheduled and report take up to 12 |
| `filters` | data_link filters, anomaly and threshold only |
| `grain` | bucket compared: `hour`, `day`, `week` (`hour` only for anomaly and threshold) |
| `baseline` | anomaly: number of earlier buckets in the average, 2 to 90 (default 14) |
| `method` | anomaly: `stddev` (`value` is the multiple, default 3) or `percent` (`value` is the signed change: `-10` alerts on a 10% drop, `10` on a 10% rise) |
| `direction` | anomaly with `stddev`: `up`, `down`, `both` |
| `op`, `value` | threshold: `gt` or `lt` the value |
| `check` | `hourly` (anomaly and threshold only, inside `window_from`..`window_to`), `daily`, `weekdays`, `weekly` (on `weekday`, 1 = Monday) at `time` |
| `timezone` | IANA name. Empty: the computer's own zone. The schedule and the buckets follow it |
| `repeat_hours` | after an alert, the rule waits this long before it alerts again (0: every period). Runs by hand do not wait |
| `dest` | app notice always; `slack` uses the `slack_webhook` secret setting; `task` creates a task with `app.capture` in `project` (empty: the default list) |

The saved rule also has `created_at`, `updated_at`, `last_slot` and `last_run: { at, outcome, alert, error, slack_error }`. `outcome` is `alert`, `ok`, `sent`, `no_data`, `not_enough`, `repeat_wait`, `duplicate` or `error`.

A new rule, or a rule whose schedule changed, does not run for a slot that is already due. `run_rule` runs it at once.

### `delete_rule`

Args: `{ "id" }`. The alerts it raised stay in the history.

### `run_rule`

Args: `{ "id" }`. Checks the rule now and sends what it raises. Returns `{ "outcome", "period", "error", "alert", "rule" }`. A scheduled or report rule always sends; an anomaly or threshold rule that already alerted for the period returns `duplicate` and that alert.

### `preview_rule`

Args: `{ "rule": {...} }` (unsaved is fine). For anomaly and threshold rules: the last 30 days (72 hours, 12 weeks) with what the rule would have done.

```json
{ "metric": { "id": "6f38f10fcba2d56d", "name": "매출", "unit": "원" }, "grain": "day", "count": 30,
  "series": [{ "t": "2026-12-20", "value": 180000000 }],
  "bounds": [{ "t": "2026-12-20", "line": 168000000 }],
  "hits": ["2026-12-16", "2026-12-20"],
  "sample": { "title": "매출 급감", "lines": ["결제 완료 매출 1.8억원, 직전 14일 평균 대비 -3.6%"], "at": "12/21 00:00 기준", "t": "2026-12-20", "fired": true } }
```

`bounds` has `line` (threshold, percent) or `hi` and `lo` (standard deviation). For scheduled and report rules the result is `{ "items": [...], "sample": { "title", "lines", "at" } }`.

### `filter_options`

Args: `{ "metric" }`. Category fields of the metric's object and their values, for the filter picker: `{ "fields": [{ "field": "채널", "name": "채널", "values": ["채널톡", "전화"] }] }`.

## Other

- `overview {}`: `{ rules, metrics (data_link metrics or null), data_link_error, counts, timezone: { name, offset, label }, slack: { set, valid, masked }, lang }`.
- `slack_status {}`: `{ set, valid, masked }`. The address itself never leaves the process.
- `test_slack {}`: posts a test message to the webhook. Errors: `error.slack_not_set`, `error.slack_url`, `error.slack_network`, `HTTP <code>`.
- `format_value { value, unit, lang? }`: `{ text: "12.85억원" }`, the same rule as data_link.

## Screen routes

- An app notice for an alert opens `{ "screen": "plugin", "key": "metric_alert", "tab": "alert:<id>" }`. The screen reads `tab` from `init.route` (or a `route` message) and opens that alert in the history.
- 'See responses' sends `go` with `{ "screen": "plugin", "key": "action_assist", "tab": "alert:<id>" }`.
- 'Analyze metric' sends `go` with `{ "screen": "plugin", "key": "metric_board", "tab": "metric:<metric id>" }`.

## MCP tools

The `mcp` server (`bin/metric_alert mcp`) reads the plugin database directly.

| tool | args | returns |
|---|---|---|
| `metric_alert_recent` | `since?` (RFC 3339 or `YYYY-MM-DD`), `status?` (`new`, `acked`), `rule?`, `limit?` (100 at most, default 20) | a line per alert, plus `{ alerts }` in the shape above |
