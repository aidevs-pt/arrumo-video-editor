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
- Anybody (variable width): headlines, wide and heavy like film title cards. One scale everywhere: page title 52px (34px on phones) wght 850 wdth 135%; section heading 24px and group heading 21px, wght 750 wdth 112%; card title 20px wght 850 wdth 112%. Side panels and asides title in the body face, 18px bold (panel-title). H3 is the body face, bold. No other heading sizes.
- Atkinson Hyperlegible Next: everything else, 15px body, tabular numbers.
- Links standing on their own are semibold, underlined, in the link colour (cobalt on paper, a lighter cobalt on navy, 4.5:1 either way), with a 24px target.
- No monospace, no all-caps labels, no eyebrows, no "A · B · C" meta strings, no sparkle icons (the agent's icon is the face).

## Structure
- Glass shell (from tablet width up): the window is cobalt with a still azulejo lattice; the sidebar floats on it as a frosted glass panel (16px: the lattice behind it blurred to a glow, drawn by the app so Linux gets it too) and the page is a paper sheet (16px) beside it. The sheet scrolls inside itself, so its 8px margin and corners never move and the opaque top bar stays one tone. On phones the page fills the screen and the sidebar opens as a floating cobalt panel.
- A page starts with an optional back link (a ghost button with an arrow, above the title), then the title, its sentence and its actions.
- The active sidebar item is a paper tab (8px) that slides from the old item to the new one.
- Lists with hairlines over card grids; cards only for real groups.
- One radius per job, never a pill: markers 2px, video frames and images 4px, chips, badges, counts, keys and switches 5px, buttons, fields and menu items 8px, cards, panels, menus, popovers, alerts and empty panels 12px, dialogs 14px, the glass sidebar and page sheet 16px. A box set inside another (a segment in its track, a switch thumb, a thumbnail in its tile, buttons in a toolbar group) takes the outer radius minus half the gap between their edges, border included (`rounded-nested`): strictly concentric corners read too sharp. A lone button placed in a corner keeps its button radius, since same-size buttons share one radius. App and plugin icons round at 25% of their size, like the app icon; only true circles (avatars, radio dots) are round.
- Control heights 24 / 32 / 40 / 48px: 40px by default, 32px for small and in-row actions; a button beside a field matches the field, and buttons side by side share one height (icon buttons included). Dialog footer buttons share one width from `sm` up, up to 12rem each, aligned to the end; footers that also hold a count or toggle keep a flex row.
- Filters and pickers share one selected state (ink fill, light text) across kinds, groups and labels; a profile's color is one shared 12px square marker, dashed when it has none.
- Dates show as one-line weekday, day and month, with the year only when it is not this year's; a color button names the choice and the color itself shows where it marks things.
- Weeks start on Monday in every calendar and date picker.
- A single color value is a field: a swatch beside its hex code, never a bare colored rectangle.
- A short agent status reads large; a long note drops to body size and folds after four lines behind Show all.
- Every way back is a ghost button with a back arrow.
- States: loading shows placeholder shapes of what will arrive; a failure is an alert with its retry button under the message; an empty page is an empty panel, an empty section one muted line.
- Tabs that switch a page's view are links with a sliding cobalt underline; tabs inside a panel are a segmented track (8px track, 5px segments). Dialogs sit on a cobalt scrim.
- Layer gauge: 4 stacked bars, one filled, + "App / Workspace / Profile / Video" next to every inherited value.
- Thumbnails: flat field, condensed Anybody title, creator silhouette.
- Steppers are segmented tracks of rounded bars (filled = done, cobalt = current).

## Inside the agent (the one bold moment)
- Generation screens turn deep cobalt. The plan is an editing timeline (stage lanes, step clips, time ruler) with a yellow "now" playhead (one 1.1s ease-out-quart slide on load); the current stage glows yellow.
- Behind a run, faint white streams drift like current in water while the agent works and stand still when it waits, is paused or has finished, seen through frosted glass (soft, with a milky veil and grain). Never yellow.
- The agent speaks in a frosted message beside its mark: its name, a state chip (translucent white with typing dots while working, yellow only when waiting for you, red when failed, green when finished) and its words. A status dot on the mark matches the chip and pulses while it works. A new message fades in while the bubble resizes to fit.
- Stage track phases: upcoming, queued (dashed, breathing), working (white fill that keeps creeping forward without reaching the end, with a sheen; yellow is only for what needs the person), review (full yellow, glowing), paused (fill frozen, hatched), failed (fill frozen, red edge and warning mark), cancelled (fill frozen, dimmed), done (white with a check that pops in). A playhead on the ruler marks the fill. Only moves between phases animate; reduced motion shows the same phases still.
- The user's review sits on a paper sheet on top of the cobalt; reasoning, tool calls and the queue stay on cobalt.

## Interaction
- Decisions staged until "Send N decisions" in a navy tray; batch bar with a shared comment; comments show "not sent yet". The tray sits under the review heading and sticks below the top bar while scrolling, so it never covers the heading; its menu opens downward. A chosen decision is named on its toggle only.
- Finished stages on the track carry a check; the current stage glows (working) or is hatched (waiting for you).
- Motion answers actions (120–160ms): buttons press a pixel, clickable cards rise 2px with a deeper shadow, pages and tab panels fade in, card grids arrive one card after another (capped at 200ms). Things that move on their own: the playhead, the run's current, the welcome tiles assembling once, and the loading sheen. Reduced motion stops all of it and shows the resting frame.
- Per platform: Linux web views composite in software and draw no backdrop blur, so they skip blur and run shaders at 8 fps and fade loading placeholders instead of sweeping a highlight across them; macOS and Windows blur glass and run shaders at 30 fps. Glass keeps a tinted fill, so it reads without blur.
- Copy: sentence case, buttons name the result ("Generate a Tool reviews video", "Send 2 decisions", "Replace everything").
- One word per run state, everywhere it shows (badges, filters, activity, notices, counts): Queued, Working, Needs review, Paused, Finished, Failed, Cancelled (es: En cola, Trabajando, Por revisar, En pausa, Terminada, Fallida, Cancelada; pt: Em fila, A trabalhar, Por rever, Em pausa, Concluída, Falhou, Cancelada). "Review required" only marks a stage that has a review step.
- Choices that each need a sentence of explanation are choice cards (bordered card, title, hint, radio mark), not a segmented track.
- Sticky things stick 80px from the top (top-20), clear of the 56px top bar: asides, the review tray. Asides title in panel-title.
- Video rows in every list (drafts, runs, finished, a profile's videos) use one thumbnail size: 96px wide on phones, 144px from `sm`. Only Home's "needs you" cards are larger.
- List views (finished videos, drafts, a profile's videos, assets) share one grid/list switch and, in grid mode only, a three-step card-size slider. The choice is remembered per view on this computer. Grids add columns as the window grows; cards keep their size.
- Run page on wide windows (84rem of page width and up, 120rem shell): the stage track stays across the top, and the activity docks beside the review, sticky and resizable from 17 to 30rem by drag or arrow keys.
- Interface scale: from 1440px of window width the root size grows with the window (about 17px at 1920px, 18px from 2240px), so maximized windows show larger content rather than wider margins. Below 1440px nothing changes. Fixed widths, such as the docked activity (17–30rem), are in rem so they scale too.
- Calendar month on large windows: weeks share the window height (at least 7rem each), so a tall window shows a taller month instead of space below it.
- Stage track motion: a decision keeps the review picture until the next poll says where the run went; sweeps start 0.2s after a phase change, ease in softly, and a completed run fills its stages one after another.
- Run page current: the flowing light behind a run moves only while the agent works. When the run waits for review, pauses, fails or finishes it slows to a stop over about a second and holds that frame; work resumes it from the same frame.
- Density: control and row sizes come from `--control-h`, `--control-h-lg` and `--row-pad`. Comfortable (default) is 40/48px controls and 16px row padding; Compact steps down the scale to 32/40px and 8px. Text sizes never change. Primitives use the tokens, so call sites should not hard-code `h-10`/`size-10`.
- Large windows: content stays in the 96rem shell, centred; the asset and animation libraries use 120rem so their grids keep adding columns. Prose in editors stops at 75ch while the editor frame fills its column. Settings uses a centred 72rem column; a page drops an aside column when it has nothing to show rather than leaving it empty.
- A disabled main button is neutral grey with a hairline edge, not pale cobalt: cobalt always means "you can do this now".
- The selected item in a list of filters or sections is ink with a yellow icon in light mode and its inverse in dark mode (pale fill, dark text, cobalt icon), so it never reads as a second main action. Use `bg-selected`, `text-selected-foreground` and `text-selected-accent`.
- Notices that ask for attention without being an error use the caution tokens (`bg-caution-surface`, `border-caution-border`, `text-caution`), never hard-coded amber.
- Long forms that save as a whole keep Save as an outline button until something changes, so a page with several open forms still has one cobalt action.
- Lists never carry a cobalt button per row: rows open with an outline button or a chevron, and a status badge marks the ones that need you.
- Titles never hyphenate; a word that can't fit breaks without a hyphen.
- Rows that scroll sideways (tabs, settings sections on phones, the home week, wide tables) fade the edge that has more to show.
- A cancelled or failed run has no glowing stage.
- Buttons in one row share a height: square icon buttons match the labelled buttons beside them (40px, or 32px for small ones), and each names itself with a tooltip.
