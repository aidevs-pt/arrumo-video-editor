# Releasing Arrumo

Arrumo has two channels. **Stable** is what the download page offers and what installed copies update to. **Beta** is for people who chose to test early: a beta build only ever updates to newer betas.

- `main` is the beta line. Every pull request targets `main`.
- A **beta** is cut from `main` and published as a GitHub pre-release.
- A **stable** release is a beta that proved itself: the same code plus a version number, on a `release/X.Y` branch created at that beta's tag.
- A **hot-fix** is a stable release from the current `release/X.Y` branch, for a fix that can't wait for the next cycle.

## Version numbers

Versions are always plain `x.y.z`, and the minor number is the cycle:

| Release | Example | Rule |
| --- | --- | --- |
| Betas of a cycle | `0.2.0`, `0.2.1`, `0.2.2` | The next patch, from `main` |
| The stable made from them | `0.2.3` | The next free patch of the cycle, on `release/0.2` |
| Hot-fixes of that stable | `0.2.4` | The next patch on `release/0.2` |
| The next cycle's betas | `0.3.0`, … | The next minor, once the cycle has a stable release |

The workflow works the version out (`scripts/release-plan.mjs`) and refuses one that isn't higher than every release of its line. A cycle can have one beta or forty, and a release candidate is just a late beta. Only the newest release branch gets hot-fixes.

## The Release workflow

Releases are built by the **Release** workflow (`.github/workflows/release.yml`). Run it by hand from the repository's Actions tab, always from `main`: the `release` environment only deploys from `main`, so its secrets never reach another branch. The scripts it runs also come from `main`, even when the code being released is a release branch. It:

1. works out the version, sets it with `scripts/set-version.mjs`, writes the changelog, commits `chore(release): vX.Y.Z` to `main` (beta) or `release/X.Y` (stable) as the person who ran it, tags `vX.Y.Z` and drafts a GitHub release;
2. builds Linux (`.deb`, `.rpm`, AppImage), Windows (NSIS and MSI) and macOS (universal `.dmg`) on GitHub's runners, signing Windows and macOS when their credentials are set (see [Unsigned builds](#unsigned-builds)). The macOS job gives the disk image a Retina background drawn from sources in `src-tauri/dmg`;
3. bundles the default plugins at the versions `plugins.lock.json` names, from their published registry releases, after checking each ZIP's digest against `plugin-registry/catalog.json`;
4. uploads the installers, the signed updater packages and `latest.json`, then publishes the release.

### Release a beta

Run the workflow with **channel** `beta` and nothing else. It publishes a pre-release named "Arrumo X.Y.Z (preview)" that is never marked as the latest release, then copies its `latest.json` to `app/latest.json` on the `channel-beta` branch, which is where beta copies look for updates.

Afterwards, check that the [latest release](https://github.com/aidevs-pt/arrumo-video-editor/releases/latest) and the download page on aidevs.pt still show the previous stable version. The workflow fails if the latest release moved.

### Promote a beta to stable

Run the workflow with **channel** `stable` and **promote** set to the beta's version, such as `0.2.2`. It creates `release/0.2` at that tag, commits only the version and the changelog there, and publishes a full release marked as latest. Its notes are those of every beta of the cycle it contains, joined; its changelog section is one line saying so, and the update dialog lists the previews under it.

Normally the newest beta is promoted. When the newest is bad, promote an earlier one: the stable still takes the next free number, and the next cycle's first beta lists everything since the promoted beta.

Once it's out, the workflow copies the release's changelog section to `main` and moves the `stable` branch to the release. Before a stable release, run a real video through it with each agent; the automated checks don't replace that.

**Start the next cycle with a beta soon after**, so beta copies keep receiving updates.

### Release a hot-fix

1. Merge the fix to `main` first, with its note in `release-notes/next/` if it needs one.
2. Cherry-pick the squashed commit onto a branch from `release/X.Y` and open a pull request against `release/X.Y`. CI runs there as on `main`.
3. Run the workflow with **channel** `stable` and **hotfix** set to `release/X.Y`.
4. Release a beta from `main`, so beta copies get the fix too. A hot-fix isn't offered to them.

A hot-fix can't add a database migration or a plugin manifest schema: `release/X.Y` must keep exactly the first migrations of `main` (CI checks it), since a number that means two different things would corrupt data on the next upgrade. A fix that needs one waits for the next stable.

## How installed copies update

A stable copy reads `latest.json` from the latest release, checks its signature against the public key built into the app, and offers the update. A beta copy is the same code built with `ARRUMO_CHANNEL=beta` and packaged with `src-tauri/tauri.beta.conf.json`. It reads `app/latest.json` from the `channel-beta` branch instead, and reports crashes under the `beta` environment. Both use the same updater key.

### The beta is a separate app

A beta installs beside the stable app, so both can be used on one computer and neither opens the other's projects. What differs is listed in one place, `crates/workspaces/src/identity.rs`, and a test keeps the two packaging files in step with it:

| | Stable | Beta |
| --- | --- | --- |
| Name | Arrumo AI Video Editor | Arrumo AI Video Editor Beta |
| Identifier and data folders | `pt.aidevs.arrumo` | `pt.aidevs.arrumo.beta` |
| Programs | `arrumo-desktop`, `arrumo-workspaces`, `arrumo-ffmpeg`, `arrumo-ffprobe` | the same names ending in `-beta` |
| MCP server and installed skill | `arrumo` | `arrumo-beta` |
| Link scheme | `arrumo://` | `arrumo-beta://` |
| Icon | `src-tauri/icons` | `src-tauri/icons-beta` |

New code asks `identity()` for any of these names. A test fails when the identifier is written anywhere else.

Beta 0.2.0 was released before this and shares the stable app's identity. It reads `latest.json` at the top of the `channel-beta` branch. That copy cannot turn itself into the separate app, so the workflow writes each stable release's manifest there: a 0.2.0 beta copy updates to the next stable version, which is the same app, and follows stable from then on. Someone who wants to stay on betas installs the separate beta app.

## One-time setup

1. **Enable Actions** for `aidevs-pt/arrumo-video-editor` (Settings › Actions › General).
2. **Create the updater signing key on your own computer.** Keep the private key and its password in your password manager, and keep an offline backup. If they are lost, installed copies can never be updated again.

   ```sh
   pnpm tauri signer generate -w ~/.tauri/arrumo-updater.key
   ```

3. **Create the `release` environment** (Settings › Environments). Under **Deployment branches and tags**, allow only `main`, and keep the release secrets in this environment. Add yourself as a required reviewer if every release should wait for your approval.
4. **Add the variables** (Settings › Secrets and variables › Actions › Variables):
   - `RELEASE_ACTORS`: the GitHub accounts allowed to release, separated by commas (for example `IAntonioDev`).
   - `ARRUMO_UPDATER_PUBKEY`: the contents of `~/.tauri/arrumo-updater.key.pub`. The public key is not secret.
   - `SENTRY_ORG` and `SENTRY_PROJECT`: the Sentry organization and project slugs (`arrumo-video-editor`), for uploading debug files and source maps.
5. **Add the secrets**:

   | Secret | What it is |
   | --- | --- |
   | `TAURI_SIGNING_PRIVATE_KEY` | The contents of `~/.tauri/arrumo-updater.key` |
   | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Its password |
   | `ARRUMO_CRASH_DSN` | The Sentry project DSN |
   | `ARRUMO_USAGE_KEY` | The Aptabase app key |
   | `SENTRY_AUTH_TOKEN` | A Sentry organization token (Settings › Developer Settings › Organization Tokens). With it, each release uploads the app's debug files (dSYM, PDB) and the interface's source maps, so crash reports show file and line. Once the release is published, it is finalized in Sentry with its commits (linking commits needs Sentry's GitHub integration). Without it, nothing is uploaded and the source maps are still left out of the app. |
   | `ARRUMO_REPOS_TOKEN` | Only while the plugin and registry repositories are private: a fine-grained token with read access to them. Not needed once they are public. |
   | `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` | The Developer ID Application certificate (base64 `.p12`), its password and its identity name |
   | `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | For notarization; `APPLE_PASSWORD` is an app-specific password |
   | `RELEASE_DEPLOY_KEY` | The private half of a deploy key with write access (see below). Needed once the repository is public |
   | `AZURE_CLIENT_ID`, `AZURE_TENANT_ID` | The Azure app registration allowed to sign (Windows); it needs no client secret |

   Once the repository is public, the "Protect main" and "Protect release branches" rulesets only let you and one deploy key push to `main`, `release/*` and `stable`, and the release workflow pushes its version commits with that key. Create it on your computer with `ssh-keygen -t ed25519 -N "" -C "release" -f release-deploy-key`. Add `release-deploy-key.pub` under Settings › Deploy keys with **Allow write access**, save `release-deploy-key` as the `RELEASE_DEPLOY_KEY` secret of the `release` environment (Settings › Environments › release), not as a repository secret, then delete both files. The environment only deploys from `main`, so a workflow run from any other branch can't read the key and push past the ruleset. `arrumo-plugin-registry` needs its own key the same way, in its own `release` environment, for **Add plugin release**.

6. **Set up Windows signing** with [Azure Artifact Signing](https://learn.microsoft.com/azure/artifact-signing/), which is open to organisations in the EU. Without it the Windows build is unsigned, and SmartScreen warns on first install.
   1. In the Azure portal, create an **Artifact Signing account**. Note its region's endpoint: `https://neu.codesigning.azure.net` for North Europe, which DEVS AI uses (West Europe wasn't accepting new customers in November 2026). The endpoint must match the account's region, or signing fails with 403.
   2. In the account, complete **Identity validation** for DEVS.AI UNIPESSOAL LDA as a public organisation. Microsoft checks the company's official records; this can take a few days.
   3. Create a **Public Trust** certificate profile on the validated identity.
   4. In Microsoft Entra ID, create an **App registration**. Under **Certificates & secrets › Federated credentials**, add a **GitHub Actions** credential for your organisation and repository, with entity type **Environment** and environment `release`. If the form asks for the organisation and repository IDs, `gh api repos/<owner>/<repo> --jq '.owner.id, .id'` prints them. The release build signs in with a token GitHub issues for each run, so there is no client secret to store or rotate.
   5. On the Artifact Signing account (Access control), give that app the **Artifact Signing Certificate Profile Signer** role (called *Trusted Signing Certificate Profile Signer* on older pages).
   6. Add the variables `AZURE_ARTIFACT_SIGNING_ENDPOINT`, `AZURE_ARTIFACT_SIGNING_ACCOUNT` (the account name) and `AZURE_ARTIFACT_SIGNING_PROFILE` (the certificate profile name), and the two `AZURE_*` secrets above.

   The release build downloads Microsoft's Artifact Signing client for `signtool` (checked against its SHA-256) and signs with `scripts/windows-sign.ps1`, which asks GitHub for a fresh token for each file. Tauri runs it on the app executable and both installers, before it signs the update files, so updates install the signed build.

7. **Create the beta channel's branch** once: an empty branch named `channel-beta` holding a short `README.md` that says it carries the beta update manifest. The workflow adds and replaces `app/latest.json` there. Protect `release/*` like `main`, with the deploy key exempt, and let only the deploy key and maintainers create, move or delete `channel-beta` and `stable`.

## Before each release

- Publish a release of every default plugin that changed, in two clicks:
  1. In the plugin's repository, run **Actions › Release** with the new version. It packages the plugin with the Plugin SDK and publishes `<plugin>-<version>.zip` as a GitHub release.
  2. In `arrumo-plugin-registry`, run **Actions › Add plugin release** with the plugin and version. It downloads that exact ZIP, records its version, schema and SHA-256 in `catalog.json`, verifies it and commits.

  3. In this repository, run `node scripts/plugins-lock.mjs update <path to the registry's catalog.json>` and open a pull request with the changed `plugins.lock.json`.

  The editor build bundles the release of each default plugin that `plugins.lock.json` names. It stops if the registry doesn't carry that release, or if a ZIP differs from its locked digest or from the plugin's manifest at that tag. A release branch keeps the lock it was tested with, so a hot-fix bundles the same plugins as the release it fixes.

  Plugins have no beta channel: a release added to the registry is offered at once to every compatible copy through in-app plugin updates, stable ones included. Test a plugin release against the current stable app before adding it. Never add fields to `catalog.json`: installed copies refuse a catalog with fields they don't know.
- Run the local checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `pnpm build`.

## Changelog

Each release writes its notes from the [Conventional Commits](https://www.conventionalcommits.org/) since the newest release it contains (`scripts/release-notes.mjs`): `feat` commits under **New**, `fix` and `perf` under **Fixes**, in the words of the commit subject. Other types, such as `docs`, `ci` and `test`, are left out. The notes go at the top of `CHANGELOG.md` in the release commit, into the GitHub release, and into `latest.json`, so the update dialog shows them with a link to the release page. Write commit subjects for the people who use Arrumo.

A squash merge keeps only the pull request's title, so a pull request that bundles several changes lists them in its own file, `release-notes/next/<short-name>.md`, one Conventional Commit subject per line, such as `feat: Portrait cuts can join any number of parts of the source (#187)`. They're read the same way as commit subjects, and a line that repeats a commit subject is listed once. Nobody needs to know the next version to write one, and two pull requests never edit the same file.

Each version's heading in `CHANGELOG.md` is `## 0.1.24 (2026-12-08)`, or `## 0.2.1 (2026-12-20, preview)` for a beta. That mark is also how the workflow knows which versions were betas. Keep that form: before publishing, the workflow reads every section back (`scripts/update-history.mjs`) and adds them to `latest.json` as `history`, newest first (at most 60 versions or 64 KB). The update dialog then lists every version between the installed one and the new one, each with its own notes, and marks previews. `notes` stays the new version's notes alone, which is all that copies from before the history read. A heading in another form stops the release.

The release commit reads every file in `release-notes/next/`, writes them into the version's section of `CHANGELOG.md` and deletes them, so `CHANGELOG.md` stays the record of what each release contained. A hot-fix's note travels with its cherry-pick: the hot-fix consumes the copy on the release branch and the next beta consumes the one on `main`, so each audience sees the fix in the release that brings it.

`main`'s changelog holds every release in version order, betas and stable releases alike; a release branch holds the releases its code contains.

## Messages to everyone using Arrumo

To tell everyone something at their next launch, such as asking people on a broken version to update by hand, run **Actions › Announcements** with **add**. Give a new id (ids are never reused), the English text (Spanish and Portuguese are optional, and English is shown where a translation is missing), an optional `https://` link, and optionally the versions it applies to: from `from` up to, but not including, `before`. Run it again with **remove** and the id once the message no longer applies.

The workflow edits `announcements/announcements.json`, raises its serial and signs the whole file with the updater key. Only the accounts in `RELEASE_ACTORS` can run it. At launch, Arrumo downloads the list and its signature, verifies the exact bytes against the public key built into the app, refuses any list with a lower serial than one it has already seen, and shows at most one message per launch: the first that applies to its version and wasn't closed before. Closed messages stay closed on that computer. Builds without the updater key never show messages. Debug builds can read a local list from `ARRUMO_ANNOUNCEMENTS_URL` to try a message before publishing it.

## Unsigned builds

Missing signing credentials don't stop a release:

- **Windows** without the Azure Artifact Signing variables builds unsigned installers. SmartScreen asks people to choose **More info › Run anyway**.
- **macOS** without `APPLE_CERTIFICATE` gets an ad-hoc signature and no notarization. macOS asks people to allow the app once in **System Settings › Privacy & Security › Open Anyway**.

When either platform is unsigned, the release notes start with these steps (`scripts/unsigned-notes.mjs`). Updates are verified with the updater key either way, so copies installed from an unsigned build update normally to the next signed one. Once the certificates arrive, add the secrets and publish the next version; earlier releases don't need re-signing.

## When the generation check fails

Before anything is tagged or built, the release runs whole generations with the stand-in agent on the code it is about to release (the `generation` job, the same tests as CI; see [testing](testing.md)). When it fails, the release stops there: no version commit, tag or draft exists. Fix the cause on `main` (or on the release branch for a hot-fix) and run the release again. If the branch gets a new commit while the check runs, the release also stops, and running it again checks the new code. A resumed release skips the check, because its tag was checked when the release started. A hot-fix of a release branch older than these tests runs none.

## When the packaged check fails

Once every platform is built, and before anything is published, the release makes a short video through each package's own programs on Linux, macOS and Windows, with every agent's stand-in (the `packaged` job; see [testing](testing.md)). The approval to publish is asked for after it passes. When it fails, the draft stays a draft and nobody can install it:

- **The package is at fault** (a missing program, a wrong path, a plugin that can't start its agent): fix the cause on `main` and release a new version. The failed draft and its tag can be deleted.
- **The check is at fault** (its script, a stand-in, the workflow): fix it on `main`, then run **Actions › Release** again with **Resume** set to the draft's version and **Platforms** set to **linux**. A resumed release always builds a platform; Linux is the quickest, and its new files replace the ones in the draft. A first run takes the script and the mock agent from the release's own tag, so they match the package; a resumed run takes them from `main`, so the fix applies. The stand-ins come from the plugin versions the release bundles, or from the plugins' `main` when those versions have none.

A hot-fix of a release branch older than this check runs none, and says so. The packages are kept with the run for three days: a failed check can be run again from the run's page within that time, and after it only a resumed release can.

## When a platform fails to build

The other platforms still upload to the draft, and nothing is published. Fix the cause on `main`, then run **Actions › Release** again with **Resume** set to the draft's version, such as `0.1.0`, and **Platforms** set to the one that failed. It rebuilds only that platform from the existing tag, keeps the draft's notes and channel, adds its files to the update manifest and publishes once every platform is in it. The workflow comes from `main`, so a fix to the workflow applies; a fix to the app's code needs a new version instead.

## CI

Rust and Desktop run on pull requests and on `main` and `release/*`, not on pull request branches or tags. Each starts with a gate that skips the build when only documentation changed, or when a pull request already verified the exact code `main` now has (a squash merge of an up-to-date pull request). The checks still report, so required checks pass. A newer commit on the same pull request or on `main` cancels the run still in progress, so merging several pull requests at once builds only the last. Run either workflow by hand to force a full build.

## When a release breaks

Publish a fixed release as usual: a hot-fix for stable, a new beta for beta. Arrumo marks each launch before anything else runs, and removes the mark once the interface has stayed up for 30 seconds, or on a normal quit after the interface appeared. If a launch fails before then, the next one checks its own channel for an update before opening any data, and installs it without asking (waiting up to 90 seconds), so a release that crashes on start can still be replaced.

To stop the beta channel altogether, stop releasing betas: stable copies never read it. To move beta testers back, release a beta whose notes ask them to install the stable build, or send an announcement limited to the beta's versions.

Crash reports follow the creator's saved choice from the first moment, even when the data can't be opened. They never include native crash dumps or breadcrumbs.

Builds made without `ARRUMO_UPDATER_PUBKEY` (contributor builds), or with `ARRUMO_STORE_BUILD` set (store builds), never check for updates. Builds without `ARRUMO_CRASH_DSN` or `ARRUMO_USAGE_KEY` send nothing.
