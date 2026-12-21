---
name: ask
description: Answer quick questions about a business metric (this week's revenue, yesterday's inquiries) from the values Metric board keeps.
---
# Ask a metric

1. Call `metric_board_ask` with the question as written, for example `{ "question": "이번 주 문의 수" }`.
2. Answer with the first content block. It has the metric, the period and the value.
3. The second block is JSON with `daily_last_30_days`, `target` and `good_direction`. Use it for trends and comparisons.
4. When the tool says no metric matched, list the metric names it gave and ask which one was meant.

The values come from an hourly snapshot. Say the time in `snapshot_at` when the user needs the latest number. For splits by a property or a custom range, use the Data link tools (`data_link_query`).
