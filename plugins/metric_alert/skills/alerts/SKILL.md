---
name: alerts
description: Answer questions about recent metric alerts (sudden drops, spikes, threshold breaches, scheduled reports) from the Metric alerts plugin.
---
# Metric alerts

1. Call `metric_alert_recent`. Pass `status: "new"` for alerts nobody has acknowledged, `since` for a time range.
2. For each alert, say the rule, the metric value and what it was compared with (`basis`: average and change for anomalies, the limit for thresholds). Reports carry their lines in `summary`.
3. To look at the metric itself, use the Data link tools (`data_link_query`) with the metric id in `items[].metric` and the alert's `filters`.

Do not make up alerts. When the list is empty, say so and name the time range you checked.
