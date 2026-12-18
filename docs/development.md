# Development notes

Facts about the code that `AGENTS.md` summarises.

## Workspace map

```text
crates/
  core      artcraft-launcher-core      pure and wasm-safe: the app catalog, versions, GitHub
                                        release parsing, picking the right asset per platform
  native    artcraft-launcher-native    desktop only: HTTP, detecting installed apps, download,
                                        verify and install
  ui-egui   artcraft-launcher-ui-egui   the shared egui UI (desktop and web)
apps/
  artcraft-launcher                     desktop shell (eframe): window, tray icon, notifications
  artcraft-launcher-web                 the same UI in the browser (trunk; catalog and downloads only)
xtask/                                  cargo xtask ci | wasm | version | ico
packaging/                              macOS, Windows, Linux, FreeBSD and web packaging scripts
assets/app-icon/                        the launcher's own icon (master SVG, renders, tray icons)
assets/app-icons/                       the Craft apps' icons, copied from each app's repo
assets/fonts/                           Figtree (OFL-1.1) and font assets for packaging and tests
```

`core` depends on no other workspace crate and builds for `wasm32-unknown-unknown`. `native` uses `core`. `ui-egui` uses `core`, and `native` only behind `cfg(not(target_arch = "wasm32"))` or through a trait the desktop shell implements. Windows, tray icons and notifications are opened only in the apps. File-system, process and OS code is `cfg(not(target_arch = "wasm32"))`.

The product name in user-facing text is ArtCraft Launcher, and the suite is the Craft App Suite. Machine names stay lowercase: crates and binaries (`artcraft-launcher`, `artcraft-launcher-*`), file names, and the app id `ai.storyteller.artcraft-launcher`.

## Errors and tests

- Errors use each crate's error type and `?`. Production crate roots (`lib.rs`, each binary's `main.rs`, `xtask`) carry `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]`.
- Release parsing and asset picking in `core` are tested with real GitHub release JSON fixtures, small and committed under `crates/core/tests/fixtures/`.
- `artcraft-launcher-native`'s `test-support` feature (off by default) exposes `backend::test_support`, a real Developer Builds backend with an in-memory transport, so `ui-egui` tests (its only user, a non-wasm dev-dependency) are driven by events Native produces. Production, desktop and wasm builds never enable it.

## Look and feel

The launcher uses the design system's square corners, 1 px hairlines and Figtree typography. Colours come from `theme::Tokens`. Widgets live in `widgets.rs`.

Animations follow the OS: with Windows' "Animation effects" off, macOS' "Reduce motion" on, a Linux desktop's animations off or a browser's `prefers-reduced-motion`, nothing fades, wipes or glides (`Host::reduce_motion`, `crates/ui-egui/src/motion.rs`). Animations take their time from egui's `style.animation_time` or switch off on `LauncherUi::reduce_motion`. Progress bars and spinners keep moving.

## Languages

Every user-facing string goes through `crates/ui-egui/src/i18n`: `tl!("…")` for literals, `fmt` for `{placeholders}`, `tn` for counts. English in the code is the lookup key. Catalogs are the `*.tsv` files there. Product and app names (ArtCraft Launcher, Craft App Suite, PhotoCraft, ...) stay in English.

A CJK language is drawn with the system's own CJK font (`crates/ui-egui/src/cjk_font.rs`, desktop only; English where there is none). Georgian borrows the system's Georgian font the same way. On desktop the font stack is crates/ui-egui/src/ui_fonts.rs: it also loads a system font for any other script a visible character needs (Devanagari, Arabic, ...) when one is installed. The web build has no system fonts.

## Icons and brand assets

`ATTRIBUTION.md` has a row per bundled asset: path, title, author, source, licence. The ArtCraft name, logo and "A" mark in `docs/brand/` (the header logo and the tray icon) are trademarks, not MIT/Apache (`docs/brand/LICENSE-brand.txt`). The app icon and the tray icon are renders of the supplied "A" mark. `packaging/icons.sh` (needs `resvg`; runs on any OS) regenerates them. `assets/app-icons/` is copied from each app's repo (`assets/app-icon/hicolor/128x128/apps/ai.storyteller.<app>.png`).

## Offline builds

`crates/core/build.rs` fetches and verifies the signed catalog and app icons from getartcraft.com, and caches them under the Cargo target directory. For an offline or reproducible build, set `ARTCRAFT_CATALOG_DIR` to a pinned snapshot that includes the icons; see [releasing.md](releasing.md#signed-catalog-at-build-and-runtime).

## Previewing launcher UI changes

Run `cargo run -p artcraft-launcher -- --mock-state docs/mock-state.json` to open the shared UI at 1440 × 900 with the handoff's Stable app versions, transfers and notices. This session uses an in-memory app backend and temporary window settings. The fixture path can point to a modified copy for reviewing another state.

To compare the current design with ArtCraft Classic, open Settings → Appearance → Theme and select ArtCraft Classic. The preview resets when closed. To start a capture in Classic, set `settings.appearance.theme` to `"Classic"` in a copy of the fixture. The desktop launcher remembers the choice across launches.

Pass `--mock-route /settings/appearance` to select a route and `--mock-capture appearance.png` to save a PNG of the rendered window and exit. Capture mode requests a 1440 × 900 physical-pixel viewport at one pixel per UI point, including on Retina displays. The `goldenRoutes` array in the design handoff's `spec/acceptance-tests.json` lists all sixteen routes and reference PNGs.

Run `cargo xtask design-verify <handoff-directory> <capture-directory>` on a graphical desktop to exercise every route. The command builds the native launcher, uses the supplied fixture, writes a PNG per route and reports scores in `comparison.tsv`. For this check a pixel matches when all three RGB channels differ by at most two levels. A size mismatch or a route below the handoff's threshold fails the command.

## Measuring frame time

Set `ARTCRAFT_LAUNCHER_FRAME_LOG` to a file path before starting the desktop launcher and it writes a frame log there; without the variable nothing is measured or written. Use a release build (`cargo build --release -p artcraft-launcher`): a debug build is several times slower.

- About once a second: frames drawn, mean and longest frame time, and which code asked for the repaints. A still window that keeps drawing shows up here.
- `slow` lines: a frame over 4 ms, with what each of its passes drew (a page, Settings or Nightly) and the timed spans inside that pass.
- `event` lines: work that spans frames, such as a catalog request.

To time more code, wrap it in `crate::perf::span("name", || ...)` in `crates/ui-egui`. The log holds page names, timings and source lines only.
