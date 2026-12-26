---
name: shop-inquiries
description: Go through the inquiries of the Shop plugin and write reply drafts from the order, the product and the stock.
---
# Inquiries

1. Call `shop_inquiries`. It gives the ones that wait for an answer, with the conversation, the order and the draft there is.
2. For an inquiry about an order, call `shop_orders` with its order number. For a product, call `shop_products`.
3. Write the reply with `shop_inquiry_draft`, in the buyer's language, in two to four sentences: answer the question first, then what happens next.

- Promise only what the data shows. No delivery day, refund or exchange that a person has not decided. When one is needed, say so to the user instead of writing it.
- Do not replace a draft that a person wrote (`draft_by` is `hand`) unless asked.
- A draft is not sent. A person reads it and sends it in Shop, Inquiries.
