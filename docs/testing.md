# Testing

`cargo test` runs the unit tests of each domain, and `pnpm test` the interface's. This page covers the tests that run a whole generation.

## Whole generations with a stand-in agent

`crates/workspaces/tests/generation.rs` takes a video from its brief to verified delivery: script, asset plan, first cut with previews, final render, subtitles and the delivery check, with each review pause approved on the way. It drives the `arrumo-workspaces` program over MCP, as an agent would, and checks the delivered files with FFprobe.

No real agent runs. The **mock agent** stands in for one:

- It is a plugin like any other agent, so the editor has no code for it. Its manifest is `crates/workspaces/tests/fixtures/plugins/mock-agent/manifest.json`, listed as the only default plugin in `tests/fixtures/registry.json`.
- Its program is `arrumo-mock-agent` (`crates/workspaces/src/bin/mock_agent.rs`), built only with the `generation-tests` feature.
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
