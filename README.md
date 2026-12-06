# OpenW4 Launcher — integration base

> **Engineering preview. Not a customer release.** The runtime still contains upstream catalog, identifiers, branding and update sources. Do not distribute builds from this repository until the W4 release gates are met.

This repository, OpenW4/DO-Launcher, is the integration and filtering layer for the W4 launcher family, based on ArtCraft Launcher by the ArtCraft team.

| Product | Customer repository |
|---|---|
| Sigma Office | https://github.com/W4-SigmaOffice/SO-Launcher |
| Design Office | https://github.com/W4-DesignOffice/DO-Launcher |
| AE Office | https://github.com/W4-AEOffice/AEO-Launcher |

Upstream: https://github.com/storytold/craft-launcher

## Development workflow

Review upstream changes in OpenW4, approve a common baseline, and integrate the baseline in each product repository through reviewed changes. Each product owns its catalog, identity, acceptance tests, installer and customer releases. OpenW4 does not ship customer installers.

The planned product profiles are under `w4/products/`. They are specifications, not yet consumed by the executable. See [initial audit](docs/w4/rebranding-audit.md).

## Current technology

Rust workspace (edition 2024, minimum version 1.95), core, native and egui UI, desktop and WebAssembly targets. The inherited crate names and dependency pins remain unchanged during the first phase.

## Licensing

Code: MIT OR Apache-2.0; see LICENSE-MIT, LICENSE-APACHE, NOTICE and ATTRIBUTION.md. Original upstream brand assets are not licensed for modified distributions. They must be replaced before publishing any W4 build. No affiliation or endorsement by the upstream team is implied.
