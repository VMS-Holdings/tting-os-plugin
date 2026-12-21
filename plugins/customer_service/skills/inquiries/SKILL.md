---
name: inquiries
description: Answer questions about customer inquiries with the Customer Service plugin - metric values and trends, recent alerts, what to do about them, and what the company's documents say.
---
# Customer inquiries

Pick the tool by what is asked.

- **A number or a trend** (this week's refund inquiries, average first response time): call `customer_service_metrics` to find the metric, then `customer_service_query` with its id, `from`, `to` and `grain`. Add `by` to split by a field. Say the unit, compare with `target` when it is set, and use `good_direction` to tell whether a change is good.
- **Example inquiries behind a number**: call `customer_service_records` with the object and the same filters.
- **What changed or went wrong**: call `customer_service_alerts`, with `status: "new"` for alerts nobody has seen. Say the rule, the value and what it was compared with (`basis`).
- **What to do about it**: call `customer_service_recommend` with the `alert_id`, or with a `metric` and a `question`. When the status is `queued` or `running`, wait about a minute and call again with the same arguments. Give each option with its steps, effect, risk and the evidence it rests on. When the status is `empty`, say that no option had enough evidence.
- **A policy or a guide**: call `customer_service_ask_documents` with the question as written. Answer only from the returned passages, put the passage number after each sentence like `[1]`, and list the file paths at the end. Use `customer_service_search_documents` to look up a term.

Do not make up metrics, alerts, numbers or rules. When nothing fits, say what is missing: metrics are added in the Data tab and documents in the Documents tab of Customer Service.
