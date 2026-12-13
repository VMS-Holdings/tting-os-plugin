---
name: brief
description: Brief the user on new posts from the blogs they follow, using the daily article plugin.
---
# Brief

1. Call `daily_article_recent` (last 7 days unless the user names a period).
2. Group the articles by site. Give each one line from its summary and the source link.
3. When the user asks about one article, call `daily_article_read` with its id and answer from that article only.
