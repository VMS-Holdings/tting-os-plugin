# Changelog

## 0.3.2

- Find blogs: a reason too short to say anything (a model once answered "x") counts as no reason. The blog is asked
  about once more, and if there is still none its latest post titles are shown.

## 0.3.1

- Find blogs: every blog in the list now has a reason. The model is asked to write one even when the latest posts are
  apart from your interests, blogs it leaves without one are asked about once more, and if there is still none the
  latest post titles are shown instead.
- Find blogs: every blog shows how often it posts, including "less than 1 post a month" and "only one dated post".
  Posts dated year 1, 1970 or in the future no longer make a blog look like it almost never posts.
- Adding an address: a blog's front page that marks itself as an article (for example `og:type` = `article`, or one long
  `<article>`) is added as the blog when it has a feed, not as a single post.

## 0.3.0

- Find blogs by interest: write what you want to follow, and the plugin lists blogs whose feed it could open, with the
  date of the latest post, how often they post and one line on why they fit. Only the blogs you tick are added, and
  posts are fetched once afterwards. With no blog yet, this is the first thing on the screen; later it opens from
  "Find more blogs" with your interests filled in and the blogs you already follow left out.
- The model only suggests addresses. The plugin reads each one itself over the public internet, leaves out those without
  a feed, and marks feeds that post more a day than the shorts made per fetch, feeds with no post for 180 days, feeds
  without dates and unofficial mirrors.
- A blog you follow that has had no post for 180 days is marked as inactive.

## 0.2.2

- The plugin reads the files, folders and language the app gives it from the `TTING_TASK_MANAGER_*` variables.

## 0.2.1

- The `daily_article_recent` MCP tool description and the User-Agent of feed requests are updated.

## 0.2.0

- Sources, seen posts, state and articles are kept in the plugin's own SQLite file (`migrations/0001_init.sql`).
  On first start the JSON files of 0.1.x move into it and are renamed to `<name>.migrated`.
  Source text, scene audio and video stay as files in `items/<id>/`.

## 0.1.1

- No subtitles on the shorts. The diagrams use the space instead.

## 0.1.0

- First version: blog and post links, daily fetch, rewritten articles and 60-second vertical shorts with animated diagrams,
  edge-tts narration, 90-day retention, save to a vault, mp4 export with ffmpeg, MCP tools.
