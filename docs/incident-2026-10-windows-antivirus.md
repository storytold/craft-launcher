# Incident: antivirus flagged ArtCraft Launcher during Update all on Windows

Status (2026-12-03): the Update all route is reverted (#1077) and released in v0.11.1. No install,
update or downgrade on this branch starts PowerShell (#1082 and the signed helper), and the pinned
craft-update no longer does either (craft-libs#465). One later, unrelated check still starts a
hidden, non-elevated PowerShell: Nightly build signature checks. No test has confirmed that the
revert stops the detection. See [Still open](#still-open).

## Summary

Since v0.10.0, updating two or more all-users apps together normally ran installers through a hidden,
elevated PowerShell with a Base64 script. Users soon reported antivirus flags during Update all.
Kaspersky's report in #1045 shows a behavioural `PDM:Trojan.Win32.Generic` detection. It killed
and deleted `artcraft-launcher.exe` and removed its shortcut and registry entry, and the reporter
had to reinstall ArtCraft Launcher and every app.

Nothing found so far suggests malicious intent: this code only ran `msiexec` on packages checked
against their release checksums, and Windows still showed a permission prompt. The route is treated
as the cause because the evidence below points to it, not because the detection has been reproduced.

## What triggered it

#974 added one permission prompt for an Update all of all-users apps. For two or more apps, unless
the batch was too long or PowerShell could not start (each app then got its own `msiexec` prompt),
ArtCraft Launcher:

1. started a hidden `powershell.exe`;
2. asked for elevation with `Start-Process -Verb RunAs -WindowStyle Hidden`;
3. ran a script passed as `-EncodedCommand`;
4. ran `msiexec` from that script on packages in a user-writable folder.

Each step had a reason, but together they match a common malware pattern. A single app kept going
straight to `msiexec`, without PowerShell. All-users downgrades (`46cffe6`, in #1007) reuse the
same elevated script code.

## Timeline (UTC)

| When | What |
|---|---|
| Oct 29 04:05 | #974 merged |
| Oct 29 19:47 | v0.10.0 released, the first release with this route |
| Oct 29 22:41 | #1027: antivirus flags Update all, but updating one at a time is fine |
| Oct 30 06:54 | #1042: antivirus removes files during Update all |
| Oct 30 09:27 | #1045: Kaspersky reports a Trojan during Update all |
| Oct 31 03:48 | v0.11.0 published, still with this route; later revoked |
| Oct 31 05:31 | #1077 merged, reverting #974 |
| Oct 31 06:25 | v0.11.1 released with #1077 |

## Evidence

Pointing to this route:

- The Update all reports began about three hours after v0.10.0 was released.
- #1027 separates the two routes: one at a time works, and Update all gets flagged.
- The #1045 detection is behavioural, so it depends on what ArtCraft Launcher does when it runs.

Not established:

- The detection has not been reproduced on a machine under our control, before or after the revert.
- The reports in #1027 and #1042 do not name a detection, so they may not share the #1045 cause.

The Avast `FileRepMalware` flag in #251 predates this route and is a separate reputation flag.

## File scans didn't detect this

On 2026-10-31, no VirusTotal engine flagged these builds, and Kaspersky's engine showed
`undetected` on all of them:

| Build | Has the route | Malicious / suspicious | Source |
|---|---|---|---|
| v0.9.0 MSI | No | 0 / 0 | Existing report |
| v0.9.0 zip | No | 0 / 0 | Existing report |
| v0.10.0 MSI | Yes | 0 / 0 | Existing report |
| v0.11.0 MSI | Yes | 0 / 0 | Existing report |
| v0.11.0 zip | Yes | 0 / 0 | New scan |

VirusTotal's sandbox run of the v0.11.0 MSI shows no PowerShell, because the route needs two or
more outdated all-users apps and someone to accept the prompt. These clean scans therefore say
little about this kind of detection, and neither our Windows CI nor these VirusTotal results flagged
the route.

## What changed

- #1077 reverts #974, so each all-users update runs `msiexec` directly again. This brings back one
  permission prompt per app.
- v0.11.0 was revoked. v0.11.1 ships #1077, so Update all no longer starts PowerShell. Its
  all-users downgrades still do, until the change below is released.
- #1076, an alternative that also removed the downgrade route, was closed in favour of #1077.
- #1082: `msi_context.rs` ran a hidden, non-elevated PowerShell lookup on MSI updates. It now
  reads Windows Installer's own registration keys for this account and the machine instead, so no
  update through the launcher's own install code starts PowerShell.
- All-users downgrades: replaced by a signed helper (`install/elevated.rs`): the launcher starts
  `artcraft-launcher-helper.exe`, installed beside it, elevated, so the one prompt names ArtCraft
  Launcher. The helper is a small separate program that imports no graphics code and limits every
  DLL load to System32 before it does anything else, so a DLL planted in the launcher's per-user
  folder is never loaded elevated. The job travels on the helper's command line, not in a file. The
  helper checks each package's SHA-256 and Authenticode
  publisher and requires a successful cached revocation check before any installed copy is
  removed. Unknown status refuses with an explanation; a usable cached result still works offline.
  It copies the packages into a new folder under `Program Files\ArtCraft`, where ordinary accounts can
  read but not add, change or delete files, installs only into a folder the app is already
  registered in for all users, and runs `msiexec` directly. No PowerShell, script or encoded
  command remains in the downgrade path. Not yet released, and not yet run against behavioural
  antivirus (see Confirmation).

## Still open

- **Nightly signature check (#1643, not this incident's route):** before a Nightly build is
  installed, `crates/native/src/nightly_signing.rs` runs System32 `powershell.exe -Command` with a
  fixed, readable script to read the file's Authenticode signature. It is not elevated and nothing
  is encoded, but the window is hidden (`CREATE_NO_WINDOW`), which is the pattern behavioural
  antivirus flagged here. A native `WinVerifyTrust` check, like the signed helper's, would remove
  it. Tracked separately, not in #1080.
- **The one-prompt batch route (#1083, #2079):** "Update all" asks once for a batch of all-users
  apps. #1083 did that by elevating the launcher's own exe on a manifest in the downloads folder,
  which let whoever wrote the manifest choose the install folder (#2079). The batch now runs in the
  signed helper (`crates/native/src/install/elevated_batch.rs`): the job is on the command line and
  names no folder. The helper updates an app in the folder the machine's registry records for it,
  and a new install goes to its package's default folder. It owes the confirmation test below
  before it ships in a release.
- **Confirmation:** test on a Windows VM with Kaspersky and behaviour detection on. Run Update all
  with two or more outdated all-users apps on an affected build, then on a build with #1077. The
  test only counts if the affected build reproduces the flag.
  #1077 installs one app at a time, so also run it on a build with the helper batch and check that
  one prompt, naming ArtCraft Launcher, covers every app and that nothing is flagged.
- **Affected users:** the revert does not repair installs the antivirus has already damaged. The
  "isn't where it was installed" errors are tracked in #993.

## For next time

- Don't start hidden, elevated or encoded PowerShell from ArtCraft Launcher. Prefer one prompt per app
  to a script that behaves like malware. Bringing back a single prompt needs a different design,
  such as a signed helper.
- Before releasing a change to how Windows installs run, try it on a machine with behavioural
  antivirus on. File scans and CI didn't show this problem.
