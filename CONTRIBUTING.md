# Contributing

Thank you for helping improve Arrumo AI Video Editor, the desktop app. Bug reports, fixes, translations, documentation and
ideas are all welcome. You can write in English, Spanish or Portuguese.

## Before you start

- **Found a security problem?** Don't open an issue. Follow [SECURITY.md](SECURITY.md).
- **Questions and ideas** go to [Discussions](https://github.com/aidevs-pt/arrumo-video-editor/discussions). **Bugs** go to this repository's
  issues, one per problem.
- **For anything larger than a small fix,** open an issue first so we can agree on the approach
  before you spend time on it.
- Everyone taking part follows our [Code of Conduct](CODE_OF_CONDUCT.md).

## Develop

Install the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), Node, the
pnpm version in `package.json`, and FFmpeg with ffprobe on your PATH. Clone this repository next to
[`arrumo-plugin-registry`](https://github.com/aidevs-pt/arrumo-plugin-registry) and the
default plugins under `plugins/<id>`, or set `ARRUMO_CORE_ONLY=1` to build without them.

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Run the same checks as CI before opening a pull request:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
pnpm build
```

## Guidelines

- **Business rules live in `crates/workspaces`**, behind the application API shared by the
  desktop UI, the CLI, MCP and A2A. A new feature should work through all of them, with a test.
- **Provider-specific behaviour belongs in a plugin**, not in the editor. The editor implements
  the generic Plugin SDK contracts.
- **Database changes are new SQLite migrations**; never edit a migration that has shipped.
- **Interface text is translated** in `locales/en.json`, `es.json` and `pt.json`. Spanish uses
  "tú" and "complementos"; European Portuguese uses "tu".
- **Small, focused commits** with [Conventional Commits](https://www.conventionalcommits.org/)
  messages, such as `fix(render): keep the last frame when a clip ends early`.
- **Tests for behaviour changes.** Bug fixes include a test that fails without the fix.
- **Tauri's npm packages and crates move together.** `tauri build` refuses to package the app when
  `@tauri-apps/api` and `tauri`, or a plugin's package and its crate, differ in minor version. An
  update changes both in one pull request; `pnpm test` fails otherwise.
- **Never commit credentials, footage, exports or machine-specific settings.**

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Make your change, with tests and documentation.
3. Open a pull request and fill in the template. CI must pass.
4. The first time you contribute, a bot asks you to sign the
   [Contributor License Agreement](CLA.md) by replying with a comment. You sign it once per
   repository.
5. A maintainer reviews the change. We squash-merge, so the pull request title becomes the commit
   message, and a `feat`, `fix` or `perf` title becomes a line in the release notes.

A pull request that bundles several changes worth telling people about can list them in its own
file, `release-notes/next/<short-name>.md`: one Conventional Commit subject per line, such as
`feat: Portrait cuts can join any number of parts of the source (#187)`. The next release adds them
to the notes and removes the file.

`main` is where every change lands, and it is released first as a beta. A stable release is a beta
that proved itself, kept on a `release/X.Y` branch. Pull requests target `main`; only a maintainer's
cherry-pick of an urgent fix targets a release branch. [Releasing](docs/releasing.md) has the details.

## Labels

Maintainers label issues and pull requests so you can find work and see where things stand:

- **Kind:** `bug`, `enhancement`, `documentation`, `refactor`, `tests`, `ci`, `security`,
  `performance`, and `breaking change` for changes to a public contract. `dependencies` marks
  automated dependency updates.
- **Platform:** `platform: windows`, `platform: macos` or `platform: linux` when only one system is
  affected.
- **Area:** `area: generation`, `area: agents`, `area: interface`, `area: media`, `area: plugins`,
  `area: crash reports`, `area: installers` and `area: release`, matching the parts of the app.
- **Status:** `status: stacked` builds on another open pull request, so merge that one first;
  `status: blocked` waits on something outside it; `status: needs maintainer` needs an action only
  a maintainer can take.
- **Getting started:** `good first issue` and `help wanted` mark work that is ready to pick up.

You don't need to label your own pull request. If you think a label applies, say so in the
description.

## License

This project is licensed under the [GNU Affero General Public License v3.0](LICENSE) and owned by DEVS.AI UNIPESSOAL LDA. The [CLA](CLA.md) lets DEVS AI distribute your contribution under this
license and under other terms in the future; you keep the copyright to your work.
