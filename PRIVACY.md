# Your privacy in Lampas Launcher

This notice explains what Lampas Launcher stores on your computer and shares when you use it. Minecraft and individual mods may collect or share information separately.

## What connects to the internet

The launcher contacts Lampas Portal to sign you in, refresh your session, check pack versions and show server status. Signing in opens your browser and returns the result to the launcher on your computer.

Installing or repairing a pack also downloads files from Minecraft, Fabric and approved pack download providers. Those providers can see your IP address, which files you request and when you request them. Public file downloads do not receive your Lampas Portal credentials or cookies.

Copies installed from GitHub Releases check GitHub every few hours for a newer launcher version, and copies installed from the Microsoft Store check Microsoft's public Store Display Catalog every few hours to see whether a newer version is live. The provider can see your IP address and when the check happens; neither request carries account information.

**External avatars and mod images are on by default.** You can turn them off in Settings; the launcher then uses initials and placeholders. While they are enabled, the launcher fetches your player skin from Mojang (`sessionserver.mojang.com` and `textures.minecraft.net`) by Minecraft UUID to render your avatar locally, and loads mod icons from approved image providers. Those services receive your IP address and request timing, and Mojang receives your Minecraft UUID. The launcher temporarily caches these images in memory. Disabling the setting or logging out clears that cache and cancels pending requests.

**Discord Rich Presence is off by default.** If you enable **Share activity on Discord** in Settings, the launcher communicates locally with the Discord desktop app on your computer (over a Windows named pipe or Linux Unix socket) using the Lampas Discord application ID (`1507103933326295050`). It shares your launcher status, server online count, and spoiler-safe in-game context (dimension, region, World Tier, and party size when on Lampas; only generic multiplayer status on other servers). The launcher never contacts Discord servers directly, never reads or stores Discord credentials, and clears your Discord activity immediately when you turn the setting off, log out, or close the launcher.

**Diagnostic uploads are strictly user-initiated.** The launcher never uploads logs or system information automatically. Only after you open the Diagnostics dialog, check the explicit confirmation box while signed in, and click **Send to staff** does the launcher upload a redacted diagnostic `.zip` bundle to Lampas Portal under your signed-in account. Uploaded bundles are visible only to Lampas staff for troubleshooting and are automatically deleted after 14 days. You can also save the redacted `.zip` bundle locally to review it yourself without contacting the internet.

## What stays on your computer

The launcher stores settings and saved sign-ins in its application data folder, separately from your game files. Settings are saved in `config.json`; protected sign-ins are saved in `credentials.enc`.

Windows protects saved sign-ins through the operating system. Linux uses the system keyring when it is available. If protected storage reports that it cannot be used, your sign-in stays in memory for that session and is lost when you exit. The launcher does not save an unprotected copy instead.

A locked Linux keyring may show a system unlock prompt. You may need to unlock the keyring before the launcher can continue.

## Logs and diagnostics

Launcher logs stay in the application's `logs` folder. There is no automatic diagnostic upload. The launcher keeps up to three log files, each limited to about 5 MB, and removes files older than seven days when it starts or rotates its logs.

Logs record events such as update results and connection failures. Normal logging omits account profiles, settings values and request or response bodies. The launcher removes recognized credentials and sensitive URL details before displaying or saving messages, and drops excessively long process-output lines.

This filtering cannot recognize every possible secret or everything a mod might print. Check logs before sharing them. Minecraft and mod logs, crash reports, saves and screenshots have separate storage and are not deleted by the launcher's log cleanup. Mods may also make their own network requests.

When you choose to create a diagnostic bundle, the launcher packages an allowlisted `metadata.json` (launcher version, OS, architecture, Store package flag, system RAM, allocated RAM, Java version and managed/custom source, GPU name, installed pack info, custom/disabled mod, shader and resource pack names, and non-sensitive boolean settings) together with bounded, redacted copies of `launcher.log`, Minecraft's `latest.log`, and up to three recent crash reports (`crash-*.txt` and `hs_err_pid*.log`). Diagnostic bundles never include your account profile, `config.json`, or `credentials.enc`. Before archiving, the launcher applies best-effort line-by-line redaction to remove `[CHAT]` lines, JVM `Environment Variables:` sections, recognized tokens and auth headers, OS usernames and home directory paths, and raw IP addresses.

Because automated redaction is best-effort, you can save the `.zip` bundle locally to inspect its contents before sharing it. If you instead confirm and click **Send to staff**, the bundle is uploaded only to Lampas Portal under your signed-in account, is visible only to Lampas staff, and is automatically deleted after 14 days.

## Logging out and upgrading

Logging out removes the launcher's active session and saved credentials, clears account information from the interface and clears cached external images. A pending sign-in or refresh cannot restore the session afterward. Your non-sensitive settings remain.

Logging out does not close a running Minecraft session or clear your browser's cookies. Minecraft needs an access token to start, and software running as your operating-system user may be able to read that live session information.

When upgrading from older versions, the launcher removes old, unprotected sign-in records and asks you to sign in again. Copies in old backups are not removed automatically.

For security concerns or help with recovery, see [Security](SECURITY.md).
