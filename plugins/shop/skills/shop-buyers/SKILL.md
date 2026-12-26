---
name: shop-buyers
description: Answer questions about the Shop plugin's buyers - who buys again, who stopped, and what one buyer ordered.
---
# Buyers

- **Who buys again or stopped**: call `shop_buyers` with `group`: `first` (one order), `again` (more than one) or `away` (none for 60 days). Say how many and how much they spent.
- **One buyer**: call `shop_buyers` with the buyer number or the last four digits of the phone number, then `shop_orders` with the buyer number.

Use the buyer number (such as C0012) for a person. Names and phone numbers are masked: do not try to complete them or to put them together from other places.
