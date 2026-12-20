# Changelog

## 0.2.2

- The app is now called tting-task-manager. The plugin reads the variables the app gives it as `TTING_TASK_MANAGER_*`
  and falls back to `TTING_OS_*`, so the same bundle runs in apps released before and after the rename. <!-- keep-legacy-name -->
- The description and the `hello_greet` MCP tool description name the app tting-task-manager.

## 0.2.1

- The greeting notice no longer starts with the plugin name. The app already shows a notice as `<plugin name>: <text>`, so the name appeared twice.

## 0.2.0

- Greetings are counted in the plugin's own SQLite file (`TTING_TASK_MANAGER_PLUGIN_DB`). The table comes from `migrations/0001_greetings.sql`, which the app runs on that file only. `greet` and the `hello_greet` MCP tool return `count`.

## 0.1.1

- The screen follows the app layout: title, a greeting card, the greetings sent and an empty state, in light and dark themes.

## 0.1.0

- First version: `greet` command, a screen and the `hello_greet` MCP tool.
