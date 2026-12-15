# Signed extension catalogue

The desktop launcher gets display cards from the Craft Hub launcher API and resolves each
card's stable public ID against the signed `catalogue.json` TUF target. The production
metadata and targets are at `https://craft.ing/extension-catalogue/`. Build with the
approved public root JSON as `ARTCRAFT_EXTENSION_CATALOGUE_TUF_ROOT`. Builds without that
root offer discovery and project links. Production signing keys belong to the catalogue
publisher's protected signing job.

Discover shows the verified package name, ID, kind, release version, size and supported apps
in the details dialog. Install downloads the pinned archive from its GitHub release and
places it in the shared extension store. Each app has an independent enable switch for
that copy. The initial desktop flow covers first-party themes and resources.

The signed fixture test runs without network access and verifies one download, independent
enablement for PhotoCraft and FigCraft, and a shared installed directory. Other tests
exercise altered, expired, and rolled-back metadata.
