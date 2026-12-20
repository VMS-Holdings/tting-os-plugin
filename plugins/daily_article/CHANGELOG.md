# Changelog

## 0.2.1

- The app is now called tting-task-manager. The plugin reads the variables the app gives it as `TTING_TASK_MANAGER_*`
  and falls back to `TTING_OS_*`, so the same bundle runs in apps released before and after the rename. <!-- keep-legacy-name -->
- The `daily_article_recent` MCP tool description and the User-Agent of feed requests name the app tting-task-manager.

## 0.2.0

- Sources, seen posts, state and articles are kept in the plugin's own SQLite file (`migrations/0001_init.sql`).
  On first start the JSON files of 0.1.x move into it and are renamed to `<name>.migrated`.
  Source text, scene audio and video stay as files in `items/<id>/`.

## 0.1.1

- No subtitles on the shorts. The diagrams use the space instead.

## 0.1.0

- First version: blog and post links, daily fetch, rewritten articles and 60-second vertical shorts with animated diagrams,
  edge-tts narration, 90-day retention, save to a vault, mp4 export with ffmpeg, MCP tools.
