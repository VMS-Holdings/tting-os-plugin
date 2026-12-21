# Changelog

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
