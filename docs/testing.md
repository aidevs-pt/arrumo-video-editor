# Testing

`cargo test` runs the unit tests of each domain, and `pnpm test` the interface's. This page covers the tests that run a whole generation.

## Whole generations with a stand-in agent

`crates/workspaces/tests/generation.rs` takes a video from its brief to verified delivery: script, asset plan, first cut with previews, final render, subtitles and the delivery check, with each review pause approved on the way. It drives the `arrumo-workspaces` program over MCP, as an agent would, and checks the delivered files with FFprobe.

No real agent runs. The **mock agent** stands in for one:

- It is a plugin like any other agent, so the editor has no code for it. Its manifest is `crates/workspaces/tests/fixtures/plugins/mock-agent/manifest.json`, listed as a default plugin in `tests/fixtures/registry.json`.
- Its program is `arrumo-mock-agent` (`crates/workspaces/src/bin/mock_agent.rs`), built only with the `generation-tests` feature.
- A second plugin, `mock-inline-agent`, is the same program under another name (`arrumo-inline-agent`), given each question's schema as an argument, the way some agents take it. On Windows its tests put it behind the command files npm writes (`tests/fixtures/command-files`, made with npm's own `cmd-shim`), since a command file takes less than one schema's length.
- It never ships: release builds take their plugins from the official registry's releases and `plugins.lock.json`, and don't enable the feature.

Run them with a build whose plugins come from the fixtures, and FFmpeg and FFprobe on the `PATH` (or in `ARRUMO_FFMPEG` and `ARRUMO_FFPROBE`):

```sh
export ARRUMO_PLUGIN_REGISTRY=$PWD/crates/workspaces/tests/fixtures/registry.json
export ARRUMO_PLUGIN_SOURCE_ROOT=$PWD/crates/workspaces/tests/fixtures/plugins
cargo test -p arrumo-workspaces --features generation-tests --test generation
```

They need their own build: with the fixtures as the plugin source, the tests of the official plugins have nothing to test. CI runs them as the last step of the Rust workflow on Linux, macOS and Windows. A test stops with a message if the build doesn't carry the mock agent, so it can't pass by doing nothing.

One test runs the same video through each way of driving Arrumo from outside the app (MCP, A2A and the plain commands of the command line) and requires the finished video to be identical: its state, each stage's result and the verified outputs.

Scenarios that check the picture use clips of flat colours, so a test can read the colour of the delivered video at a moment: which clip a cut came from, in which order, and which side of a wide clip a portrait crop kept.

The mock agent keeps each prompt it receives (`ARRUMO_MOCK_PROMPTS`), so a test can check what a step was told: for every kind of video, that the kind the script names brings its own guide, and no other kind's, to the plan and the cut.

### Media providers

The fixtures also hold a provider plugin, `mock-media`, whose adapters name an address on this machine (`https://localhost:47613`). On Linux a test answers there itself, so a run can use a provider with no network and no credits, and with the app unchanged:

- the test starts an HTTPS server with a certificate made on the spot, and gives the programs it runs `SSL_CERT_FILE`, which the app's HTTPS client honours on Linux;
- the provider's key is saved the way a creator's is, into a keyring the test starts for itself (`dbus-daemon` and `gnome-keyring-daemon` must be installed), so the machine's own keyring is never touched.

The first such test checks that footage is sent to the provider with the key, and that what the provider heard is in the prompt the script is written from. Another has a plan order three stills where one is usual: nothing is ordered until the creator answers, and then one or all three are made. The tests share one stand-in, since the adapters name one port, and tell their requests apart by their own key. macOS and Windows have no per-process way to trust a certificate, so these tests run on Linux only.

### Scenarios

A scenario is a JSON file in `tests/fixtures/scenarios`, passed to the mock agent in `ARRUMO_MOCK_SCENARIO`. For each question, the mock agent writes the smallest answer the question's JSON Schema allows (null where allowed, no optional list items, the first of a fixed set, the lowest number), then lays the scenario's answer over it. So a scenario names only what it changes, and keeps working when a schema gains a field.

`answers` is keyed by a property that tells the questions apart:

| Key | Question |
| --- | --- |
| `sections` | The script |
| `placements` | The asset plan |
| `cuts` | The first cut |

```json
{
  "answers": {
    "cuts": {
      "summary": "One cut of the test clip.",
      "cuts": [{ "startSeconds": 0, "endSeconds": 6, "purpose": "The whole pattern." }]
    }
  }
}
```

A question the scenario has no answer for makes the mock agent exit with an error, as a failing agent would.

`failures` uses the same keys to make the mock agent fail the way agents do:

| Entry | What the mock agent does |
| --- | --- |
| `{"exit": 1, "lines": ["error: ..."]}` | Prints the lines as errors and ends with that code |
| `{"raw": ...}` | Writes that value as its answer without completing it, to break the answer's rules |

`delays` gives, by the same keys, the seconds the mock agent waits before answering, so a test can catch a worker mid-step: kill it, then move its lease into the past to stand for the minute a real one takes to lapse.

A test lays its own changes over a scenario file with `Studio::changed`, and reads the questions the mock agent was asked, in order, with `Studio::asked`.

## A packaged build

The tests above run the code as Cargo builds it. A release ships the installed `arrumo-workspaces`, the FFmpeg packaged beside it and the plugins bundled from the registry, and a missing program or a wrong path only shows there. `scripts/packaged-generation.mjs` takes the same short video from its brief to verified delivery through a packaged program:

```sh
node scripts/packaged-generation.mjs <arrumo-workspaces> <agent-plugin-id> <stand-in-folder> <mock-agent>
```

- A packaged build has no mock agent; its agents are Claude Code and Codex. Each of their plugin repositories carries a **stand-in** for its agent's program in `tests/stand-in`, outside the plugin package. The stand-in speaks that agent's protocol: it takes the arguments the plugin's manifest gives the real program and answers where the real one would. The script puts it first on the `PATH`.
- What the stand-in answers comes from the mock agent, named in `ARRUMO_STAND_IN_ANSWERS` and run as `arrumo-mock-agent answer --schema <file> --output <file>`. The rules for answering stay here, and the agents' protocols stay in their plugins.
- A stand-in is a Python script. Windows starts only programs and command files, so a plugin ships a command file beside the script when its agent can be started through one, as npm installs them. A command file takes about 8 KB of arguments, and the cut's schema alone is 14 KB: an agent that gets its schema as an argument has no command file, and the workflow copies `arrumo-script-launcher`, built with the mock agent, beside the script under the script's name.
- The script uses a new data folder and home, and the media tools beside the program and no others. It fails unless the stand-in was asked for the script, the plan and the cut, and each delivered file has the right size, sound and length.

`scripts/packaged-plugin-backend.mjs <arrumo-workspaces>` runs the plugin backend the package bundles, Auto-Dubbing's WebAssembly component. The tests of the source have no built component, so this is where a shipped plugin goes through the runtime that isolates plugin code: it must give the recorded answers to four questions and be refused an input over the size limit.

The **Packaged build** workflow runs both on Linux, macOS and Windows, the video with each agent's stand-in at the plugin version the release bundles. A version from before the stand-ins existed has none; the workflow then takes the one on the plugin's `main` and says so.

- **A release runs them on its own packages** once they are built, and publishes only when they pass ([releasing](releasing.md#when-the-packaged-check-fails)).
- **By hand, or when a script or the workflow changes**, it runs against the newest published beta. There it is not a required check: it looks at a release that already exists, not at the change.

Every run takes the packages from the run's artifacts, so the runs by hand and on pull requests go the way a release does.

## The interface in a real browser

`tests/interface` opens the app's screens in Chromium from the static export (`out/`), with the desktop layer replaced: every command the interface sends is answered by the test. No desktop app, database or agent is involved, so a screen can be put in any state, including ones that are hard to reach by hand.

```sh
pnpm build                 # or `pnpm exec next build`: the tests read `out/`
pnpm exec playwright install chromium
pnpm test:interface
```

CI runs them on Linux in the Desktop job, after the build. When they fail there, the `interface-test-results` artifact holds a trace of each failed test and the pictures it compared.

### What a test gets

A test asks for `desktop` (`tests/interface/harness.ts`):

- `desktop.answer({ command: value })` sets what commands answer. A function receives the call's arguments; one that throws makes the command fail in the app. `tests/interface/answers.ts` holds the usual starting points: `quietLaunch()` and `emptyStudio()`.
- `desktop.open(path, language)` opens a screen in English, Spanish or Portuguese.
- `desktop.called(command)` gives the arguments of every call, to check what a click sent.
- `desktop.emit(event, payload)` sends an event as the desktop app does.
- `texts(language)` gives the app's own texts, so tests never repeat them.

A test fails by itself when the interface calls a command the test gave no answer for, when the page or the console reports an error, or when the page asks for anything outside the machine. Answers follow the types the components declare for each command; keep them as the app really answers.

The clock is fixed, the time zone is UTC and reduced motion is on.

### Pictures, languages and sizes

Only a few screens are compared as pictures (`screens.spec.ts`, light and dark), so the repository holds few images. Languages and window sizes are checked by structure instead: `expectTidy` fails when a page scrolls sideways or shows an unfilled placeholder, and `expectDialogFits` when a dialog leaves its window. Use long names in those tests.

After an intended change to a pictured screen, renew the pictures with `pnpm test:interface --update-snapshots` on Linux and look at them before committing.

### Writing a test for a new screen

`DISCOVER=/drafts?workspace=1 pnpm test:interface discover` opens the paths given (comma-separated) over an empty workspace and lists the commands that still have no answer.
