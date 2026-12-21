# metric_board API

Other plugins call these methods with `host.plugins.call("metric_board", method, args)`. The UI uses the same methods.

- Every method takes one JSON object `args` and returns one JSON value.
- Errors meant for people have code `-32000` and a locale key as the message (`error.metric_gone`, `dl.error.pg_timeout`, ...). Keys that start with `dl.` come from data_link.
- Numbers come from data_link `query`. This plugin never writes SQL.

## Period arguments

Methods that read numbers take the same period arguments.

| Field | Values | Default |
| --- | --- | --- |
| `grain` | `hour`, `day`, `week`, `month` | `day` |
| `preset` | `today`, `yesterday`, `this_week`, `last_week`, `last7`, `last14`, `last30`, `last90`, `this_month`, `last_month`, `last8w`, `last6m`, `last12m`, `custom` | by grain: `today`, `last7`, `last8w`, `last6m` |
| `from`, `to` | `YYYY-MM-DD`, with `preset: "custom"` | |
| `compare` | `previous`, `year`, `none` | `previous` |

`previous` is the period of the same length just before. With a monthly preset it is the same number of whole months before.

## Methods for other plugins

### `ask`

Args: `{ "question": "이번 주 채널별 문의 수" }`

The model picks a metric, range, grain and split from the metric list. The answer line is built from the numbers, not by the model.

```json
{ "ok": true, "question": "이번 주 채널별 문의 수",
  "metric": { "id": "ecc34afd9bcaab47", "name": "문의 수", "unit": "건", "good_direction": "down", "kind": "count", "target": null, "object": "bb560549b4f9232a" },
  "from": "2026-12-21", "to": "2026-12-21", "grain": "day", "by": "채널", "by_name": "채널",
  "chart": { "kind": "trend", "labels": ["2026-12-21"], "series": [{ "name": "채널톡", "values": [9] }, { "name": "전화", "values": [4] }], "total": 15, "target": null },
  "answer": "2026-12-21 문의 수: 15건. 직전 기간보다 -16.7%. 채널 1위 채널톡(9건)" }
```

No match: `{ "ok": false, "reason": "no_match", "question": "...", "answer": "맞는 지표가 없어요" }`.

### `panel`

Args: period arguments plus `{ "panel": Panel }`. A Panel is `{ id, kind, metric, metrics, prop, x, y, w, h, opts: { chart, target, values, legend, by } }` with `kind` one of `kpi`, `trend`, `breakdown`, `table`.

`kpi` result:

```json
{ "kind": "kpi", "metric": { "id": "...", "name": "문의 수", "unit": "건", "good_direction": "down" },
  "value": 117, "prev": 134, "delta": -12.69, "delta_kind": "pct", "tone": "good",
  "target": null, "target_gap": null, "spark": [18, 18, 15, 15, 18, 18, 15], "empty": false, "from": "2026-12-15", "to": "2026-12-21" }
```

- `delta_kind` is `pp` (percentage points) for `%` metrics and `pct` otherwise. `delta` is null when the previous value is 0.
- `tone` is `good`, `bad` or `flat`, read with `good_direction`.
- `trend` returns `{ labels, series: [{ name, values }], prev, total, target }`. `breakdown` returns `{ prop, items: [{ label, value }], other }`. `table` returns `{ prop, rows: [{ label, value, change, cells }], columns: [{ metric, error }] }`.

### `analyze`

Args: period arguments plus `{ "metric": id or name }`.

```json
{ "metric": { "name": "문의 수", "unit": "건" }, "kpi": { "value": 117, "prev": 134, "delta": -12.69 },
  "range": { "from": "2026-12-15", "to": "2026-12-21" }, "cmp": { "from": "2026-12-08", "to": "2026-12-14" }, "compare": "previous",
  "chart": { "labels": ["2026-12-08", "..."], "values": [14, "..."], "band": 7, "target": null },
  "contributions": [{ "prop": "상태", "prop_name": "상태", "value": "종결", "contrib": -28, "cur": 90, "prev": 118 }],
  "drill": { "prop": "상태", "value": "종결", "by": "채널", "by_name": "채널", "items": [{ "label": "채널톡", "value": 41 }] },
  "props": [{ "field": "채널", "name": "채널" }], "object": "bb560549b4f9232a", "time": "접수 시각", "filters": [] }
```

- `contributions` splits the change between the two periods by property value, largest first (top 10). Count and sum use differences. Ratio metrics use the numerator over the whole denominator. Other kinds weigh each value by its record count.
- `chart.values` holds the previous period first, then the current one from index `band`.

### `records`

Args: `{ "object": id or name, "groups": [[Condition]], "q"?: string, "columns"?: [field], "sort"?: { "field", "dir" }, "limit"?: 50, "offset"?: 0 }`

- A Condition is `{ "field", "op", "values": [string], "n"?: number }`. Conditions in a group are AND. Groups are OR.
- `op` adds these to the data_link operators: `today`, `this_week`, `last_week`, `this_month`, `last_month`, `last_n_days` (uses `n`), `between` (two dates), `avg_gt`, `avg_lt` (`n` times the field's average).

```json
{ "object": "bb560549b4f9232a", "key": "문의ID", "columns": ["문의ID", "본문", "채널"], "rows": [{ "문의ID": "Q-184246", "본문": "...", "채널": "전화" }], "total": 31, "capped": false }
```

With more than one group, each group reads at most 1,000 records and `capped` is true when a group hit that limit.

### `today`

Args: `{}`. The pinned metric cards for the last 7 days (or the first four cards of the first dashboard when nothing is pinned).

```json
{ "cards": [{ "kind": "kpi", "metric": { "name": "문의 수" }, "value": 117, "delta": -12.69, "tone": "good" }], "range": { "from": "2026-12-15", "to": "2026-12-21" }, "pinned": true }
```

### `snapshot`

Args: `{}`. Refreshes and returns the values the MCP tool answers from.

```json
{ "at": "2026-12-21T06:15:12Z", "lang": "ko",
  "metrics": [{ "id": "...", "name": "문의 수", "unit": "건", "good_direction": "down", "target": null,
    "windows": { "last7": { "from": "2026-12-15", "to": "2026-12-21", "value": 117, "text": "117건" } },
    "daily": [{ "t": "2026-11-22", "value": 0 }] }] }
```

`windows` has `today`, `yesterday`, `this_week`, `last_week`, `last7`, `last30`, `this_month` and `last_month`. `daily` covers the last 30 days.

### `format_value`

Args: `{ "value": 1285000000, "unit": "원", "lang"?: "ko" }` returns `{ "text": "12.85억원" }`.

## Methods for the screen

These work for other plugins too, but their shapes may change with the screen.

| Method | Args | Result |
| --- | --- | --- |
| `overview` | `{}` | `{ dashboards, views, metrics, objects, pins, exports, error }` |
| `board` | period + `{ id }` | `{ dashboard, range, cmp, grain, panels: { <panel id>: panel result or { error } } }` |
| `new_dashboard`, `duplicate_dashboard`, `save_dashboard`, `delete_dashboard` | `{ name? }`, `{ id }`, `{ dashboard, moved? }`, `{ id }` | `{ dashboard }` |
| `explain` | period + `{ panel }` | `{ summary, changes: [{ text, value, tone }], evidence, dropped }` |
| `analysis_summary`, `drill` | period + `{ metric }`, period + `{ metric, prop, value }` | `{ lines }`, `{ items }` |
| `nl_filter` | `{ object, text }` | `{ groups, dropped, text }` |
| `record_stats` | `{ object, groups, q? }` | `{ by, by_name, items, other, days, total, sample }` |
| `views`, `save_view`, `delete_view` | `{}`, `{ view }`, `{ id }` | `{ views }`, `{ view }` |
| `fields`, `distinct`, `metrics`, `default_panels` | `{ object }`, data_link `distinct` args, `{}`, `{}` | |
| `pin` | `{ metric, on }` | `{ pins }` |
| `export_panel_csv`, `export_dashboard_csv`, `export_records_csv`, `save_png`, `exports` | | `{ export: { id, name, kind, status, progress, path, error } }` |

Exports are written to `<data>/exports/`. The dashboard ZIP and the records CSV run in the background and send the notice `notice.export_done`.
