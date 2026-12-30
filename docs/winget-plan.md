# Plan: WinGet as the Windows install channel

_Implements [winget-spec.md](winget-spec.md). Steps run in order; each lists its repo, PRs, check and done-when. #565 step numbers in brackets._

## 1. RFC-0102 (craft-contrib)

- PR: storytold/craft-contrib#102 adds `standards/processes.md` and links it from shared rule 20 (spec req. 1). Maintainer sign-off.
- The RFC's transition clause lets the launcher's existing violations stay while each has an open issue; steps 5 and 6 close them.
- At merge, open the launcher issues for the RFC's three transition items (`msi_batch.rs`/`msi_downgrade.rs`, `msi_session.rs`, `nightly_signing.rs`) and link them from the RFC.
- Done when merged and each app's synced AGENTS.md carries it.

## 2. Lint and release gate (craft-common-actions) [13]

- Merge storytold/craft-common-actions#133 after fixing its P3s (docs say x64 only; no x86).
- PR storytold/craft-common-actions#485: `actions/msi-lint`, run in `release.yml`'s Windows job after packaging (`packaging-lint.yml` runs on Linux and never sees an MSI). It reads `CustomAction`, `Property`, `File` and the search tables through the WindowsInstaller COM object (CI only, never shipped) and fails on a script custom action (JScript/VBScript), or an action whose `Source` (resolved through `Binary`, `File`, `Property` or a search), `Target` or property values (with `[#File]` read as the file's name) name a script host, a script file or `%ComSpec%` (spec req. 3).
- PR: `release.yml` creates the release as a draft and publishes it only after the lint and the Windows jobs pass (req. 4).
- Check: synthetic test MSIs (`test-msi-lint.yml`): a clean MSI that uses `WixShellExec` like the apps passes; MSIs with a script action, PdfCraft 0.23.0's type-34 pattern, `[SystemFolder]cmd.exe`, a batch file, a type-2 program from a `Binary` row, a type-50 PowerShell action whose arguments don't name it, one filled by a registry search, a type-51 command line, and `WixShellExec` pointed through `[#File]` at an installed `.cmd` each fail.
- Check (done 2026-12-05): a mirror of the lint's rules on the real release MSIs fails PdfCraft 0.23.0 and passes every app's latest x64 MSI, so turning the lint on breaks no caller.
- Done when every caller of the shared release workflow runs the lint; `windows-launch-check` stays per-app opt-in until each app's step-12 fix ships.

## 3. App MSIs (each app repo)

- One PR per app: turn on `windows-launch-check`; for the five `perMachine` apps listed below, also `perUserOrMachine` (req. 2). No `AllowDowngrades` change: downgrades uninstall and then install (spec Q8).
- Audit of `main` and the latest releases, 2026-12-05:
  - every app `.wxs` is WiX v4;
  - `Scope="perMachine"`, to change to `perUserOrMachine`: Craft Anything, LoopCraft, MaterialCraft, StencilCraft, TextureCraft; the other 14 apps already use `perUserOrMachine`;
  - every custom action is WiX's `WixShellExec`/`WixUnelevatedShellExec` (start the app after install), so no script host;
  - no x64 exe imports the CRT DLLs (static CRT already), so no CRT change.
- Release each app. PdfCraft's release supersedes 0.23.0, also in winget-pkgs (bot PR #493004).
- Check: an existing per-user copy upgrades in place to the dual-purpose MSI with `MSIINSTALLPERUSER=1`.
- Done when every app has `windows-launch-check` on, and its latest release passed the lint and the check before it was published (spec req. 4).

## 4. Manifests and housekeeping (winget-pkgs, SpecterShell) [1, 2, 3]

- Agree with SpecterShell the bot fields in spec req. 6–8; remove ArtCraft's `.exe`; fix DesignCraft's product codes.
- Comment on the obsolete/duplicate PRs and ask moderators to close them (req. 10).
- Check: `winget show --id ArtCraft.<App> --exact` shows both scopes; `winget install --scope machine` lands in `Program Files\ArtCraft`.
- Done when every published package carries the fields for two consecutive bot releases.

## 5. Launcher drives WinGet (craft-launcher) [4–9; 6 ships with or after 9]

1. Rebase #1080 (helper), which tracks RFC-0102's transition items for `msi_batch.rs` and `msi_session.rs`. Fix its P2s: unsafe exception moves to AGENTS.md `## This repository` with maintainer sign-off; `msi_session.rs`'s self-elevation folds into the helper. Delete `msi_batch.rs`'s PowerShell route (req. 11).
2. `crates/native/src/winget.rs` (storytold/craft-launcher#1839): availability with a reason (WinGet 1.6 or newer, where `--skip-dependencies` first exists; D4 says 1.5), exit code → D4 action, and the command lines of req. 12, including the two-call downgrade. Unit tests for the mapping and arguments. Finding and verifying `winget.exe` comes with the helper (#1080), and app → ID with the catalog's `winget_id` (#565 step 4).
3. Helper runs the WinGet calls and the `msiexec` fallback; nightlies use the fallback route (req. 14, 17).
4. UI: indeterminate progress and per-app results (req. 15).
5. Catalog `winget_id`, ownership record, adoption, D10 health check, craft-update stepping aside: #565 steps 4–7 as written.
- Check: #565 step 10 matrix plus the spec's acceptance list.
- Done when the spec's PowerShell grep finds only `nightly_signing.rs` (step 6) and the matrix passes.

## 6. Follow-up tickets (craft-launcher)

- Claude Desktop restart without PowerShell (req. 19): done in #1673.
- Fix the native Authenticode check (req. 20, needs the rule-13 exception) under the issue opened in step 1.
- Done when that issue is closed; the rollout isn't done before then.

## Tracking

- Update #565's tracking block and checklist with each merge; link this plan and the spec from its "Where to find things" table.
