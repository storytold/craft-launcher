# Spec: WinGet as the Windows install channel

_Status: agreed 2026-11-30; the rule it relies on takes effect when RFC-0102 merges. Tracking issue: storytold/craft-libs#565. Decision record: [ADR 0003](adr/0003-winget-is-the-windows-install-channel.md). Plan: [winget-plan.md](winget-plan.md)._

## Goal

On Windows, WinGet installs, updates and downgrades every Craft app that ships an MSI, driven by the launcher. Where WinGet isn't usable, the launcher runs our MSI itself. Nothing in the install path runs a script host, a hidden window or an encoded command.

## Why now

PdfCraft 0.23.0's MSI ran hidden PowerShell that P/Invoked `shell32` after install, and Defender blocked it as malicious (fixed in storytold/pdfcraft#8791). The launcher's all-users downgrade still starts hidden, elevated PowerShell with an encoded script (`install.rs` → `msi_batch::outer_script`), the same pattern as the October antivirus incident ([incident-2026-10-windows-antivirus.md](incident-2026-10-windows-antivirus.md)). Moving installs to WinGet and the signed helper removes that route.

## Relation to #565

#565 holds the research and decisions D1–D10. This spec adopts them unchanged and settles its open questions:

| #565 | Answer |
|---|---|
| Q1 existing per-user copies | (c) new: each manifest also has a user-scope entry for the same MSI (`MSIINSTALLPERUSER=1`), so WinGet upgrades a copy in the scope it is in. New installs default to machine scope. |
| Q3 Group Policy | D4 as written: whole-machine disable → fallback; per-install block → stop. |
| Q5 launcher manifest | `RequireExplicitUpgrade: true` (D8). |
| Q6 dependencies | None through WinGet. Checked 2026-12-05: no exe in any app's latest x64 release imports `vcruntime140.dll`, `msvcp*` or the `api-ms-win-crt-*` DLLs, so the CRT is already static and `Microsoft.VCRedist` isn't needed. |
| Q7 trust on the WinGet path | WinGet's manifest SHA-256 plus winget-pkgs validation; no second Authenticode check on that path. The fallback keeps our checksum and publisher check. |
| Q8 downgrades | Neither (a) nor (b) as written: uninstall, then install the older version. WinGet's command line never moves an installed package to an older version: `install --version` on an installed copy becomes an upgrade with `allowDowngrade` false and exits 0x8A15002B (winget-cli `UpdateFlow`), so `AllowDowngrades` in the MSI wouldn't help. A WinGet-owned copy runs `winget uninstall` then `winget install --version` and stays WinGet-owned; a fallback copy uses the helper's uninstall-then-install route (storytold/craft-launcher#1080). No app MSI changes; a WinGet-owned copy can go back to any version winget-pkgs has. |

## Requirements

### Rule (craft-contrib)

1. `standards/processes.md`, linked from shared rule 20 (RFC-0102, storytold/craft-contrib#102): shipped code MUST NOT start a script host or pass an encoded command, and only `msiexec.exe`, a verified `winget.exe` or a signed helper named in `## This repository` may run elevated; an app or launcher never elevates itself.

### Packaging (each app repo, craft-common-actions)

2. Every app `.wxs` (not the launcher's, req. 8) is a dual-purpose package (`ALLUSERS=2`, e.g. `<Package Scope="perUserOrMachine">`), so one MSI installs in either scope. Checked 2026-12-05: 14 apps already use `perUserOrMachine`; Craft Anything, LoopCraft, MaterialCraft, StencilCraft and TextureCraft use `perMachine` and need the change (plan step 3). Windows Installer ignores `MSIINSTALLPERUSER=1` without it (req. 6).
3. craft-common-actions' packaging lint fails a release when an MSI:
   - has a script `CustomAction` (JScript or VBScript, whatever its source), or
   - has an executable `CustomAction` whose executable or arguments name a script host (`standards/processes.md` rule 1), a script file a host would open, or `%ComSpec%`. The executable comes from the action's `Source` (a `Binary` row, a `File` key, or a property such as type 50's, from the `Property` table or from a registry, file or folder search), so the lint checks `Source`, `Target`, property values and those searches.
4. A release is published only after the lint and `windows-launch-check` (storytold/craft-common-actions#133) pass; until then it stays a draft. The bot only sees published releases, so a failing build never reaches winget-pkgs. The launch check is per-app opt-in while each app's start-failure fix ships (#565 step 12); an app counts as meeting this requirement only once its check is on (plan step 3).

### Manifests (winget-pkgs, through SpecterShell's bot)

5. SpecterShell/Dumplings stays the submitter (D9). The fields below go into the bot's task configuration, agreed with SpecterShell, because the bot drops fields it doesn't know.
6. Every `ArtCraft.*` package:
   - machine entry: `Scope: machine`, `InstallerSwitches.Custom: ALLUSERS=1`, `ElevationRequirement: elevationRequired`;
   - user entry: `Scope: user`, `InstallerSwitches.Custom: MSIINSTALLPERUSER=1` (Q1 c); this works only on the dual-purpose MSI of req. 2;
   - `AppsAndFeaturesEntries` with the MSI's `ProductCode` and `UpgradeCode`.
7. `ArtCraft.ArtCraft` offers the MSI only (the per-user nullsoft `.exe`, publisher "artcraft", is removed). `ArtCraft.DesignCraft`'s product codes are corrected.
8. `ArtCraft.CraftLauncher` sets `RequireExplicitUpgrade: true` and has the user entry only. The launcher's MSI stays per-user (`Scope="perUser"`) and updates itself (D8), so req. 2 and req. 6's machine entry don't apply to it; the lint does.
9. Stable releases only. Nightlies never go to WinGet.
10. Obsolete and duplicate PRs (#565 "Status in winget-pkgs", including `ArtCraft.Artcraft` #457603) get a closing comment asking moderators to close them.

### Launcher (craft-launcher)

11. **Elevation:** only the signed helper (storytold/craft-launcher#1080) runs elevated, prompted once per batch (D1). It runs:
    - `winget.exe` from App Installer, located and signature-checked, never resolved from `PATH` (D1);
    - `msiexec.exe` for the fallback (D4) and for nightlies.
    The launcher never elevates itself: `msi_session.rs`'s self-elevation moves into the helper, and `msi_batch.rs`'s PowerShell route is deleted.
12. **Commands** (one exact-ID call per app, D1):
    - install / update: `winget install|upgrade --id <id> --exact --source winget --scope machine --skip-dependencies --silent --accept-package-agreements --accept-source-agreements`;
    - downgrade: `winget show --id <id> --exact --version <v> …` (so a version the source lacks removes nothing), then `winget uninstall --id <id> --exact --source winget --scope … --silent --accept-source-agreements`, then `winget install --id <id> --exact --version <v> …`; each step runs only if the one before succeeded. No `--force` and no unpinning (D2). If the install fails after the uninstall, the app is reported missing, with its data kept, and the launcher offers to install it again.
    - Per-user copies use `--scope user` and run unelevated (D6).
13. **Detection:** the existing registry/MSI detection stays the source of what is installed. `winget list` output is never parsed. Ownership is the recorded handover (D3).
14. **Fallback:** for a new copy or one the fallback already manages, when WinGet is unusable (D4's table: missing, older than 1.6, disabled machine-wide, source unreachable, or package not in the source), the helper runs our MSI with `msiexec`. A copy already handed to WinGet never falls back (D4, D7): when WinGet is unusable or refuses the operation, including a downgrade, the launcher leaves the copy as it is, or waits where D4 says wait, and tells the user why.
15. **Progress and errors:** an indeterminate progress indicator while WinGet runs; results come from exit codes mapped per D4, plus the installed version read back. No output parsing.
16. **Self-update:** the launcher keeps updating itself (D8); WinGet is for its first install.
17. **Nightlies:** install through the helper's `msiexec` route.
18. The rest of #565 steps 4–9 (catalog `winget_id`, ownership record, craft-update stepping aside, adoption, health check D10) is unchanged.

### Follow-ups (separate tickets, same rule)

The launcher's existing violations stay under RFC-0102's transition clause until these land; the rollout isn't done before they do (plan step 6).

19. Done: storytold/craft-launcher#1673 replaced the Claude Desktop restart's PowerShell with a native stop and `shell:AppsFolder\<AppID>` (`claude_desktop.rs`).
20. `nightly_signing.rs:407` checks Authenticode through hidden PowerShell: replace with `WinVerifyTrust` and the certificate-chain APIs, in a module named in AGENTS.md `## This repository` (rule 13), or a safe crate if one fits.

## Non-goals

- WinGet's COM API or PowerShell module (D1 keeps the CLI; COM is a later option).
- Our own submission bot, CLA or winget-pkgs fork (D9).
- WinGet upgrading the launcher (D8).
- Nightlies on WinGet.

## Acceptance

- #565 step 10's test matrix passes, plus:
  - an all-users downgrade on desktop WinGet and on LTSC (fallback) shows one UAC prompt and starts no PowerShell (Process Monitor or Sysmon trace attached to the PR);
  - an existing per-user copy upgrades in place through the user entry;
  - `elevationRequired` package installed through the elevated helper on a standard-user account with an admin's credentials;
  - a WinGet-owned copy downgrades to an older published version, stays WinGet-owned, and keeps its user data;
  - WinGet 1.5 is treated as too old (fallback), not as a failed install.
- The lint fails PdfCraft 0.23.0's MSI, fails a test MSI whose type-50 action runs PowerShell from its `Source` property with harmless arguments, and passes the fixed PdfCraft MSI. Checked 2026-12-05 with a mirror of the lint's rules on the real release MSIs: 0.23.0 fails on its PowerShell action, and every app's latest x64 MSI passes (storytold/craft-common-actions#485).
- `git grep -i 'powershell\.exe' -- crates/native/src ':!*tests*'` (non-test code that starts PowerShell) finds only `nightly_signing.rs` after plan step 5, and nothing after step 6 (the end state).
- macOS `osascript` and Linux `pkexec` scripts are out of this Windows scope; they follow RFC-0102's open question 2.

## Risks to verify

- SpecterShell may not take the user-scope entry or the custom switches; then D10 keeps the launcher on the fallback for that app.
- A downgrade has a gap between uninstall and install: if the install fails (network, source lag), the app is missing until it's installed again. User data stays, because an MSI uninstall removes only what the MSI installed.
- winget-pkgs' validator with `elevationRequired`: #565 notes FilmCraft failed with and without it for another reason; confirm on the first manifest.
