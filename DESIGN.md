---
name: Lampas Launcher
description: Restrained gothic desktop launcher for Lampas SMP—night-stone surfaces, one warm gilt lamp, sage miasma warnings, and razor-sharp zero-shadow craft.
colors:
  gilt: "#e2b45c"
  gilt-bright: "#f0cb7e"
  miasma: "#9daf95"
  miasma-deep: "#5e6f5a"
  ember: "#e0685c"
  vault: "#141026"
  vault-deep: "#0d0a18"
  dusk-raised: "#2a1f3b"
  dusk: "#3b2a4f"
  bone: "#ece6da"
  ash: "#a49db0"
  hairline: "rgba(236, 230, 218, 0.14)"
typography:
  hero:
    fontFamily: "IM FELL English, Georgia, serif"
    fontSize: "72px"
    fontWeight: 400
    lineHeight: 0.95
  page-title:
    fontFamily: "IM FELL English, Georgia, serif"
    fontSize: "32px"
    fontWeight: 400
    lineHeight: 1.1
  modal-title:
    fontFamily: "IM FELL English, Georgia, serif"
    fontSize: "26px"
    fontWeight: 400
    lineHeight: 1.15
  card-heading:
    fontFamily: "IM FELL English, Georgia, serif"
    fontSize: "22px"
    fontWeight: 400
    lineHeight: 1.2
  nav:
    fontFamily: "Alegreya Sans, system-ui, sans-serif"
    fontSize: "15px"
    fontWeight: 400
    lineHeight: 1.35
  body:
    fontFamily: "Alegreya Sans, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.45
  help:
    fontFamily: "Alegreya Sans, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.5
  label:
    fontFamily: "Alegreya Sans, system-ui, sans-serif"
    fontSize: "11px"
    fontWeight: 400
    lineHeight: 1.35
  mono:
    fontFamily: "Geist Mono, ui-monospace, monospace"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.45
  mono-sm:
    fontFamily: "Geist Mono, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.4
  console:
    fontFamily: "IosevkaTerm NF, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  none: "0px"
  full: "9999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "20px"
  2xl: "24px"
  3xl: "28px"
  page-x: "36px"
components:
  button-primary:
    backgroundColor: "{colors.gilt}"
    textColor: "{colors.vault}"
    typography: "{typography.nav}"
    rounded: "{rounded.none}"
    padding: "0px 18px"
    height: "36px"
  button-primary-hover:
    backgroundColor: "{colors.gilt-bright}"
    textColor: "{colors.vault}"
  button-play:
    backgroundColor: "{colors.gilt}"
    textColor: "{colors.vault}"
    rounded: "{rounded.none}"
    padding: "0px 40px"
    height: "52px"
  button-secondary:
    backgroundColor: "transparent"
    textColor: "{colors.bone}"
    typography: "{typography.body}"
    rounded: "{rounded.none}"
    padding: "0px 16px"
    height: "36px"
  button-secondary-hover:
    backgroundColor: "transparent"
    textColor: "{colors.gilt-bright}"
  button-danger:
    backgroundColor: "rgba(20, 16, 38, 0.35)"
    textColor: "{colors.miasma}"
    typography: "{typography.body}"
    rounded: "{rounded.none}"
    padding: "0px 16px"
    height: "36px"
  button-danger-hover:
    backgroundColor: "{colors.miasma}"
    textColor: "{colors.vault-deep}"
  card:
    backgroundColor: "{colors.dusk-raised}"
    textColor: "{colors.bone}"
    rounded: "{rounded.none}"
    padding: "20px 24px"
  text-input:
    backgroundColor: "{colors.vault-deep}"
    textColor: "{colors.bone}"
    typography: "{typography.mono}"
    rounded: "{rounded.none}"
    padding: "0px 12px"
    height: "36px"
  nav-item:
    backgroundColor: "transparent"
    textColor: "{colors.ash}"
    typography: "{typography.nav}"
    rounded: "{rounded.none}"
    padding: "7px 0px 7px 14px"
  nav-item-active:
    backgroundColor: "transparent"
    textColor: "{colors.bone}"
  toggle-switch:
    backgroundColor: "{colors.vault}"
    rounded: "{rounded.none}"
    width: "34px"
    height: "18px"
    padding: "2px"
---

# Design System: Lampas Launcher

## Overview

**Creative North Star: "The Maraha Threshold"**

Lampas Launcher is the quiet, nocturnal, archival threshold between a player's desktop and Maraha, the 16th-century Gothic sky city floating above the Miasma. Every surface behaves like an architectural stone instrument rather than a loud game-launcher storefront: deep violet-black grounds hold steady in peripheral vision while one warm gilt lamp illuminates the single primary path forward.

The launcher explicitly rejects RGB and gamer neon, glassmorphism blur, soft drop shadows, rounded pill bloat, and screaming red error banners. Atmospheric motion belongs strictly to the drifting mist on the Play hero; every Operate screen—Mods, Resource packs, Logs, and Settings—stays still, scannable, and razor-sharp so players finish maintenance in seconds and get back to playing.

**Key Characteristics:**
- Dark-only nocturnal palette built on four stepped stone grounds (`vault-deep`, `vault`, `dusk-raised`, `dusk`) with zero drop shadows.
- One warm lamplight accent (`gilt` / `gilt-bright`) reserved for the primary action, active navigation indicators, focused inputs, and measured progress.
- Sage mist (`miasma` / `miasma-deep`) carries errors, warnings, and destructive actions—failure reads as the mist creeping in, never red alarm chrome.
- Razor-sharp `0px` corners across all cards, buttons, inputs, modals, and bars; circular geometry (`9999px`) is restricted strictly to 8px status dots and player avatars.
- Bundled archival typography pairing `IM FELL English` display titles, `Alegreya Sans` UI prose, `Geist Mono` structured data, and `IosevkaTerm NF` live game logs with zero external font fetches.

## Colors

A dark-only night-sky stone palette anchored by one warm brass lamp and cooled by sage Miasma mist.

### Primary
- **Gilt** (`#e2b45c`): Lamplight primary accent used for primary CTA fills (`Play`, `Add your mods`, modal confirms), active sidebar left rail, active tab underlines, focused text-input borders, toggle active thumbs, slider fills, progress bars, the #1 storage bar, and the `Server online` dot.
- **Gilt Bright** (`#f0cb7e`): Illuminated lamplight used for primary button hover fills, secondary button hover text, the italic `"2"` in the Play hero `"Lampas 2"` wordmark, and high-priority monospace identifiers (such as uploaded diagnostic reference IDs).

### Secondary
- **Miasma** (`#9daf95`): Pale sage mist used for destructive button labels and hover fills (`Stop`, `Remove game files…`), inline validation and launch errors, toast left accents, `Playing` / `Updates off` titlebar badges, and `Status unknown` indicators.
- **Miasma Deep** (`#5e6f5a`): Shadowed mist used for resting `1px` borders on destructive buttons and the `Updates off` titlebar badge.
- **Ember** (`#e0685c`): Reserved strictly for the `Server offline` status dot and label on the Play hero. Never used for errors, warnings, or destructive buttons.

### Neutral
- **Vault Deep** (`#0d0a18`): Deepest nocturnal ground used for the `38px` window titlebar, log console surface, text inputs, progress/slider/storage bar tracks, modal inset wells, and hovered destructive button text.
- **Vault** (`#141026`): Primary page canvas, `230px` sidebar ground, read-only path wells, toggle switch tracks, and dark text atop filled `gilt` buttons.
- **Dusk Raised** (`#2a1f3b`): Elevated card and panel surface used for Settings cards, Mod and Resource Pack panels, modal dialogs, toasts, and titlebar window-control hover fills.
- **Dusk** (`#3b2a4f`): Horizon floor in the Play hero gradient, `6px` custom scrollbar thumbs, hovered console toolbar buttons, and avatar fallback circles.
- **Bone** (`#ece6da`): Warm parchment-white primary text for headings, labels, active tabs, secondary buttons, and primary monospace values.
- **Ash** (`#a49db0`): Muted lavender-stone secondary text for help copy, descriptions, placeholders, inactive navigation, timestamps, and secondary percentages.
- **Hairline** (`rgba(236, 230, 218, 0.14)`): `1px` translucent bone seam used for structural dividers, card/panel borders, resting secondary buttons, and bar tracks.

### Named Rules
**The One Lamp Rule.** Reserve filled `gilt` (`#e2b45c`) for at most one primary call-to-action per view or modal so the player's eye lands immediately on the intended action (`Play`, `Add your mods`, `Use this folder`).
**The Mist-Not-Red Rule.** Never introduce red for form errors, launch failures, toasts, or destructive buttons; errors and destructive controls always use `miasma` (`#9daf95`) and `miasma-deep` (`#5e6f5a`), while `ember` (`#e0685c`) stays confined solely to `Server offline`.

## Typography

**Display / Body / Label-Mono / Console Fonts:** `IM FELL English` (bundled regular + italic) gives headings old-book gravity; `Alegreya Sans` (bundled 400, 500, 700) carries warm, legible desktop UI copy; `Geist Mono` (bundled 400, 500, 700) keeps sizes, versions, RAM ticks, and file paths crisply aligned; `IosevkaTerm NF` (bundled 400, 700) packs dense live Minecraft logs cleanly into the console viewport.

### Hierarchy
- **Hero** (`IM FELL English`, 400, `72px`, `0.95` line-height / `68.4px`): Exclusive to the Play screen `"Lampas 2"` title, with `"2"` set italic in `gilt-bright` (`#f0cb7e`).
- **Page Title** (`IM FELL English`, 400, `32px`, `1.1` line-height / `35.2px`): Top-left view headers on Mods, Resource packs, Logs, and Settings.
- **Modal Title** (`IM FELL English`, 400, `26px`, `1.15` line-height): Confirmation and setup dialog headings.
- **Card Heading** (`IM FELL English`, 400, `22px`, `1.2` line-height): Settings card titles (`Game`, `Storage`, `Something not working?`, `Remove game files`, `Advanced`, `About`). Titlebar app brand uses `16px`.
- **Navigation & Primary Action** (`Alegreya Sans`, 400 for nav / 500 for primary CTA, `15px`, `1.35` line-height): Sidebar links, server presence status line, and primary buttons.
- **Body & Controls** (`Alegreya Sans`, 400 for prose and tabs / 500 for secondary & danger buttons, `14px`, `1.45` line-height): Setting labels, descriptions, modal copy, filter tabs, and standard buttons.
- **Help & Toast Copy** (`Alegreya Sans`, 400, `13px`, `1.5` line-height / `19.5px`): Supporting setting explanations, toast notifications, and secondary inline status notes.
- **Micro Labels** (`Alegreya Sans`, 400, `11px`, `1.35` line-height): Quiet uppercase metadata (`MEMORY`, `FOLDER`, `FROM`, `TO`, `REFERENCE ID`, role badges) in `ash` (`#a49db0`).
- **Technical Data** (`Geist Mono`, 400 / 500, `13px` standard / `12px` compact / `11px` badges & ticks): File paths, RAM readout (`8 GB`), storage totals (`16.9 GB`), folder sizes, share percentages, and version badges. Uploaded diagnostic reference IDs scale up to `22px` medium in `gilt-bright`.
- **Console Stream** (`IosevkaTerm NF`, 400 / 700, `12px`, `1.5` line-height): Virtualized live Minecraft log lines.

### Named Rules
**The Quiet Data Rule.** Keep `Geist Mono` strictly for measurable values, paths, folder names, versions, and IDs—never use monospace as decorative UI chrome or for prose sentences.

## Layout

- **Window shell:** Default `1180px × 800px` desktop window with a `1100px × 600px` minimum bound (clamped gracefully on smaller displays).
- **Fixed chrome:** Top custom titlebar is `38px` tall (`vault-deep`) with `40px`-wide window controls on the right; left navigation sidebar is fixed at `230px` wide (`vault`, `28px` top / `20px` side & bottom padding) separated by a `1px` `hairline` right border.
- **Content viewport:** Flexible main pane (`flex_1`, `min_w_0`, `min_h_0`) with `36px` horizontal padding, `28px` top padding (`16px` bottom on scrollable views), and `16px` (`gap_4`) vertical rhythm between header and cards.
- **Page headers:** Pinned above scrollable content on Settings and Resource packs with `20px` bottom padding and a `1px` `hairline` rule.
- **Cards & spacing rhythm:** Settings cards use `24px` horizontal and `20px` vertical padding (`gap_4` / `gap_3` internally); internal setting rows separate via `12px` top padding and a `1px` `hairline` top rule. Full-width interactive rows inside the Storage card keep `24px` side padding so icons, bars, and percentages align flush with the card header and `Refresh` button.
- **Modals & scrollbars:** Centered overlays cap width at `540px` (`560px` for Diagnostics) with `24px` padding (`p_6`). Virtualized and scrollable panes draw a flat `6px` `dusk` (`#3b2a4f`) scrollbar thumb on the right edge with `12px` right gutter clearance.

## Elevation & Depth

Lampas Launcher uses **flat stepped tonal layering** with **no drop shadows**. Depth comes from contrasting dark violet-stone fills and `1px` translucent `hairline` seams:

1. **Recessed (`vault-deep`, `#0d0a18`):** Titlebar, text inputs, log console well, progress/slider/storage bar tracks, and inset reference blocks inside modals.
2. **Base Canvas (`vault`, `#141026`):** Main viewport background, sidebar rail, read-only path display, toggle switch tracks.
3. **Raised Surface (`dusk-raised`, `#2a1f3b`):** Cards, mod/resource panels, modal dialogs, and floating toasts—always bounded by a `1px` `hairline` border.
4. **Interactive Highlight (`dusk`, `#3b2a4f`):** Scrollbar thumbs, Play hero horizon gradient floor, avatar fallback circles, and hovered console toolbar buttons.

### Shadow Vocabulary
- **none** (`none`): Every surface, card, button, modal, and toast is completely shadow-free. Modals separate from underlying content via a translucent dark backdrop scrim and `1px` `hairline` frame rather than elevation blur.

### Named Rules
**The Zero-Shadow Seam Rule.** Never add `box-shadow`, glow halos, or `backdrop-filter` blur to fake elevation; step surfaces between `vault-deep`, `vault`, and `dusk-raised` and frame boundaries with a `1px` `hairline` (`rgba(236, 230, 218, 0.14)`).

## Shapes

- **Razor-sharp architectural rectangles (`0px` radius):** Every card, button, text input, modal, toast, tab, badge, drop zone, toggle switch, slider thumb, and progress/storage bar uses strictly square `0px` corners.
- **Circular exceptions (`9999px` radius):** Reserved exclusively for `8px` server/busy status dots and `26px`–`32px` circular player avatars.
- **Line vocabulary:**
  - `1px solid` `hairline` for standard containers, resting secondary buttons, inputs, and bar tracks.
  - `1px dashed` `hairline` (turning `gilt` on hover/drag-over) for `.jar` and `.zip` drag-and-drop banners.
  - `1px solid` left border in `gilt` for the active sidebar navigation item.
  - `2px solid` bottom border in `gilt` for active horizontal filter and channel tabs.
  - `2px solid` left border for callout blocks: `gilt` at 60% opacity on the sidebar update card, `miasma` on launch errors and toasts.

## Components

### Primary Button
Authoritative lamplight fill for the single most important action in a view or modal.
- **Anatomy:** Sharp `0px` rectangle, `36px` height, `0px 18px` horizontal padding (`15px` `Alegreya Sans` Medium), `gilt` (`#e2b45c`) fill with `vault` (`#141026`) text and optional `14px` leading icon (`8px` gap).
- **Play Hero Variant:** Scales to `52px` height and `0px 40px` padding on the Play screen (`16px` Medium).
- **States:** Hover brightens to `gilt-bright` (`#f0cb7e`); active dims to `90%` opacity; busy drops to `72%` opacity with an `8px` pulsing `vault` ring (`busy_dot`) and progress verb (`"Saving…"` / `"Adding…"`); disabled drops to `45%` opacity with default cursor.

### Secondary Button
Quiet architectural outline control for routine actions (`Open`, `Move…`, `Refresh`, `Repair game files`, `Cancel`).
- **Anatomy:** Sharp `0px` rectangle, `36px` height, `0px 16px` padding (`14px` `Alegreya Sans` Medium), transparent fill, `1px` `hairline` border, `bone` (`#ece6da`) text and optional `14px` icon.
- **States:** Hover shifts border to `rgba(226, 180, 92, 0.60)` and text to `gilt-bright`; active fills with `vault`; busy shows `72%` opacity + `8px` `bone` `busy_dot`; disabled shows `45%` opacity.

### Destructive / Mist Button
Restrained sage-mist warning control for stopping Minecraft or removing files (`Stop`, `Remove game files…`, `Remove files`).
- **Anatomy:** Sharp `0px` rectangle, `36px` height (`52px` next to Play), `0px 16px` padding (`14px` `Alegreya Sans` Medium), `rgba(20, 16, 38, 0.35)` tint, `1px` `miasma-deep` (`#5e6f5a`) border, `miasma` (`#9daf95`) text.
- **States:** Hover inverts to solid `miasma` fill and border with `vault-deep` (`#0d0a18`) text; active dims to `90%`; busy shows `72%` opacity + `miasma` `busy_dot`; disabled shows `45%` opacity.

### Text Input (`MarahaTextInput`)
Recessed single-line field for search, folder paths, JVM flags, and Portal URL.
- **Anatomy:** Sharp `0px` rectangle, `36px` height, `0px 12px` padding, `vault-deep` (`#0d0a18`) fill, `1px` `hairline` border, `bone` text (`13px` `Geist Mono`, or `14px` `Alegreya Sans` for mod search), `ash` placeholder.
- **States:** Focus switches border to solid `gilt` (`#e2b45c`), draws a `1.5px` `gilt` caret, and highlights selections in `rgba(226, 180, 92, 0.30)`. Validation errors print below in `miasma`.

### Cards & Surface Panels
Flat structural containers for Settings sections, Mod/Resource lists, and Modals.
- **Anatomy:** `dusk-raised` (`#2a1f3b`) fill, `1px` `hairline` border, `0px` radius, `20px 24px` padding (`16px` on list panels, `24px` on modals). Never nest a card inside a card; use `1px` `hairline` dividers or recessed `vault-deep` wells instead.

### Navigation Rail & Underline Tabs
Quiet text-first navigation anchored by thin gilt indicator rules.
- **Sidebar Nav Item:** `14px` left padding, `7px` vertical padding, `12px` gap between `16px` monochrome SVG icon and `15px` `Alegreya Sans` label, `1px` transparent left rail (`gilt` when active). Resting text/icon is `ash`; hover raises text to `bone`; active shows `bone` text, `gilt` icon, and `1px` `gilt` left border.
- **Filter & Channel Tabs:** Inline `14px` `Alegreya Sans` labels above a shared `1px` `hairline` track, with a `2px` bottom `gilt` underline and `bone` label on the active tab (`ash` inactive, `bone` on hover).

### Toggle Switch
Compact mechanical square toggle for binary Settings rows.
- **Anatomy:** `34px × 18px` `vault` (`#141026`) track, `2px` inner padding, `12px × 12px` square thumb (`0px` radius).
- **States:** Off uses `rgba(236, 230, 218, 0.24)` border and left-aligned `ash` thumb; On uses `rgba(226, 180, 92, 0.60)` border and right-aligned `gilt` thumb; hover highlights border to gilt; pending dims to `60%`, globally locked dims to `45%`.

### RAM Slider (`RamSlider`)
Linear 2–16 GB selector with clickable monospace tick marks (`2 GB`, `4 GB`, `8 GB`, `12 GB`, `16 GB`).
- **Anatomy:** `6px` `vault-deep` track with `1px` `hairline` border, `4px` `gilt` progress fill, and `16px × 16px` square `gilt` thumb with `1px` `vault-deep` outline. Disabled state drops opacity to `45%`.

### Progress & Storage Breakdown Bars
Measured horizontal bars for pack sync, folder moves, and on-demand game-folder storage inspection.
- **Progress Bar:** `4px`–`6px` `vault-deep` track (`1px` `hairline` border on modals) with `gilt` fill; indeterminate sweeps a `30%`-wide `gilt` band over `1350ms` ease-in-out (or breathes opacity over `1800ms` under reduced motion).
- **Storage Card & Folder Rows:** Compact single-row header before scanning; clicking **Refresh** expands into 5 skeleton rows while scanning, then displays `total` size inline (`15px` `Geist Mono` Medium + `13px` `ash` `"total"`) above the top 5 largest subfolders. Each clickable row spans full card width (`24px` horizontal padding, `7px` vertical padding, `rgba(20, 16, 38, 0.50)` hover wash), pairs a `13px` folder SVG icon (`gilt` for #1, `ash` for #2–#5) + `Geist Mono` folder name + right-aligned size & share percentage above a `6px` `vault-deep` bar (`100%` `gilt` for #1, `70%` `rgba(226, 180, 92, 0.70)` for #2–#5, `1.5%` minimum visible sliver for non-zero entries), followed by a hairline footer summarizing remaining folders and loose files.

### Modals & Toasts
- **Modals:** `dusk-raised` `540px`–`560px` dialog with `26px` `IM FELL English` heading, recessed `vault-deep` path/reference wells, and a `1px` `hairline` footer holding right-aligned actions.
- **Toasts:** Bottom-right `320px`-wide `dusk-raised` stack (`20px` inset, `8px` gap) with `2px` `miasma` left border, `13px` `bone` copy, click-to-dismiss, and 3.5s auto-dismiss.

## Do's and Don'ts

### Do:
- **Do** step surfaces strictly through `vault-deep` (`#0d0a18`), `vault` (`#141026`), `dusk-raised` (`#2a1f3b`), and `dusk` (`#3b2a4f`) separated by `1px` `hairline` (`rgba(236, 230, 218, 0.14)`) seams.
- **Do** keep corners sharp (`0px`) on every card, button, input, toggle, bar, modal, and toast, reserving `9999px` strictly for `8px` dots and circular avatars.
- **Do** limit filled `gilt` (`#e2b45c`) to one primary call-to-action per screen or dialog.
- **Do** style errors, warnings, and destructive controls with `miasma` (`#9daf95`) and `miasma-deep` (`#5e6f5a`).
- **Do** provide explicit default, hover, active, busy (`busy_dot` + progress verb), disabled (`45%` opacity), empty, and error states on every interactive control.
- **Do** honor `prefers_reduced_motion()` (`SPI_GETCLIENTAREAANIMATION` and `LAMPAS_REDUCED_MOTION`) on every animation, falling back to static indicators or slow opacity breathing.
- **Do** use bundled SVG icons (`assets/icons/*.svg`) tinted to `BONE`, `ASH`, `GILT`, or `VAULT` rather than emoji or Unicode icon substitutes.

### Don't:
- **Don't** add drop shadows, colored glow halos, glassmorphism `backdrop-filter` blur, or rounded pill buttons anywhere in the launcher.
- **Don't** use red or `ember` (`#e0685c`) for validation errors, crash banners, toasts, or delete buttons; `ember` is restricted solely to `Server offline`.
- **Don't** nest `dusk-raised` cards inside another card; use `1px` `hairline` dividers or recessed `vault-deep` wells for inner structure.
- **Don't** add decorative or looping ambient motion to Operate screens (`Mods`, `Resource packs`, `Logs`, `Settings`); keep atmospheric mist strictly on the Play hero.
- **Don't** use `IM FELL English` for form labels, buttons, or tabular data, and don't use `Geist Mono` for prose descriptions.
- **Don't** run unprompted heavy disk scans or external font requests; bundle all fonts in `assets/fonts/` and gate storage scans behind explicit user clicks.
