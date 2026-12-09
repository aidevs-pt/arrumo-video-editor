# Changelog

What changed in each release of Arrumo AI Video Editor.

## 0.2.3 (2026-12-09, preview)

### Fixes

- Give the keyboard to dialogs that have no cancel button (#324)
- Don't start the agent again after a run is stopped (#317)

## 0.2.2 (2026-12-08, preview)

### New

- Set up and update the agents' skill and MCP server at launch (#304)

## 0.2.1 (2026-12-08, preview)

### New

- Offer the beta's skill in the Claude Code marketplace (#301)
- Offer to copy the stable app's work on the beta's first launch (#300)
- Make the beta a separate app with its own name, folders and agent names (#297)

## 0.2.0 (2026-12-08, preview)

Maintenance and small improvements.

## 0.1.25 (2026-12-08)

Maintenance and small improvements.

## 0.1.24 (2026-12-07)

### New

- Ask before ordering more media than the usual amount (#287)
- Show the notes of every version since the installed one (#266)
- Keep the computer awake while a video is generating (#273)
- Read the agent's own failure message (manifest schema 19) (#281)

### Fixes

- Keep every source frame in order where a transition joins two cuts (#283)
- Let the media limits go past 50 (#285)
- Name the broken rule and give the agent one more turn (#279)
- Keep cuts inside each clip's picture (#277)
- Don't read or report usage while the computer is asleep (#275)
- Carry on when a run's lease lapsed but nobody took it (#271)
- Refuse empty files on import with a clear message (#268)
- Open data from a newer version without crashing (#265)

## 0.1.23 (2026-12-04)

### Fixes

- Windows updates with running helpers, last workspace at launch, transitions over joins (#258)

## 0.1.22 (2026-12-04)

### New

- Add suggested tags in one click (#249)
- Show agent work outside videos in the sidebar (#247)
- Move saving sound, GIF and captions into a header menu (#241)
- Run tool calls side by side and report progress on long ones (#235)
- Agents connected over MCP or A2A run their tool calls side by side, taking turns only on the same item, designing up to three animations at once and hearing progress on long calls; a frame strip asked for a missing folder says so (#234)
- A finished video's Save sound only, Save as GIF and Save with captions sit in a More actions menu in its header (#240)
- The sidebar says what the agent is doing outside videos, such as designing an animation or describing assets (#246)
- Suggested platforms and labels are added with one click (#248)

### Fixes

- Hide the docked activity column's stray lines (#245)
- Show the decision toggles on the review bar in the light theme (#243)
- Drop "with agent" from agent action labels so they fit (#239)
- Pick up workspaces made outside the app (#237)
- List each choice once in agent schemas and report agent errors (#233)
- Video previews work with Claude Code when footage is also in the clip library, and crash reports show why an agent stopped (#232)
- A workspace an agent creates while Arrumo is open appears within seconds, without a restart (#236)
- Agent action buttons say only what they do (Change, Generate, Describe) and fit in every language (#238)
- The review bar's approve, ask-for-changes and reject toggles are visible in the light theme and line up with the send button (#242)
- The run activity column docked on large windows no longer shows stray lines (#244)

## 0.1.21 (2026-12-03)

### New

- Give the cutting agent tools to measure and check its cut (#226)
- Picture effects, timing, layers and video overlays for footage cuts (#219)
- Place sound anywhere, join cuts through transitions, and add J and L cuts (#218)
- Render parts side by side at a new Maximum memory level (#217)
- A Maximum memory level for computers with about 32 GB or more renders three parts of a video at once (#210)
- Sound can be placed anywhere on a video's timeline and swell or dip over time, a cut's sound can carry over the next shot or come in early (J and L cuts) or be lowered or muted, and cuts can join through fades, pushes and other transitions or open and close on black (#212)
- Cuts can zoom, punch in, turn, straighten, take a colour look or vignette, blur or pixelate an area, fill bars with a blurred copy and steady shaky footage; play in slow motion, speed ramps, freeze frames or reverse; and show other clips or stills as picture-in-picture, split screens, green-screen keys or blended layers, while a logo, a progress bar and countdowns can run over the whole video (#213)
- The agent can measure pauses, shot changes, beats, loudness and what is said before it cuts, check a small draft of its cut, cut on the music's beat, keep room tone under animations, write its own effect from a safe list of filters and add YouTube chapters with real timestamps; a finished video's sound or a GIF of it can be saved (#214)

### Fixes

- Draw subtitles without asking FFmpeg to convert them (#225)
- Describe large selections in batches and name a full disk (#221)
- Portrait cuts follow the finished video and keep whole words (#215)
- Keep the cause of failures and send it as linked exceptions (#208)
- Background workers no longer fight over the database (#206)
- Portrait cuts with accented titles get their publishing text and thumbnails (#205)
- Crash reports show what caused a failure, and the CLI, MCP and A2A server report failures again (#207)
- Portrait cuts keep whole sentences, stay on the moments chosen and never open on a title card (#209)
- A video's sound no longer slips about 0.1 s behind its picture after loudness mastering on some recordings (#212)
- Asset descriptions work on more than 60 assets at once, and a full disk is named instead of reported as a crash (#220)
- Burned-in captions and the caption style preview work on macOS and Windows, including accented text (#224)

## 0.1.20 (2026-12-02)

### New

- Choose how much memory renders use, and warn when one runs out (#197)
- Your agent can wait for a video to need it, and each reply says what to do next (#185)
- Portrait cuts of landscape footage fill the frame around a focus point and can pan slowly (#186)
- Portrait cuts can join any number of parts of the source, in any order (#187)
- In a preview revision, clean a clip's voice or play another audio file instead (#188)
- No more limits on cuts, scenes, animations, sound effects, voice lines or music tracks (#194)

### Fixes

- Offer media only from providers that have their key (#183)
- Stop the MCP server before installing or uninstalling (#181)
- Recover from web process crashes and old Safari engines (#178)
- When your agent's request is refused, the reason names what to change (#184)
- Customisable animations keep their filled-in values in the preview (#189)
- The focus outline in Settings is no longer cut off (#190)
- Long storyboards no longer run out of memory while their scenes are joined (#193)
- Sound effects and voices stay in sync on videos with many cuts (#194)

## 0.1.19 (2026-12-02)

### Fixes

- Plain Windows paths for FFmpeg and placed animations only (#176)
- Linux package check and lean agent command line (#167)

## 0.1.18 (2026-12-01)

### New

- Set up Claude Code or Codex in one click (#164)
- Show how to connect an agent (#160)
- Start the app when an agent needs its workers (#158)
- Use the app's database when no path is given (#157)

## 0.1.17 (2026-11-30)

### Fixes

- Keep clip layers on the frame grid (#143)
- Offer the approved plan's clips to the preview stage (#141)
- Compile the markdown editor's tooltip classes (#139)
- Limit peaks before the loudness pass (#137)

## 0.1.16 (2026-11-30)

### Fixes

- Put page actions on the back link's row (#135)
- Use the wand-with-sparkles icon for generate actions (#133)
- Steady the shell and tidy three controls (#131)
- Simplify the run page header and stage track (#130)

## 0.1.15 (2026-11-30)

### New

- Let animation text type on (#121)
- Let clip layers glide along a path (#117)
- Rule-based interface revamp for big screens and runs (#115)

### Fixes

- Send image references or report why they can't be sent (#125)
- Keep the music bed steady under a voice-over (#119)

## 0.1.14 (2026-11-27)

### New

- Draw 3D scenes, charts, particles, routes, Lottie animations and shader effects in animations with the new Canvas layers plugin, rendered in an isolated browser with your brand colours (#109)
- Reusable canvas components the agent writes once and other animations import (#109)
- Sharper guides for the agent, a guide for the look and motion of a video, and a guide per kind of video: explainer, data story, promo, short vertical, talking head, titles and animated short (#109)
- Change animations in place and bring back earlier versions (#104)
- Animation templates whose text each video fills in, with a preview of every use (#104)
- Select and delete several animations at once (#104)
- Go back to any finished step of a video, and decide all, the rest or a selection at once (#103)
- Switch formats off per profile (#106)
- Optionally delete uploaded clips once their video is finished (#107)
- Use your installed agent plugins with or without file and command access, and see your agent plan's usage, read between videos (#102)
- Choose the theme, usage data and crash reports when Arrumo first opens (#102)

### Fixes

- The review bar stays in view while you scroll (#103)
- Right-click in dialogs and menus no longer opens the menu of the item underneath (#105)
- Icon buttons match the height of labelled buttons, and detail panels keep their title and actions in view (#105)
- The usage table keeps its size while it loads (#102)
- The macOS disk image no longer replaces its volume icon (#108)

## 0.1.13 (2026-11-26)

### New

- Deliver videos queued without subtitles without waiting for them (#101)

### Fixes

- Generate subtitles by default and never fail a run for verifying early (#99)

## 0.1.12 (2026-11-26)

### New

- Group by cause, report silent failures, and send no location (#97)

### Fixes

- Keep the lease while a cut renders its animations (#95)

## 0.1.11 (2026-11-26)

### Fixes

- Say why a render failed and report the whole error (#93)
- Show the signing client's output when Windows signing fails (#91)

## 0.1.10 (2026-11-26)

### New

- Read the PATH again when checking for an agent's CLI (#86)

### Fixes

- Apply an agent switch right away and to videos in progress (#84)

## 0.1.9 (2026-11-25)

### New

- Improve content generation guidance and styling (#80)
- Stop synthesizing animation sounds with FFmpeg (#78)

### Fixes

- Keep every agent session in the progress log without gaps (#76)

## 0.1.8 (2026-11-25)

### New

- Step timings and warnings under the usage data setting (#70)

### Fixes

- Stop storyboards with music and no voice from failing at cleanup (#73)
- Give macOS the same themed scrollbars as Windows (#72)
- Apply the setting and scrubbing to unparsed interface reports (#68)

## 0.1.7 (2026-11-25, preview)

### New

- Install-box volume icon, Windows setup icon and a taller Retina disk image background (#52)

### Fixes

- Say what and where every failure happened; macOS scrollbars (#51)
- Stop step restarts, keep one agent session per round (#50)
- Let bundled provider adapters grow to 256 KiB (#49)

## 0.1.6 (2026-11-25, preview)

### New

- Portrait voice-over, new animations in cuts, review aids, platform notes (#47)
- Let creators set how much media the agent may order (#46)

## 0.1.5 (2026-11-25, preview)

### New

- Preview planned assets and fold the agent's raw output (#45)
- Order media from any step, and add voice-over and sound effects to previews (#44)

### Fixes

- Use the current model, effort and web access in every agent step (#43)

## 0.1.4 (2026-11-24, preview)

### New

- Let the agent order generated clips for a video (#40)

### Fixes

- Correct text layout and review animations before showing them (#41)
- Dark theme selections and sidebar, and wide windows (#42)
- Send the agent's model and effort, finish publishing text, detailed failure reports (#39)
- Count an install only when its database is created (#38)

## 0.1.3 (2026-11-24, preview)

### New

- Pick assets from a picker that shows what each one is (#35)
- Describe assets with the agent (#33)
- Removal releases settings, bulk removal, and says what keeps an asset (#31)

### Fixes

- Stop the run filter tabs from scrolling vertically (#34)
- Count installs once, drop video_queued, add animation_generated (#32)
- Clearer inherited outputs on profiles; header stays above focused content (#30)
- Keep focus rings whole inside accordions (#29)

## 0.1.2 (2026-11-24, preview)

### Fixes

- Stop a lingering shell helper from blocking the app's launch (#28)
- Installer title, no console windows for FFmpeg, capped text areas in dialogs (#27)

## 0.1.1 (2026-11-24, preview)

### Fixes

- Up-to-date check before the first full release, plugin tour on new installs (#24)
- Brand font previews, agent-only providers when not installed, and reports of handled failures (#23)
- Keep dialog and menu actions within their space in every language (#22)
- Render animations on Windows and macOS (#21)

## 0.1.0 (2026-11-24, preview)

The first release of Arrumo AI Video Editor.
