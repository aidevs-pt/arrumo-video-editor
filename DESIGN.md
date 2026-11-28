# Arrumo — DESIGN.md (Azulejo)

Visual system for Arrumo AI Video Editor (Tauri + Next.js + shadcn, themed per Impeccable). Canvas, page "Azulejo": https://claude.ai/artifact/Lb9j2eyiiR4TgJxyMA7GiT
Replaces the first dark/coral direction, which was rejected for reading as AI-generated.

## Idea
From the brief: Portuguese *arrumar* (put in order), video editing, the face logo. Cobalt azulejo blue is the brand and the agent's world; tram yellow appears only when something needs the user; the workspace is cool paper.

## Color (OKLCH tokens)
- Cobalt `#2337B4` — brand, the one primary button per screen, the agent. Deep cobalt (cobalt mixed toward navy) floods the generation screen.
- Tram yellow `oklch(85.5% .16 86)` — attention only: counts that need you, staged decisions, the playhead, warning banners, focus ring.
- Ink `oklch(23% .05 268)` (navy, never #111) / secondary `oklch(40% .04 268)` / tertiary `oklch(50% .035 268)`.
- Paper `oklch(97.6% .006 265)` (cool, never cream), sheet `oklch(99.4% .003 265)`, sunk `oklch(94.6% .011 265)`, mist lines `oklch(89.5% .015 265)`.
- Decisions: approve `oklch(50% .13 150)`, changes = yellow, reject `oklch(52% .19 27)`; always with icon + word.
- Profile colors are data only (squares, bars, calendar).

## Type
- Anybody (variable width): headlines, wide and heavy like film title cards. One scale everywhere: page title 52px (34px on phones) wght 850 wdth 135%; section heading 24px and group heading 21px, wght 750 wdth 112%; card title 20px wght 850 wdth 112%. H3 is the body face, bold.
- Atkinson Hyperlegible Next: everything else, 15px body, tabular numbers.
- Links standing on their own are semibold, underlined, in the link colour (cobalt on paper, a lighter cobalt on navy, 4.5:1 either way), with a 24px target.
- No monospace, no all-caps labels, no eyebrows, no "A · B · C" meta strings, no sparkle icons (the agent's icon is the face).

## Structure
- Glass shell (from tablet width up): the window is cobalt with a still azulejo lattice; the sidebar floats on it as a frosted glass panel (16px: the lattice behind it blurred to a glow, drawn by the app so Linux gets it too) and the page is a paper sheet (16px) beside it. The sheet scrolls inside itself, so its 8px margin and corners never move and the opaque top bar stays one tone. On phones the page fills the screen and the sidebar opens as a floating cobalt panel.
- A page starts with an optional back link (a ghost button with an arrow, above the title), then the title, its sentence and its actions.
- The active sidebar item is a paper pill that slides from the old item to the new one.
- Lists with hairlines over card grids; cards 16px, only for real groups, with rows, chips and tiles inside them at 12px; controls 10px, and buttons side by side share one height (icon buttons included); menus, popovers and dialogs 16–20px glass sheets over a cobalt scrim; thumbnails 6px; toggles and markers squared.
- States: loading shows placeholder shapes of what will arrive; a failure is an alert with its retry button under the message; an empty page is an empty panel, an empty section one muted line.
- Tabs that switch a page's view are links with a sliding cobalt underline; tabs inside a panel are pills.
- Layer gauge: 4 stacked bars, one filled, + "App / Workspace / Profile / Video" next to every inherited value.
- Thumbnails: flat field, condensed Anybody title, creator silhouette.
- Steppers are segmented tracks of rounded bars (filled = done, cobalt = current).

## Inside the agent (the one bold moment)
- Generation screens turn deep cobalt. The plan is an editing timeline (stage lanes, step clips, time ruler) with a yellow "now" playhead (one 1.1s ease-out-quart slide on load); the current stage glows yellow.
- Behind a run, faint white streams drift like current in water while the agent works and stand still when it waits, is paused or has finished, seen through frosted glass (soft, with a milky veil and grain). Never yellow.
- The agent's current thought is shown as a subtitle caption next to the face mark, whose eyes look at the work.
- The user's review sits on a paper sheet on top of the cobalt; reasoning, tool calls and the queue stay on cobalt.

## Interaction
- Decisions staged until "Send N decisions" in a navy tray; batch bar with a shared comment; comments show "not sent yet".
- Motion answers actions (120–160ms): buttons press a pixel, clickable cards rise 2px with a deeper shadow, pages and tab panels fade in, card grids arrive one card after another (capped at 200ms). Things that move on their own: the playhead, the run's current, the welcome tiles assembling once, and the loading sheen. Reduced motion stops all of it and shows the resting frame.
- Per platform: Linux web views composite in software and draw no backdrop blur, so they skip blur and run shaders at 8 fps and fade loading placeholders instead of sweeping a highlight across them; macOS and Windows blur glass and run shaders at 30 fps. Glass keeps a tinted fill, so it reads without blur.
- Copy: sentence case, buttons name the result ("Generate a Tool reviews video", "Send 2 decisions", "Replace everything").
- Buttons in one row share a height: square icon buttons match the labelled buttons beside them (40px, or 32px for small ones), and each names itself with a tooltip.
