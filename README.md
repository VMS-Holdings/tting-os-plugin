# tting-os-plugin

Plugins for [tting-os](https://github.com/VMS-Holdings/tting-os), the local-first AI work desktop app for Windows, macOS and Linux.

tting-os installs plugins **only** from this repository's GitHub releases, and only the versions listed in a
`registry.json` signed with the key in [`registry/public-key.txt`](./registry/public-key.txt). Plugins are tting-os-only;
they do not run in other apps.

## Seven languages or no release

Every plugin ships its UI text in all of these languages ([`languages.json`](./languages.json)):

`en` · `ja` · `zh-Hans` · `ko` · `es` · `fr` · `pt-BR`

The i18n gate checks every plugin on each pull request and again before each release. A plugin that misses a language,
a key, a placeholder or a plural form is not built, not tagged and not released, and it is delisted from the registry
until it is fixed. One open issue labelled `i18n-gate` lists what is missing.

## Where a plugin shows up in tting-os

- Menu: a plugin with `ui` and `menu` gets one item in the `Extensions` group of the app sidebar. `menu.section` does not
  choose where the item goes.
- Views: `contributes.views` draws in one of six slots — `tasks.view` (Task), `today.view` (Today), `people.view` (People),
  `note.view` (Note), `graph.view` (Graph), `trigger.view` (Automations).
- Settings: on the app's Plugins screen, in the plugin's detail.

`folders` is now part of tting-os (the Explorer tab). The app no longer installs it or turns it on.

## Layout

```text
languages.json            required languages (same list as the tting-os app)
plugins/<id>/             one plugin: plugin.json · locales/<lang>.json · bin/ · ui/ · skills/ · CHANGELOG.md · build.mjs (optional)
plugins/hello/            the minimal example (Rust); copy it to start a plugin
plugins/folders/          the folder view of the task screen; tting-os now has it built in (see below)
registry/public-key.txt   minisign public key of registry.json
scripts/                  checks, i18n gate, packaging, publishing, registry (Node 22, no dependencies)
.github/workflows/        verify · release · registry · secret-scan
```

`folders` is part of the app now: the Explorer tab of tting-os opens the same folder screen without any plugin. An app
that has it does not start the installed `folders` plugin, copies its folders into the app once and leaves the plugin's
file as it is. The source stays here as a complete example of a view, host calls and plugin storage, and older app
versions keep installing it from the existing release.

## Releases

| Tag | Assets |
|---|---|
| `<id>-v<x.y.z>` | `<id>-<ver>-<platform>.tar.gz` and `.sha256` for each platform in `plugin.json` (`windows-x64`, `macos-arm64`, `macos-x64`, `linux-x64`, `linux-arm64`, or `any`) |
| `registry-v<n>` | `registry.json` and `registry.json.minisig` |

Releases are never marked Latest. Bump `version` in `plugin.json` to release a plugin; merging to `main` does the rest.

## Commands

```bash
npm test                         # script tests
npm run check                    # manifest checks and i18n gate for every plugin
npm run gate -- <id>             # i18n gate for one plugin
npm run package -- hello --platform macos-arm64   # plugins with build.mjs need their toolchain (hello: Rust)
npm run registry:dry-run         # needs gh signed in; writes dist/registry/registry.json without publishing
```

## Secrets

No credential belongs in this repository or in any plugin. Plugin secrets are declared as `"type": "secret"` settings;
tting-os stores the value in the OS credential store and hands it to the plugin at run time. See [SECURITY.md](./SECURITY.md).

The design of the plugin system is maintained in the VMS-Holdings internal workspace.
