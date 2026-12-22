# Changelog

## 0.2.0

- Help desk connections: Channel Talk, Zendesk and Freshdesk sync on a schedule, wait out rate limits and resume where they stopped. Phone call logs come in as CSV.
- One inquiry template for every source, with agents grouped into people across channels. Board, alerts and analysis read the same inquiry metrics.
- New tabs: VOC (types, keywords, LTV loss when orders are imported), Agents (per person, needed agents by occupancy, quality criteria) and an overview of five questions with up to three actions.
- Quality checks score each closed conversation against your criteria. A person's change is kept with its reason and is not overwritten by a later check.
- Alerts for angry customers, keyword spikes and a metric limit together with a keyword spike. Reports can be monthly or quarterly and add VOC, staffing, agent and quality lines.
- Conversation exports mask customer names, emails and phone numbers unless asked.
- Inquiries become your own tasks: your conversations and angry ones nobody is on are added to the app's tasks with a summary, the earlier inquiry count, a draft reply from your FAQ and a link to the original. A task follows its conversation, closes with it and opens again when it reopens. Rules (account, type, channel, angry, minutes without a reply, tag, priority, due, project) are under Respond.
- Tasks carry a due time, are checked against the rules on every pass (a conversation given to someone else closes its task) and are never made twice when the app answers late. Names, phone numbers, emails and addresses are masked in tasks. A draft reply names its source document and is left empty when that document does not answer the question.
- Periods that have not ended, or where the data starts partway through, are tagged and left out of comparisons, saturation bands and staffing decisions. The day view now starts on the last seven finished days.
- LTV loss counts a customer as gone only after 90 days without an order (a setting). The agent table adds QA checks, angry customers and SLA columns, filters and sorting.
- Zendesk and Freshdesk first syncs keep what they read when a rate limit stops them partway through a page, and pace their per-ticket calls. Help desk conversations follow their own status instead of the quiet-hours close.

## 0.1.1

- Documents answer questions written in Japanese and Chinese. They used to find nothing unless the whole clause was in the document.
- Opening the screen for the first time makes one overview dashboard, not several.
- Numbers in tables stay on one line in Japanese and Chinese.

## 0.1.0

- First release. Connect customer inquiries (CSV, Excel, Postgres or typed in) and see them as metrics on a dashboard, with one box that answers questions about metrics and documents.
- Analysis shows which fields moved a metric and the records behind it. Alert rules send app notices, Slack messages and tasks when a metric changes or passes a limit.
- Responses to an alert or a question come with their evidence and turn into tasks. Repeat decisions suggest a choice for each new record.
- Documents answer with citations, and FAQ entries and reply scripts are made from real inquiries.
