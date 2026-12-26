---
name: shop-collect
description: Find products a shop could sell and add them to the Shop plugin's collected products, for a person to look at. Use for sourcing, supplier product pages and "find something like this".
---
# Collecting products

1. Call `shop_finds` and `shop_products` with the main words first. Leave out what is already there.
2. For each product, read its own page. Take the name, the price of one piece, the currency, the minimum quantity and the options from the page, never from memory or from a search result.
3. Call `shop_find_add` with the page's address. `supplier` must be a registered supplier. When it is not registered, say so and name the seller: suppliers are added under Product pool, Suppliers.
4. Report each product with its price, its minimum quantity and the page.

- Whether a picture may be used is for a person to decide. Repeat what the page says about it and add nothing.
- A page that needs a login cannot be read. Give its address and say that it has to be typed in.
