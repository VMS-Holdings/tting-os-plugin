---
name: shop-sell
description: Answer questions about orders, purchase orders, tracking numbers, prices and profit in the Shop plugin, and say what has to be done today.
---
# Selling

- **What to do today**: call `shop_orders` once for each of `step: "link"`, `"buy"` and `"ship"`, then `shop_listings` with `state: "check"` and `"halt"`. Say how many there are, the oldest first, and the screen where each is done: Orders, Purchase orders, Tracking numbers or Store listings.
- **One order**: call `shop_orders` with the order number, the product, the buyer number or the tracking number. Set `from` when it is older than 30 days.
- **Profit**: call `shop_orders` for the days asked and add up the profit of the lines. Leave out canceled lines, and say how many lines have no known cost.
- **Prices**: call `shop_listings`. Compare the price with the calculated one and with the profit per piece. Suggest a price only when asked, and show the sum behind it.

Nothing here sends, buys, ships or cancels. Say which button does it.
