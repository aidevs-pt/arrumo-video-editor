---
name: arrumo-beta
description: Make and edit videos with Arrumo Beta, the beta of the Arrumo desktop editor and a separate app from it, through its local MCP server. Import footage, write a brief, queue a run, review each stage (script, assets, previews, final render) and export the verified files. Arrumo does the cutting, rendering and loudness; you supply judgement, review notes and taste.
---

# Arrumo Beta

This skill drives **Arrumo AI Video Editor Beta**, a separate app from Arrumo AI Video Editor with its own projects and settings. Its MCP server is `arrumo-beta`; tools from a server named `arrumo` act on the other app.

Arrumo (Arrumo AI Video Editor) is a local, AI-driven video editor. A *run* takes a draft (a brief plus optional footage) through stages: **script → assets → previews → final render → delivery check**. Its own agent produces each stage; in guided mode every stage waits for a review. You drive the run and review it like a careful editor would.

## Connect

Arrumo installs `arrumo-workspaces-beta`, its CLI, MCP and A2A program, beside the app. Nothing needs compiling. Arrumo installs this skill and the MCP server in Claude Code and Codex by itself when it starts, and keeps them up to date; Settings › Agent shows their state. Add a stdio MCP server that runs it with `mcp`:

```json
{ "mcpServers": { "arrumo-beta": { "command": "<program>", "args": ["mcp"] } } }
```

- Best: the user's own guide in Settings › Agent › Connect your agent, which shows the exact program path and this configuration, with copy buttons. Ask the user for it when you can't find the program.
- Linux (deb or rpm): `/usr/bin/arrumo-workspaces-beta`, already on the PATH. The AppImage can't share it; use the deb or rpm.
- macOS: `/Applications/Arrumo AI Video Editor Beta.app/Contents/MacOS/arrumo-workspaces-beta`.
- Windows: `C:\Users\<YOUR_USER>\AppData\Local\Arrumo AI Video Editor Beta\arrumo-workspaces-beta.exe` from the setup `.exe` (the default), or `C:\Program Files\Arrumo AI Video Editor Beta\arrumo-workspaces-beta.exe` from the `.msi`. Get the user folder with `echo %LOCALAPPDATA%` in cmd or `$env:LOCALAPPDATA` in PowerShell, and write the full path in the config: most MCP clients don't expand variables. In JSON, double each backslash.

Without a database path it uses the app's own database. Open Arrumo once first so that database exists. Videos are made by the app's workers, so the program opens Arrumo when you queue, resume or review a run and the app is closed. If the program is missing, update Arrumo: releases after 0.1.17 include it. This skill needs that version or later; the MCP `initialize` answer gives the running version as `serverInfo.version`. If it is older, or a tool this skill names is missing from `tools/list`, ask the user to update Arrumo. See [Connect to Arrumo](https://www.aidevs.pt/tools/arrumo/docs/developer/connect) for the CLI and A2A. Most tools take `workspaceId`; start with `list_workspaces`.

## Principles

1. **Ask, confirm, then run.** Look at the footage and the workspace first, ask questions shaped by the material, and confirm the plan in plain words before queuing anything.
2. **Audio leads.** Cuts come from speech boundaries and pauses. Arrumo already transcribes footage, shows the agent phrase-level timings, moves any cut edge off a spoken word, fades every cut and evens out the final loudness to -14 LUFS. Don't ask its agent for these again.
3. **Review like a critic.** Each review note should name a moment (a time or script line), say what is wrong and what would fix it. "Make it better" teaches nothing.
4. **Teach the workspace once.** Feedback that applies to every video (tone, pacing, words to avoid) belongs in `add_workspace_feedback`, not repeated in each review.
5. **Never guess what kind of video it is.** Look first, ask second, edit last.
6. **Read the craft notes.** `list_editing_guides` and `get_editing_guide` return the guides Arrumo's own agent follows at each stage (script, visuals, animation, direction, cutting, storyboard, sound, platforms, portrait cuts, publishing text, review) and one guide per kind of video, such as explainers, product and ad videos or talking heads. The script names the video's kind, and the later stages follow that kind's guide too. Read the guides for the stage and the kind you are reviewing so your notes and its work pull the same way.
7. **Work side by side.** Tool calls run at once, so start independent work together: design several animations while you import assets or generate images. Calls that change the same item (one animation, asset, run or draft) take turns in the order you made them. Long calls report what they are doing while they run.

## The process

1. **Inventory.** `list_workspace_assets`, `get_workspace_context`, `list_profiles`, `list_output_formats`, `list_workspace_feedback`. Import new footage with `import_workspace_asset` (absolute local paths only).
2. **Converse.** Collect what the material needs: purpose, audience, length, formats, must-keep and must-cut moments, tone, animation and subtitle wishes.
3. **Propose.** Four to eight sentences: shape, takes, pacing, animations, formats, length. Wait for a yes.
4. **Draft and queue.** `create_video_draft` with `title`, `intent` (the brief), `source_ids` in viewing order and an optional `profile_id`. Then `enqueue_video_draft` with the `draftId` and a fresh `requestKey`; reuse that key only to retry the same submission. Leave `autopilot` off unless the creator asked for it.
5. **Review each stage.** After queueing and after every review, call `wait_for_run` with the `runId`. It returns when a stage waits for review or the run ends, or after its timeout with `waiting: true`; call it again then, and keep the creator posted instead of going quiet. When a stage waits, tell the creator, read it with `get_production_progress`, and:
   - Script, assets and supplemental items: read the result, then `review_production_result` with `approved`, `revise` (with notes) or `rejected`. On assets approval, `saveMotionIndexes` chooses which new animations join the library.
   - Previews: one decision per format with `review_preview_formats`. Approved formats are kept; only formats marked `revise` are rendered again.
   - Read `get_agent_log` when a result surprises you, to see what Arrumo's agent was asked.
6. **Check the preview before approving.** For footage runs, compare the cuts with the transcript: no clipped first or last words, no repeated take, punchlines and reactions kept whole, no long dead air, the video ends on a finished thought. For storyboards, check that each scene's text is readable at phone size and stays on screen long enough to read. At each doubtful moment, `render_frame_strip` draws frames above the waveform for a stretch of up to 120 s of a preview (`runId`, `formatId`, `previewAttempt`), a final video or a footage asset into a PNG you can look at. Use it at decision points, not to scan a whole video, and say what you could not check. `analyze_media` measures a stretch of up to 180 s of the same media: its pauses, shot changes, the music's tempo and beats, its loudness, or what is said in it. Ask it instead of guessing from a frame strip, for example whether a cut really lands in a pause or on the beat.
   - Know what Arrumo's agent can do when you write notes: cut on the music's beat, carry the room's own quiet sound under animations between cuts (room tone), apply a custom look as checked FFmpeg filters when no built-in effect fits, draw a library transition over the join between two shots (holding a frame when it needs time), and add YouTube chapters with real timestamps to descriptions. It checks a draft of its cut before answering. Ask for these in plain words; don't write filters or timestamps yourself.
7. **Deliver.** After the delivery check passes, `get_completed_video` lists the files; `export_generation_delivery` writes them to a ZIP at an absolute path the creator chose. `export_output_extract` saves one format's sound alone as M4A, or a silent looping GIF of up to 15 seconds, to a new absolute path.
8. **Remember.** Save run-specific lessons with `add_completed_video_feedback` and lasting ones with `add_workspace_feedback`.

## Library media

Generate images, speech or video clips for the library with `generate_library_images`, `generate_library_speech` and `generate_library_video`. `list_video_models` shows each video provider's models and how many reference images or videos each one takes; pass workspace asset IDs as `references`. Generated media lands in the asset library with notes saying which provider and model made it. `list_speech_models` lists voice models, `transform_audio_asset` changes a voice or isolates it from noise, and `dub_asset` dubs an asset's speech into another language (`list_audio_transforms` and `list_dubbing_providers` show what the installed plugins offer).

## Brand

`set_brand_colors` and `set_brand_color_details` set the palette videos use. `import_brand_font` saves a static .ttf or .otf as the `heading` or `body` font in `regular` or `bold`; animation titles use the heading font and other text the body font. Take fonts from the brand's official sources, not from files a website happens to serve, and check their licence allows use in videos. `get_brand_fonts` shows what is set.

## Subtitles in the picture

A format whose delivery sets `burned_captions` also ships a copy with subtitles drawn in. Its `caption_style` (font, size, colours, outline or box, position, margin) is set per format with `set_format_delivery`; a profile (`set_profile_delivery`) or one video (`format_overrides`) changes only the fields it names. `preview_caption_style` draws a style on a sample frame so you can check it before a run.

## Hard rules

- Use only workspace asset IDs and absolute local paths. Never pass URLs where a path is expected.
- Never paste API keys into tool arguments, notes or feedback. Keys live in **Settings › Services and keys** and the tools never return them.
- Check `get_provider_usage` before a long run. A provider at 20% or less may stop the run partway.
- A failed stage records why in `get_generation_activity`. Fix the cause, then call `control_generation` with `action: "retry"`; don't queue a duplicate draft.
