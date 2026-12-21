---
name: recommend
description: Suggest responses to a metric alert or a metric problem with the Response suggestions plugin, backed by metric values and documents.
---
# Response suggestions

1. Find the alert with `metric_alert_recent` when the person talks about an alert, and take its `id`.
2. Call `action_assist_recommend` with `alert_id`, or with `metric` (Data link metric id or name) and `question`.
3. When the status is `queued` or `running`, wait about a minute and call again with the same arguments.
4. Give each option with its title, why, steps, effect and risk, and name the evidence it rests on (metric values, document paths).

Do not add numbers that are not in the evidence. When the status is `empty`, say that no option was backed by evidence and suggest widening the evidence scope on the plugin screen.
