# Changelog

## 0.3.0

- Find blogs by interest. Write what you want to follow and the model suggests about 20 blogs, newsletters or paper
  feeds. The plugin opens every address itself the way "Add" does and drops the ones with no feed, the ones that do
  not open and the blogs already followed. For the rest it measures the last post date, posts per day and the recent
  titles, and the model writes a one-line reason and the order from those titles only.
- Candidates show name, feed address, last post date, posts per day or week, the reason and marks (unofficial mirror,
  many posts, long quiet). A candidate is checked only when its feed answered, it posted in the last 180 days and it
  posts no more a day than shorts per fetch; the others say why they are not. "Add picks" adds the checked ones in
  one go and fetches once. Nothing is added without being picked.
- With no blog yet the screen starts with the interests box; the address box stays below it. Later, "Find more" in
  Blogs opens it again with the saved interests. The interests and the last search are kept in kv (no new table).
- A blog with no new post for over 180 days is marked "long quiet" in Blogs. Nothing is removed.
- A blog added while a fetch or video export runs is fetched once that job ends, instead of waiting for the next day.
- A fetch no longer writes back a blog list that changed while it ran (a blog added or removed meanwhile stays so).
- The search runs beside a fetch or an export; only one search runs at a time.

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
