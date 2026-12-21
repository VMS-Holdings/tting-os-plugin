---
name: metrics
description: Answer questions about business numbers (counts, revenue, response time, SLA, ratios) from the metrics defined in the Data link plugin.
---
# Metrics

1. Call `data_link_metrics` to find the metric. Match by name, then by object.
2. Call `data_link_query` with the metric id, a `from` and `to` range and a `grain`. Add `by` to split by a field.
3. Answer with the total and the trend. Use the unit and say whether the change is good with `good_direction`. Compare with `target` when it is set.
4. To show example rows, call `data_link_records` with the object and the same filters.

Do not make up metrics. When nothing fits, say which metric is missing and that it can be added in the Data link screen.
