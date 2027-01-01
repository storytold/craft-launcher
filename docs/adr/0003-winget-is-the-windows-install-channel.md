# WinGet is the Windows install channel; only the signed helper elevates

On Windows the launcher installs, updates and downgrades Craft apps through WinGet (`winget.exe`, exact IDs, one call per app), and falls back to running our MSI with `msiexec` only where WinGet isn't usable. Anything that needs admin rights runs in one signed helper (storytold/craft-launcher#1080), elevated once per batch; the launcher never elevates itself, and nothing in the install path starts PowerShell or any other script host, hides a window or encodes a command. Two Defender incidents (the launcher's elevated PowerShell in October 2026, PdfCraft 0.23.0's MSI custom action in November 2026) came from that pattern, not from elevation as such.

These rules describe the target state. They hold once [the plan's](../winget-plan.md) steps 5 and 6 have shipped; until then `nightly_signing.rs` still checks signatures through PowerShell, under RFC-0102's transition clause. The launcher no longer elevates itself: all-users downgrades and install batches both run in the helper.

## Considered options

- **Keep our own installer only**: no dependency on winget-pkgs moderators or SpecterShell's bot, but we keep owning elevation, downgrades and update batching, and IT departments get no standard way to deploy the apps.
- **The launcher never elevates; WinGet and `msiexec` show their own prompts**: no privileged code of ours, but "Update all" shows one UAC prompt per app, and an unelevated launcher can't verify the `winget.exe` it runs as strongly as D1 requires.
- **WinGet's COM API instead of the CLI**: structured per-package results, but needs unsafe COM code under rule 13 for no gain the exit codes don't already give. Kept as a later option.
- **WinGet's PowerShell module**: rejected; it brings back the script host this decision removes.
- **Our own submission bot**: rejected while SpecterShell's bot submits every release (D9 in storytold/craft-libs#565).

## Consequences

- Release lag: a WinGet-owned copy waits for winget-pkgs (median about 3 hours, p90 about 3 days, from 26 merged bot PRs in #565's "Healthy packages") and shows the newer release as pending (D7).
- Manifest fields (machine scope, `ALLUSERS=1`, elevation, a user-scope entry) depend on SpecterShell's bot configuration. A package without them fails the D10 health check and stays on the fallback.
- A downgrade is two WinGet calls, uninstall and then install of the older version, because WinGet's command line never moves an installed package to an older version. Between the two the app isn't installed; if the install fails, the launcher reports it and offers to install again, and user data stays.
- The helper is the one place with elevated code and an unsafe exception; it gets maintainer review under rule 13.
- craft-common-actions' packaging lint rejects any MSI custom action that runs a script host, so the PdfCraft case can't ship again.
