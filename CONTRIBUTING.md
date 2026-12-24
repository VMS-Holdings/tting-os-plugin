# Contributing a plugin

1. Copy `plugins/hello` to `plugins/<id>` and set `id`, `server.bin` and `platforms` in `plugin.json`.
   The folder name must equal `id` (`^[a-z][a-z0-9_]{1,40}$`). `hello` is written in Rust: rename the package in
   `Cargo.toml` and the file name in `build.mjs`, or replace both with your own language's build.
2. Every text a person reads is a `$t:<key>` reference: `name`, `description`, `menu.label`, each setting's `label`,
   `description` and `optionLabels`. Put the text in `locales/<lang>.json` for all seven languages.
   Messages use ICU MessageFormat, for example `{count, plural, one {# file} other {# files}}`.
   Japanese, Chinese and Korean need only `other`; Spanish, French and Portuguese need `one` and `other`
   (`many` is recommended and reported as a warning).
3. Brand names that stay the same in every language go in `locales/_untranslated.json` as a list of keys.
4. A UI (`ui/`) renders all text from the locale files it receives in the `init` message. Static HTML text fails the gate.
   A plugin with `ui` and `menu` gets one item in the `Extensions` group of the app sidebar, labelled `menu.label`.
   `menu.section` must be a string (`"tools"`), but it does not choose where the item goes.
5. If the plugin compiles, add `build.mjs`. It is called as `node build.mjs --platform <platform> --out <dir>` and must
   write `bin/` into `<dir>`. Without it, the plugin's own `bin/` is bundled and `platforms` should be `["any"]`.
6. Declare what the plugin touches in `permissions` (`network` hosts, `filesystem`, `run` executables) and other plugins
   or MCP servers it needs in `requires`. Never add OAuth client secrets: third-party MCP connections are made by tting-task-manager.
7. Keep the plugin's data in its own SQLite file, whose path is in `TTING_TASK_MANAGER_PLUGIN_DB` (also `host.db_path`).
   Put schema changes in `migrations/NNNN_<name>.sql` (numbered 1, 2, 3 …, add-only): the app applies them to that
   file only, in one transaction, and records the number in `PRAGMA user_version`. App data comes only through `host.*`.
   The plugin runs in an OS sandbox: it can read its bundle, read and write its data folder (`TTING_TASK_MANAGER_PLUGIN_DATA`,
   temporary files go in its `tmp/`) and the vaults its `filesystem` permission names, and reach the network only when
   `permissions.network` is not empty. It cannot start programs itself; `host.run` runs the `permissions.run` ones
   outside the sandbox.
8. A plugin can draw a view in a slot of an app screen with `contributes.views`
   (`{ "slot", "id", "label": "$t:…", "icon", "entry": "ui/…", "order", "replaces"? }`; `entry` lives in the UI folder).
   The app has six slots:

   | Slot | Screen |
   |---|---|
   | `tasks.view` | Task |
   | `today.view` | Today |
   | `people.view` | People |
   | `note.view` | Note |
   | `graph.view` | Graph |
   | `trigger.view` | Automations |

   App data the plugin reads or changes is declared in `permissions.app`, with an optional `permissions.reasons` entry
   per scope:

   - scopes: `tasks:read`, `tasks:write`, `today:read`, `runs:read`, `chat:read`, `chat:write`, `notes:read`,
     `notes:write`, `memory:read`, `memory:write`, `people:read`, `people:write`, `models:read`, `automations:read`,
     `automations:write`
   - person-only actions: `app.finish`, `app.delete`, `runs.start`, `outputs.release`, `chat.send`, `note.purge`,
     `note.empty_trash`, `schedules.save`, `jobs.save`, `jobs.run_now`, `runs.start_many`, `settings.set_loop`

   The server calls the app with `host.call { method, args }`, the view with a `host` message; person-only actions pass
   only from the view. The app's own screens fill the same six slots: see
   [`apps/src/plugins/window/plugin.json`](https://github.com/VMS-Holdings/tting-task-manager/blob/main/apps/src/plugins/window/plugin.json)
   in the tting-task-manager repository.
9. Give the plugin its page in the app: `about/about.json` lists `screens`, `good`, `steps` and `flow`, with every text as
   `$t:<key>` from `about/<lang>.json`. Sample data must be made up: no real company, person or article. See
   "The plugin's page" in the [README](./README.md) for the commands.
10. Bump `version` and write what changed for the person using the plugin under `## <version>` in `CHANGELOG.md`. The app
    shows that text before the person updates. Then run `npm run check` and `npm test`.

Bundles may contain only `plugin.json`, `bin/`, `ui/`, `skills/`, `locales/`, `scripts/`, `migrations/` and license files.
Key files and `.env` files are rejected.
