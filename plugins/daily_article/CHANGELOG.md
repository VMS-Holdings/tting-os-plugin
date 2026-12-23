# Changelog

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
