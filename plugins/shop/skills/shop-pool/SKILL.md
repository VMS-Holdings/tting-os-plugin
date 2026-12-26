---
name: shop-pool
description: Answer questions about the Shop plugin's products - cost, suppliers, stock, what runs out - and write product names and descriptions.
---
# The product pool

- **Cost, supplier or stock of a product**: call `shop_products` with `search`. Cost is in the base currency at today's rate and includes the supplier's shipping and duty.
- **What is running out**: call `shop_products` with `stock: "low"` or `stock: "out"`. Say the option, what is left and which supplier has some. No number for a supplier's stock means that it is not known, not that there is none.
- **Name or description**: read the product first, then call `shop_product_update` with its number (such as P000117). Write from the facts in the product only: no materials, sizes, certificates or effects that are not there. Keep the name under 50 characters, in the language of the shop's buyers.

Prices, suppliers and what the shops show do not change here. A person changes them in Shop.
