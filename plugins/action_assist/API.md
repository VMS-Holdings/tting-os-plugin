# action_assist API

Other plugins call these methods with `host.plugins.call("action_assist", method, args)`. The UI uses the same methods.

- Every method takes one JSON object `args` and returns one JSON value.
- Errors meant for people have code `-32000` and a locale key as the message (`error.not_found`, `error.need_input`, ...). Errors from the plugins it reads are `error.data_link`, `error.metric_alert`, `error.doc_answer` when the plugin did not answer, or `<plugin>:<its key>` (`metric_alert:error.not_found`).
- Ids are 16 hex characters. Times are RFC 3339 UTC.
- It reads data_link (`metric`, `metrics`, `objects`, `query`, `records`, `preview`, `distinct`), metric_alert (`alerts`, `alert`) and doc_answer (`scopes`, `search`). metric_alert and doc_answer are optional: without them those evidence ranges are left out.

## Recommendations (what other plugins use)

### `recommend`

Args: `{ "alert"?: string, "metric"?: string, "question"?: string, "scope"?: Scope }`

- `alert`: a metric_alert alert id. Its metric, filters, grain and checked bucket set the evidence window.
- `metric`: a data_link metric id or name, for a question without an alert.
- At least one of the three. Without `scope` the last scope used is taken.
- Runs in the background and returns the run at once with `status: "running"`. Poll `rec`.

```json
{ "scope": { "metrics": true, "knowledge": true, "docs_all": false, "docs": ["718537a99e365024"] } }
```

`docs` are doc_answer scope ids; `docs_all: true` uses every scope that is switched on there.

### `ideas`

Args: `{ "metric"?: string, "question"?: string, "extra_metrics"?: string[], "scope"?: Scope }`. Same as `recommend`, with up to 4 more metrics as evidence. Returns 3 to 5 ideas.

### `rec`

Args: `{ "id" }`. One run:

```json
{ "id": "c673bc9690c0d2d7", "kind": "recommend", "at": "2026-12-21T06:23:17Z", "status": "done", "error": null,
  "source": { "alert": { "id": "0030f8c02cfc9ad7", "title": "환불률 목표 초과", "kind": "threshold", "at": "...", "text": "환불률 7.5%, 기준 3% 넘음", "status": "new" },
              "metric": "fe08a1484caf92a4", "metric_name": "환불률", "question": "", "extra_metrics": [] },
  "scope": { "metrics": true, "knowledge": true, "docs_all": true, "docs": [] },
  "context": { "title": "환불률 목표 초과", "from": "2026-12-14", "to": "2026-12-20",
               "chips": [{ "kind": "metric", "label": "환불률", "value": "7.14%" }, { "kind": "metric", "label": "환불률 목표", "value": "5%" }] },
  "options": [
    { "n": 1, "title": "롱패딩 B 출고 전 지퍼 검수 추가", "why": "상승분 가운데 VOC 분류 상품 불량이 가장 커요.",
      "evidence": [
        { "kind": "metric", "label": "VOC 분류 상품 불량", "value": "62건 (+41%)" },
        { "kind": "doc", "label": "회사/CS/정책/반품정책.md 5절 배송비", "path": "회사/CS/정책/반품정책.md" },
        { "kind": "doc", "label": "12월 품질 회의 메모", "path": "memory:n-12", "source": "memory" }
      ],
      "steps": [{ "text": "창고에 재고 지퍼 전수 검수 요청", "on": true }],
      "effect": "2주 안에 환불 감소 예상", "risk": "검수로 출고 1일 지연",
      "task": "T-1722", "task_at": "2026-12-21T06:30:00Z", "edited": false }
  ],
  "ideas": [], "dropped": 1, "skipped": [], "origin": "screen", "lang": "ko", "done_at": "2026-12-21T06:23:18Z" }
```

- `status`: `queued` (asked over MCP, the next tick runs it), `running`, `done`, `empty` (every option lacked evidence), `error` (`error` holds a locale key).
- `evidence[].kind` is `metric` (with `value`) or `doc` (with `path`). App knowledge is `doc` with `source: "memory"`.
- Evidence values are written by this plugin from data_link numbers, not by the model. An option or idea is dropped when it cites no evidence or writes a number (two digits or more, or with decimals) that is not in the evidence; `dropped` counts them.
- `skipped`: evidence ranges that could not be read (`metrics`, `docs`, `knowledge`).
- `task` is the `app.capture` reference once a task was made (empty string when the app gave none).
- Ideas: `ideas: [{ "n", "idea", "evidence", "task", "task_at" }]`.

### `latest`

Args: `{ "kind"?: "recommend" | "ideas", "alert"?: string, "metric"?: string }`. The newest run for the alert (or for the metric when `alert` is empty), or `null`.

### `recs`

Args: `{ "kind"?: "recommend" | "ideas", "limit"?: 1-500 }`. Newest first: `{ "recs": [...] }`.

### `update_option`

Args: `{ "rec", "n", "option": { "title"?, "why"?, "steps"?: [{ "text", "on" }], "effect"?, "risk"? } }`. Only the given fields change. Returns the run.

### `make_task`

Args: `{ "rec", "n" }`. Calls `app.capture { text }`: the first line is the title, then why, the checked steps, effect, risk and evidence. Returns the run. Errors: `error.task_forbidden`, `error.task_failed`.

### `delete_rec`, `set_scope`

`delete_rec { id }` returns `null`. `set_scope { scope }` keeps the default scope and returns it.

## Repeat decisions

| method | args | returns |
|---|---|---|
| `decisions` | `{}` | `{ decisions: [Decision] }` |
| `decision` | `{ id }` | Decision |
| `save_decision` | `{ decision }` (`id` empty for a new one) | Decision |
| `delete_decision` | `{ id }` | `null`. Its judgments go too |
| `object_fields` | `{ object }` | `{ object, object_name, key, time, columns: [{ field, name, kind }], filters: [{ field, name, values }] }` |
| `scan` | `{ decision }` | `{ started }`. Reads the newest 30 records and asks the model about the ones not seen yet. Also runs every 10 minutes on tick |
| `judgments` | `{ decision, status?: "pending" \| "decided", limit? }` | `{ decision, items: [Judgment], counts: { pending, decided }, accuracy: { pct, n } \| null, running }` |
| `judge` | `{ decision, key, choice }` | Judgment |
| `add_choice` | `{ decision, choice }` | Decision |

```json
{ "id": "…", "name": "환불 요청 처리 방식", "object": "bb560549b4f9232a", "object_name": "문의",
  "filters": [{ "field": "ai:c19f08beaba596ce", "op": "eq", "values": ["환불 요청"] }], "filter_labels": ["VOC 분류 환불 요청"],
  "title_field": "본문", "show": ["채널", "상담원"], "show_labels": ["채널", "상담원"],
  "choices": ["전액 환불", "부분 환불", "교환 안내", "쿠폰 보상", "반려"], "guide": "불량 사진이 있으면 전액 환불",
  "last_scan": "2026-12-21T06:40:00Z", "scan_error": null }
```

A judgment: `{ decision, key, at, row, status: "pending" | "picked" | "fixed", suggested: { choice, why, confidence, alts: [{ choice, confidence }] }, chosen, decided_at }`. The latest 30 choices go into the prompt as examples. `accuracy` is the share of the latest 50 choices that matched the suggestion.

## Other

- `overview {}`: `{ data_link: { available, error, metrics }, metric_alert: { available, error, alerts }, doc_answer: { available, error, scopes }, scope, decisions, lang }`.
- `alerts { limit? }`, `metrics {}`, `objects {}`: pass-through reads.
- `format_value { value, unit, lang? }`: `{ text: "12.85억원" }`, the same rule as data_link.

## Screen routes

- `{ "screen": "plugin", "key": "action_assist", "tab": "alert:<id>" }` opens Suggestions with that alert picked and starts a run when it has none (metric_alert 'See responses').
- `tab: "rec:<id>"` opens one run (the notice for a run queued over MCP).
- `tab: "recommend" | "repeat" | "ideas" | "history"` opens that tab.

## MCP tools

The `mcp` server (`bin/action_assist mcp`) reads the plugin database directly. It has no model and cannot reach other plugins.

| tool | args | returns |
|---|---|---|
| `action_assist_recommend` | `alert_id?`, `metric?`, `question?`, `refresh?` | the newest saved run for the alert or metric. Without one (or with `refresh`) it queues a run that the plugin process starts on its next tick, and returns `status: "queued"`; call again in about a minute |
