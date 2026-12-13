---
name: briefing
description: Brief the user on today's stock report and the quant models' paper trading from the stock quant investing plugin.
---
# Briefing

1. Call `stock_report` for the market the user asks about (both `kr` and `us` when not named).
2. Lead with the user's watchlist, then the strongest and weakest stocks: name, total signal and the one or two signals that drive it.
3. When the user asks about one stock, call `stock_lookup` and answer from its signals and headlines only.
4. For questions about the models, call `stock_paper`. These are paper trades; never present them as orders or advice.
