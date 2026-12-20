# Changelog

## 0.2.1

- The greeting notice no longer starts with the plugin name. The app already shows a notice as `<plugin name>: <text>`, so the name appeared twice.

## 0.2.0

- Greetings are counted in the plugin's own SQLite file (`TTING_TASK_MANAGER_PLUGIN_DB`). The table comes from `migrations/0001_greetings.sql`, which the app runs on that file only. `greet` and the `hello_greet` MCP tool return `count`.

## 0.1.1

- The screen follows the app layout: title, a greeting card, the greetings sent and an empty state, in light and dark themes.

## 0.1.0

- First version: `greet` command, a screen and the `hello_greet` MCP tool.
