<p align="center">
  <img src="public/arrumo-icon.svg" width="96" height="96" alt="">
</p>

<h1 align="center">Arrumo AI Video Editor</h1>

<p align="center"><b>Describe the video. An AI agent writes, designs, voices and cuts it in your brand. You approve every step.</b></p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-2337B4"></a>
  <img alt="Windows, macOS and Linux" src="https://img.shields.io/badge/platforms-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-111">
  <img alt="Built with Tauri and Next.js" src="https://img.shields.io/badge/built%20with-Tauri%20%2B%20Next.js-111">
  <a href="https://www.aidevs.pt/tools/arrumo/docs"><img alt="Docs in English, Spanish and Portuguese" src="https://img.shields.io/badge/docs-EN%20%C2%B7%20ES%20%C2%B7%20PT-2337B4"></a>
</p>

<p align="center">
  <a href="https://www.aidevs.pt/tools/arrumo"><b>Download</b></a> ·
  <a href="https://www.aidevs.pt/tools/arrumo/docs/user/tutorials/website-to-video">Tutorial</a> ·
  <a href="https://www.aidevs.pt/tools/arrumo/docs">Documentation</a> ·
  <a href="https://www.aidevs.pt/tools/arrumo/docs/developer">Developers</a> ·
  <a href="https://github.com/aidevs-pt/arrumo-plugin-registry">Plugins</a>
</p>

<p align="center">
  <a href="https://www.producthunt.com/products/arrumo-ai-video-editor?utm_source=badge-follow&utm_medium=badge&utm_source=badge-arrumo&#0045;ai&#0045;video&#0045;editor" target="_blank"><img src="https://api.producthunt.com/widgets/embed-image/v1/follow.svg?product_id=1389483&theme=dark" alt="Arrumo&#0032;AI&#0032;Video&#0032;Editor - An&#0032;AI&#0032;agent&#0032;edits&#0032;your&#0032;videos&#0046;&#0032;You&#0032;approve&#0032;every&#0032;step | Product Hunt" style="width: 250px; height: 54px;" width="250" height="54" /></a>
</p>

[![Stop starting over: the AI video editor that takes notes. A video made entirely in Arrumo](docs/assets/arrumo-in-42-seconds.gif)](https://youtu.be/_rHNcW_wdwc)

<p align="center"><sub>Every video on our channel is made entirely in Arrumo: the agent wrote the script, designed the animations, voiced and cut it, and wrote the titles and tags. People only reviewed and approved each step.</sub></p>

## Why Arrumo

Most AI video tools give you a clip and hope you like it. Arrumo works like an editor on your team: it drafts each stage of the video, shows you the work, and waits for your decision before it moves on.

- **Your agent, on your plan.** [Claude Code](https://github.com/aidevs-pt/arrumo-plugin-claude-code) or [Codex](https://github.com/aidevs-pt/arrumo-plugin-codex) does the creative work, signed in on your own computer.
- **Your brand, learned once.** Point it at your website: it drafts your context, colors, fonts and logos, and every video follows them.
- **Review every stage.** Approve, ask for changes or reject the script, the animations, each preview, and every title, description and thumbnail, part by part. Or turn on Autopilot.
- **Real deliverables.** Full-quality files for each format (landscape, portrait cuts), subtitles, titles, descriptions, tags and thumbnails, checked against your rules, scheduled on a calendar and exported as one ZIP.
- **Bring your providers.** [ElevenLabs](https://github.com/aidevs-pt/arrumo-plugin-elevenlabs) for voices, music and dubbing, [OpenAI](https://github.com/aidevs-pt/arrumo-plugin-openai) and [Gemini](https://github.com/aidevs-pt/arrumo-plugin-gemini) for images, [Higgsfield](https://github.com/aidevs-pt/arrumo-plugin-higgsfield) for video clips, [Auto-Dubbing](https://github.com/aidevs-pt/arrumo-plugin-auto-dubbing) for other languages, and [Canvas layers](https://github.com/aidevs-pt/arrumo-plugin-canvas) for 3D, charts and effects in animations. Every provider is a plugin.
- **Local and private.** Your footage, assets and keys stay on your computer. Anonymous usage counts and crash reports can be turned off in Settings.

<p align="center">
  <img src="docs/assets/review.webp" alt="Reviewing a script in Arrumo: each section approved or sent back to the agent with a note">
</p>

## How it works

| | Stage | What you review |
| --- | --- | --- |
| 1 | **Script** | A voice-over script from your brief, your footage and your brand context |
| 2 | **Assets and animations** | Title cards, lower thirds and transitions in your colors and fonts, plus generated images, clips and music |
| 3 | **Video previews** | A cut of every format with the voice and captions in place |
| 4 | **Supplemental outputs** | Titles, descriptions, tags and thumbnails for each platform |
| 5 | **Final render** | Full-quality files with subtitle files alongside |
| 6 | **Verify delivery** | Every format checked against your output rules, ready to schedule and export |

<p align="center">
  <img src="docs/assets/run-delivered.webp" alt="A finished generation in Arrumo, with every stage delivered">
</p>

## Get started

1. [Download Arrumo](https://www.aidevs.pt/tools/arrumo) for Windows, macOS or Linux. It updates itself and asks before installing a new version.
2. Install and sign in to [Claude Code](https://code.claude.com/docs/en/setup) or [Codex](https://learn.chatgpt.com/docs/codex/cli).
3. Follow the [tutorial](https://www.aidevs.pt/tools/arrumo/docs/user/tutorials/website-to-video): from your website to a finished video, one screen at a time ([Español](https://www.aidevs.pt/es/tools/arrumo/docs/user/tutorials/website-to-video) · [Português](https://www.aidevs.pt/pt/tools/arrumo/docs/user/tutorials/website-to-video)).

### Beta versions

New features are released first as beta versions, and become the stable version once they have proved themselves. To try them early, download the newest release marked **Pre-release** on the [releases page](https://github.com/aidevs-pt/arrumo-video-editor/releases). **Settings › About** shows a "Beta" badge on a beta copy.

- A beta copy updates itself to newer betas only. The stable version on the download page is never replaced by a beta.
- **Beta 0.2.0 installs over the stable app** and opens the same projects. It changes nothing in your data.
- **From the next beta on, the beta is a separate app**, Arrumo AI Video Editor Beta, with its own icon and its own projects, so you can keep both. A 0.2.0 copy doesn't become that app by itself: install the next beta from the releases page. Your 0.2.0 copy updates to the stable version when 0.2 becomes stable.
- Found a problem in a beta? [Open an issue](https://github.com/aidevs-pt/arrumo-video-editor/issues/new/choose) and mention the version.

## Drive it from your agent

Everything in the app is part of one application API, available to the desktop UI, a command line, **MCP** and **A2A**, with the same rules and approvals. The installed app includes the `arrumo-workspaces` program.

The easiest way to connect an agent is the guide in the app, **Settings › Agent › Connect your agent**. It sets up Claude Code or Codex in one click: it installs the skill and adds the MCP server. For any other MCP client, it shows this computer's exact program path, a prompt you can paste into your agent, and this configuration with the path filled in:

```json
{
  "mcpServers": {
    "arrumo": {
      "command": "arrumo-workspaces",
      "args": ["mcp"]
    }
  }
}
```

If you'd rather write it by hand, the program is in these places by default:

| System | Program |
| --- | --- |
| Linux (deb or rpm) | `/usr/bin/arrumo-workspaces`, already on the PATH |
| macOS | `/Applications/Arrumo AI Video Editor.app/Contents/MacOS/arrumo-workspaces` |
| Windows, setup `.exe` | `C:\Users\<YOUR_USER>\AppData\Local\Arrumo AI Video Editor\arrumo-workspaces.exe` |
| Windows, `.msi` | `C:\Program Files\Arrumo AI Video Editor\arrumo-workspaces.exe` |

On macOS and Windows, put the full path in `command`. In JSON, double each backslash of a Windows path. If you installed Arrumo in another folder, the guide in the app shows the right path. The program works on the app's own database, and opens Arrumo when your agent queues or reviews a video.

Agents can then create workspaces, start videos and review drafts. [`skills/arrumo/SKILL.md`](skills/arrumo/SKILL.md) is the editing workflow and review checklist. Claude Code can also install it as a plugin:

```text
/plugin marketplace add aidevs-pt/arrumo-video-editor
/plugin install arrumo@arrumo
```

The plugin comes from the newest stable release of Arrumo, so its skill matches the app on the download page.

See [Connect to Arrumo](https://www.aidevs.pt/tools/arrumo/docs/developer/connect) for the CLI, MCP and A2A, and the [reference](https://www.aidevs.pt/tools/arrumo/docs/developer/reference) for every command, tool and operation.

## Extend it

Agents and media providers are plugins built with the [Plugin SDK](https://github.com/aidevs-pt/arrumo-plugin-sdk): a manifest, declarative HTTP adapters, optional isolated backend code and settings panels, translated into English, Spanish and Portuguese. The [plugin registry](https://github.com/aidevs-pt/arrumo-plugin-registry) lists the official plugins and their digest-checked releases. Start with [your first plugin](https://www.aidevs.pt/tools/arrumo/docs/developer/first-plugin).

## Documentation

| | English | Español | Português |
| --- | --- | --- | --- |
| Tutorial | [Read](https://www.aidevs.pt/tools/arrumo/docs/user/tutorials/website-to-video) | [Leer](https://www.aidevs.pt/es/tools/arrumo/docs/user/tutorials/website-to-video) | [Ler](https://www.aidevs.pt/pt/tools/arrumo/docs/user/tutorials/website-to-video) |
| Use Arrumo | [Read](https://www.aidevs.pt/tools/arrumo/docs/user) | [Leer](https://www.aidevs.pt/es/tools/arrumo/docs/user) | [Ler](https://www.aidevs.pt/pt/tools/arrumo/docs/user) |
| Build on Arrumo | [Read](https://www.aidevs.pt/tools/arrumo/docs/developer) | [Leer](https://www.aidevs.pt/es/tools/arrumo/docs/developer) | [Ler](https://www.aidevs.pt/pt/tools/arrumo/docs/developer) |
| Official plugins | [Read](https://www.aidevs.pt/tools/arrumo/docs/plugins) | [Leer](https://www.aidevs.pt/es/tools/arrumo/docs/plugins) | [Ler](https://www.aidevs.pt/pt/tools/arrumo/docs/plugins) |

The docs source lives in [arrumo-docs](https://github.com/aidevs-pt/arrumo-docs). For AI agents, every page is also available as Markdown, indexed in [`llms.txt`](https://www.aidevs.pt/tools/arrumo/llms.txt).

## More videos made with Arrumo

| | |
| --- | --- |
| [![Meet Arrumo](https://img.youtube.com/vi/0O-GpZJCyO8/mqdefault.jpg)](https://youtu.be/0O-GpZJCyO8)<br>Meet Arrumo | [![Arrumo + Higgsfield plugin](https://img.youtube.com/vi/BsdBhUCV3po/mqdefault.jpg)](https://youtu.be/BsdBhUCV3po)<br>Arrumo + Higgsfield plugin |
| [![From brief to finished video](https://img.youtube.com/vi/l4gjf3jTlhU/mqdefault.jpg)](https://youtu.be/l4gjf3jTlhU)<br>From brief to finished video | [![Your brand in Arrumo](https://img.youtube.com/vi/8mWCSljp_cg/mqdefault.jpg)](https://youtu.be/8mWCSljp_cg)<br>Your brand in Arrumo |

## Develop

Install the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), Node, the pnpm version in `package.json`, and FFmpeg with ffprobe on your PATH. Installers bring their own FFmpeg, from [aidevs-pt/ffmpeg-builds](https://github.com/aidevs-pt/ffmpeg-builds); development builds use yours.

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Run the backend tests with `cargo test --locked`. In the Arrumo workspace layout, the build loads the default plugins from the sibling `plugin-registry` and `plugins/<id>` checkouts; set `ARRUMO_CORE_ONLY=1` to build without them. See [Build and run the editor](https://www.aidevs.pt/tools/arrumo/docs/developer/reference/build) for release builds, telemetry and update keys, and [`docs/releasing.md`](docs/releasing.md) for publishing a release.

The code follows domain boundaries: `crates/workspaces` holds the business rules and the application API shared by the UI, CLI, MCP and A2A, `src-tauri` is the desktop host, and `src` is the Next.js interface (shadcn, Motion), in English, Spanish and Portuguese.

## Contributing

See the [roadmap](ROADMAP.md) for what comes next. Contributions are welcome: read [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately as described in [SECURITY.md](SECURITY.md).

## License

Copyright © 2026 DEVS.AI UNIPESSOAL LDA. Licensed under the [GNU Affero General Public License v3.0](LICENSE).

Arrumo is built by [DEVS AI](https://aidevs.pt), an AI studio in Porto. Need a custom AI solution for your company? [Let's talk](https://aidevs.pt).
