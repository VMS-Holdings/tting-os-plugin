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
5. If the plugin compiles, add `build.mjs`. It is called as `node build.mjs --platform <platform> --out <dir>` and must
   write `bin/` into `<dir>`. Without it, the plugin's own `bin/` is bundled and `platforms` should be `["any"]`.
6. Declare what the plugin touches in `permissions` (`network` hosts, `filesystem`, `run` executables) and other plugins
   or MCP servers it needs in `requires`. Never add OAuth client secrets: third-party MCP connections are made by tting-os.
7. Keep the plugin's data in its own SQLite file, whose path is in `TTING_OS_PLUGIN_DB` (also `host.db_path`).
   Put schema changes in `migrations/NNNN_<name>.sql` (numbered 1, 2, 3 …, add-only): the app applies them to that
   file only, in one transaction, and records the number in `PRAGMA user_version`. App data comes only through `host.*`.
   The plugin runs in an OS sandbox: it can read its bundle, read and write its data folder (`TTING_OS_PLUGIN_DATA`,
   temporary files go in its `tmp/`) and the vaults its `filesystem` permission names, and reach the network only when
   `permissions.network` is not empty. It cannot start programs itself; `host.run` runs the `permissions.run` ones
   outside the sandbox.
8. A plugin can draw a view in a slot of the app screen with `contributes.views`
   (`{ "slot": "tasks.view", "id", "label": "$t:…", "icon", "entry": "ui/…", "order", "replaces"? }`; `entry` lives in the
   UI folder). App data it reads or changes is declared in `permissions.app` (`tasks:read`, `tasks:write`, `runs:read`,
   `chat:read`, `notes:read`, `notes:write`, `memory:read`, and the person-only actions `app.finish`, `app.delete`,
   `runs.start`, `outputs.release`), with an optional `permissions.reasons` entry per scope. The server calls the app
   with `host.call { method, args }`, the view with a `host` message; person-only actions pass only from the view.
   `plugins/folders` is a complete example.
9. Run `npm run check` and `npm test`, add an entry to `CHANGELOG.md`, bump `version`.

Bundles may contain only `plugin.json`, `bin/`, `ui/`, `skills/`, `locales/`, `scripts/`, `migrations/` and license files.
Key files and `.env` files are rejected.
