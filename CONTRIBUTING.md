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
7. Run `npm run check` and `npm test`, add an entry to `CHANGELOG.md`, bump `version`.

Bundles may contain only `plugin.json`, `bin/`, `ui/`, `skills/`, `locales/`, `scripts/` and license files.
Key files and `.env` files are rejected.
