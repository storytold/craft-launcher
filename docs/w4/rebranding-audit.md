# W4 rebranding — initial source audit

Baseline: 951e53bee841ebedf3820536d6247b8236784e4f (OpenW4 main, merge of storytold/main). Workspace version 0.20.7.

## Verified findings

| Area | Source | Decision |
|---|---|---|
| Workspace | Cargo.toml | Keep crate names and pinned dependencies for now; change repository metadata |
| Catalog generation | crates/core/build.rs | Build currently obtains verified ArtCraft catalog and icons; design a W4-controlled catalog before distribution |
| Runtime catalog | crates/core/src/hosted_catalog.rs, catalog.rs | Separate suite catalogs; retain validation; do not invent W4 endpoints or keys |
| Self update | crates/core/src/catalog.rs | Replace product-specific release references only once packages and identity are confirmed |
| Desktop | apps/artcraft-launcher/src/main.rs | Product window title, application ID, icon |
| Tray | apps/artcraft-launcher/src/tray.rs | Replace title, translated labels and mark |
| UI | crates/ui-egui/src/framework.rs, icons.rs, i18n/ | Product display identity, original W4 artwork, translation parity |
| Native instance | crates/native/src/single_instance.rs | Product-specific data namespace and instance coexistence; retain authentication safeguards |
| Packaging | packaging/, .github/workflows/ | Product-specific identifiers, installation scope, signing and artifact names |
| Dependencies | Cargo.toml | craft-libs, craft-ai-integrations, egui and winit pinned to upstream Git revisions; review separately |
| Trademark | docs/brand/LICENSE-brand.txt | Preserve notices; replace protected marks before modified distribution |
| Web | apps/artcraft-launcher-web | Apply same suite identity and catalog constraints |

## First changes
Repository documentation and metadata are W4-specific. Three product profiles define intended identity and catalog membership. They are not wired into runtime yet. No customer binaries have been built.

## Release gates
- Product-specific catalog and real release sources; no cross-suite entries.
- Each product can coexist and has unique app/installer identifiers and data paths.
- No upstream protected marks in distributable assets; legal notices preserved.
- Verify package authenticity with product trust configuration, without disabling upstream checks.
- Validate localization, install/open/update/uninstall and offline behavior on Windows first.
- Separate upstream sync from product release; no public releases from OpenW4.

## Open decisions
Actual application repository URLs, product signing identities, catalog service URL, finalized artwork and remaining provisional application names. Do not infer them from display names.

## Prototype visual change
Header uses assets/w4/mark.svg (original provisional mark); runtime catalog, installer and tray still retain upstream behavior and identity. This is deliberately not a release candidate.

## Validation
- Three product profile JSON files parsed and unique identities verified.
- SVG XML parsed.
- git diff --check succeeded.
- Rust 1.99 available; offline cargo check blocked by uncached upstream ecolor Git dependency. Default GNU toolchain has no rustfmt component.
- No remote writes: GitHub connection has pull permission only.

## Upstream comparison
- Upstream main inspected: d006fb2cc5f36ade3c51b8436afaff6f906dd340.
- git diff HEAD FETCH_HEAD reports no tracked content differences; no new upstream changes need filtration at this baseline.
- cargo +stable-x86_64-pc-windows-msvc fmt --all --check passed.
