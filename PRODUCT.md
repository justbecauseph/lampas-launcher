# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Primary audience: everyday Lampas SMP players, including non-technical players who want to install, sign in, and play Minecraft on Lampas without managing mod loaders, Java runtimes, mod files, or server addresses manually.

## Product Purpose

Lampas Launcher is the dedicated desktop Minecraft launcher for the Lampas SMP server (Lampas: The Last Resort 2). It exists so players can go from download to playing on the server in one click while staying matched to the server's mods, configs, and required resource packs.

Success means:
- **Zero-friction launch reliability:** players stay matched to the current server pack with managed Java 25 and automatic server join, without manual mod or runtime setup.
- **Self-service recovery:** built-in file repair, live logs, redacted diagnostic bundles, and on-demand game-folder storage inspection let players resolve common issues or give staff clean reports with fewer Discord support tickets.
- **Low resource footprint while playing:** minimal launcher memory use, tray and close-on-game-start modes, and no unprompted background disk churn while Minecraft runs.
- **Strict privacy and security posture:** OS-protected sign-in storage, opt-in integrations, explicit-consent redacted diagnostics, and allowlisted paths, URLs, and download origins.

## Positioning

Unlike general-purpose multi-instance Minecraft launchers (such as Prism, Modrinth App, or CurseForge), Lampas Launcher is purpose-built for a single server community: it pairs browser sign-in through Lampas Portal with managed pack reconciliation, safe config patching, managed Java 25, Microsoft Store distribution, and direct server entry—removing instance configuration completely.

## Operating Context

- **Runtime environment:** Native desktop application built in Rust with GPUI (`lampas-launcher-gpui` + `lampas-launcher-core`), running on Windows and Linux. (`## Platform` above uses `web` because Impeccable's platform enum reserves `ios`, `android`, and `adaptive` for mobile OS design systems.)
- **Distribution channels:**
  - Windows: Microsoft Store (MSIX package, Store-managed updates), NSIS setup installer, and portable `.exe` from GitHub Releases.
  - Linux: AppImage and `.tar.gz` archive from GitHub Releases.
- **Connected ecosystem:** Lampas Portal (browser OAuth sign-in, Minecraft account linking, pack channels/manifests, live server status, staff diagnostic uploads), Lampas Wiki (`wiki.lampas.town`), Minecraft/Mojang runtime and Fabric loader services, and optional local Discord desktop IPC for Rich Presence.
- **Typical player ritual:** Open launcher -> check online status and players -> press **Play** (launcher updates pack and Java if needed, launches Minecraft, and joins Lampas; optionally moves to tray or closes once Minecraft starts). Players revisit **Mods**, **Resource packs**, **Logs**, or **Settings** only when customizing optional packs, troubleshooting, moving folders, or freeing disk space.

## Capabilities and Constraints

### Confirmed capabilities
- **Play:** live server status and online player list, single primary **Play** / **Stop** action, progress reporting, and crash/repair recovery prompts.
- **Mods:** toggle optional pack mods, add/remove custom client mods (`.jar`) and shader packs (`.zip`), filter/search catalog, and trigger **Repair game files**.
- **Resource packs:** keep required server packs enabled automatically while letting players add, toggle, and remove their own packs without losing them across pack updates.
- **Logs & Diagnostics:** live filtered game log stream, log copy/open actions, and strictly user-initiated redacted diagnostic `.zip` export or Portal upload (explicit consent checkbox, 14-day retention).
- **Settings:** RAM allocation (2–16 GB, 8 GB default), game folder open/move, on-demand Storage breakdown (manual scan on **Refresh** click showing total size and top 5 largest subfolders with click-to-open), **Repair game files**, **Remove game files**, Discord Rich Presence (off by default), external avatars/mod icons toggle, close/minimize-to-tray lifecycle options, skip auto-join, and Advanced disclosure (Stable/Beta/Dev channels, no-sync toggle, custom Java arguments with unsafe-flag blocking, Portal URL override).

### Durable constraints
- **Strictly single-server Lampas SMP launcher:** never expand into a general multi-instance or multi-server launcher.
- **Plain-language player copy:** follow [docs/COPY-AUDIT.md](docs/COPY-AUDIT.md)—everyday terms ("game folder", "pack", "sign in / sign out"), sentence case for statuses, `…` instead of `...`, no exclamation marks or "Please", and no internal jargon (`sync`, `staging`, `JVM`, `checksums`, `relocation`, `runtime`, `credentials`, `portal`) in player-facing labels or errors.
- **Microsoft Store MSIX compatibility:** honor Store app-storage caveats (warn that uninstalling deletes default Store storage unless moved), respect Store-managed updates (no self-download override on Store builds), and require no unsafe elevation.
- **Desktop window & responsiveness:** support at least `1100×600` minimum window size cleanly across Windows and Linux DPI scales without clipping or horizontal overflow.
- **No unprompted heavy disk or network activity:** expensive local scans (such as game-folder storage sizing) run only on explicit user action; diagnostic uploads and Discord presence are opt-in/explicit-consent; external URLs, download redirects, symlinks/reparse points, and custom JVM flags are strictly validated.
- **Player data safety:** pack updates never overwrite worlds, screenshots, logs, or personal settings; destructive actions (**Remove game files**, folder move) confirm clearly before mutating disk state.

## Brand Commitments

- **Name:** Lampas Launcher (companion to Lampas SMP / Lampas: The Last Resort 2, set in Maraha).
- **Voice:** Calm, direct, plain-spoken, helpful—explains what is happening and what to do next in one short sentence without hype or technical jargon.
- **Legal & IP boundaries:** Source code is Apache-2.0 (`LICENSE`). Lampas names, logos, and artwork are reserved by the Lampas SMP team. Not an official Minecraft product; not approved by or associated with Mojang or Microsoft.

## Evidence on Hand

- Product overview, install channels, tab tour, and FAQ: [README.md](README.md)
- Privacy guarantees, network inventory, redaction scope, and storage boundaries: [PRIVACY.md](PRIVACY.md)
- Security model and reporting policy: [SECURITY.md](SECURITY.md)
- Player-facing voice and terminology rules: [docs/COPY-AUDIT.md](docs/COPY-AUDIT.md)
- Technical architecture and build/release process: [ARCHITECTURE.md](ARCHITECTURE.md)
- Live mock harness and screenshot benchmark: `lampas-launcher-gpui --mock` / `--smoke-benchmark`
- Brand assets in repo: `assets/lampas.ico`, `assets/lampas.png`, `assets/mist-slow.png`, `assets/mist-fast.png`, `assets/icons/*.svg`, `assets/fonts/`
- Not on hand (do not fabricate): user testimonials, external reviews, or player count claims beyond live Portal status.

## Product Principles

1. **One click to play, zero setup required:** every default should let a non-technical player install, sign in, and join Lampas without configuring files, Java, or server details.
2. **Disappear while playing:** keep memory low, stay out of the way in tray or closed once Minecraft launches, and never run unprompted heavy background disk scans.
3. **Self-service before support tickets:** make problems legible in plain English and pair every error or maintenance surface with a direct recovery action (repair, open folder, inspect storage, share redacted diagnostics).
4. **Safe and private by default:** protect sign-ins in OS storage, keep telemetry/presence/diagnostics opt-in or user-initiated, preserve player worlds across updates, and fail closed on unsafe paths, links, or flags.
5. **Plain player language everywhere:** name real actions and outcomes in everyday terms rather than exposing launcher internals.

## Accessibility & Inclusion

- **Reduced motion:** honor system reduced-motion preferences on Windows (`SPI_GETCLIENTAREAANIMATION`) and the `LAMPAS_REDUCED_MOTION` override across animations and busy indicators.
- **Keyboard & readable desktop UX:** maintain keyboard-usable controls, clear focus/hover/disabled/busy states, readable text and contrast at desktop viewing distances, and clean truncation/wrapping down to `1100×600`.
- **No formal WCAG audit target recorded yet** (open decision if a specific external compliance level is ever required).
