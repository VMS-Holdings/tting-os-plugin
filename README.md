# tting-task-manager-plugin

Plugins for [tting-task-manager](https://github.com/VMS-Holdings/tting-task-manager), the local-first AI work desktop app for Windows, macOS and Linux.

tting-task-manager installs plugins **only** from this repository's GitHub releases, and only the versions listed in a
`registry.json` signed with the key in [`registry/public-key.txt`](./registry/public-key.txt). Plugins are tting-task-manager-only;
they do not run in other apps.

## Seven languages or no release

Every plugin ships its UI text in all of these languages ([`languages.json`](./languages.json)):

`en` · `ja` · `zh-Hans` · `ko` · `es` · `fr` · `pt-BR`

The i18n gate checks every plugin on each pull request and again before each release. A plugin that misses a language,
a key, a placeholder or a plural form is not built, not tagged and not released, and it is delisted from the registry
until it is fixed. One open issue labelled `i18n-gate` lists what is missing.

## Where a plugin shows up in tting-task-manager

- Menu: a plugin with `ui` and `menu` gets one item in the `Extensions` group of the app sidebar. `menu.section` does not
  choose where the item goes. `"menu.header": "own"` leaves out the app's title bar above the screen, for a plugin that
  draws its own header and side menu (`"app"` is the default).
- Views: `contributes.views` draws in one of six slots — `tasks.view` (Task), `today.view` (Today), `people.view` (People),
  `note.view` (Note), `graph.view` (Graph), `trigger.view` (Automations).
- Settings: on the app's Plugins screen, in the plugin's detail.

## Layout

```text
languages.json            required languages (same list as the tting-task-manager app)
plugins/<id>/             one plugin: plugin.json · locales/<lang>.json · bin/ · ui/ · skills/ · CHANGELOG.md · build.mjs (optional)
plugins/<id>/about/       the plugin's page in the app: about.json (what it shows) and <lang>.json (its texts)
plugins/hello/            the minimal example (Rust); copy it to start a plugin
registry/public-key.txt   minisign public key of registry.json
scripts/                  checks, i18n gate, packaging, publishing, registry (Node 22, no dependencies)
.github/workflows/        verify · release · registry · secret-scan
```

## Releases

| Tag | Assets |
|---|---|
| `<id>-v<x.y.z>` | `<id>-<ver>-<platform>.tar.gz` and `.sha256` for each platform in `plugin.json` (`windows-x64`, `macos-arm64`, `macos-x64`, `linux-x64`, `linux-arm64`, or `any`) |
| `<id>-about-v<n>` | `<id>-about-<lang>.tar.gz` for each language: the texts and pictures of the plugin's page |
| `registry-v<n>` | `registry.json` and `registry.json.minisig` |

Only the signed registry release is marked Latest, because the app finds it that way. Plugin releases are not. Bump `version` in `plugin.json` to release a plugin; merging to `main` does the rest.

The text under `## <version>` in `CHANGELOG.md` becomes the notes of that GitHub release and travels inside `registry.json`,
where the app shows it on the plugin's page. `npm run check` fails when the version in `plugin.json` has no such text.

`registry.json` carries this repository's name on GitHub (`repo` and every bundle URL). An app takes a registry and its
bundles only when that name is the one in its `plugins.repo` setting.

## The plugin's page

The app shows a page for each plugin: its screens, what it is good for, how to use it (kept as **Onboarding** once it is
installed) and how it works. The pictures are the released plugin itself, run on made-up sample data in all seven languages,
light and dark.

```bash
export TTM_APP=../tting-task-manager/apps        # a checkout of the app, for its color tokens and Playwright; needs cwebp and claude
node scripts/about/make.mjs <id>                 # --lang ko,en for some languages, --keep to reuse the sample data
node scripts/about/publish.mjs <id>              # releases <id>-about-v<n> and signs a new registry
```

`scripts/about/<id>.mjs` fills the plugin with `scripts/about/samples/<lang>.json` and takes the pictures `about.json` names.
A page can change without a new version of the plugin.

## Commands

```bash
npm test                         # script tests
npm run check                    # manifest checks and i18n gate for every plugin
npm run gate -- <id>             # i18n gate for one plugin
npm run package -- hello --platform macos-arm64   # plugins with build.mjs need their toolchain (hello: Rust)
npm run registry:dry-run         # needs gh signed in; writes dist/registry/registry.json without publishing
```

## Secrets

No credential belongs in this repository or in any plugin. Plugin secrets are declared as `"type": "secret"` settings, or
handed to the app with `host.set_secret` when the plugin's own screen asks for them; tting-task-manager stores the value and
hands it to the plugin at run time through `host.secret`. See [SECURITY.md](./SECURITY.md).

The design of the plugin system is maintained in the VMS-Holdings internal workspace.
