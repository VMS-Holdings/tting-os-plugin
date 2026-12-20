# Changelog

## 0.2.2

- The app is now called tting-task-manager. The plugin reads the variables the app gives it as `TTING_TASK_MANAGER_*`
  and falls back to `TTING_OS_*`, so the same bundle runs in apps released before and after the rename. <!-- keep-legacy-name -->
- The `stock_report` MCP tool description names the app tting-task-manager.

## 0.2.1

- `permissions.network` lists only the hosts the plugin reaches instead of `*`: Naver Securities and Yahoo Finance for
  reports, github.com for model sources, release-assets.githubusercontent.com for the Python that uv downloads when
  none is installed, and pypi.org · files.pythonhosted.org for model packages.
- Models can be added only from `https://github.com/` repositories (or a local `file://` one).

## 0.2.0

- Reports, watchlist, schedule state and the quant registry and ledger are kept in the plugin's own SQLite file
  (`migrations/0001_init.sql`). On first start the JSON files of 0.1.x move into it and are renamed to `<name>.migrated`.
  External model sources and venvs stay in `quant/models/`.

## 0.1.0

- First version: daily reports on the largest stocks in Korea (Naver Securities) and the US (Yahoo Finance) with six signals
  (technical, fundamental, quant, flows, news, relative strength), news summaries and translation through the app's model,
  five built-in quant models and models from GitHub at a pinned commit, paper trading with a 14-day rotation,
  reports in a vault, watchlist, MCP tools. Paper trading only; no orders are placed.
