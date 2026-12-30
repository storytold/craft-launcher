# Logo parts

White copies of the ArtCraft logo's parts, for the header logo styles in Settings > Appearance
(`crates/ui-egui/src/brand.rs`). The launcher tints them with theme colours, so they are white.

| File | Made from | Change |
|---|---|---|
| `a.svg` | `docs/brand/artcraft-mark.svg` | Fill changed to white |
| `wordmark-a.svg` | `docs/brand/artcraft-logo-white.svg` | Fill changed to white; the letters' path removed |
| `wordmark-letters.svg` | `docs/brand/artcraft-logo-white.svg` | Fill changed to white; the "A" path removed |

The path data and view boxes are the supplied files' own, unchanged. `wordmark-a.svg` and
`wordmark-letters.svg` keep the wordmark's view box, so drawn in one rectangle they make the
wordmark again.

These are ArtCraft trademarks, not MIT or Apache-2.0: `docs/brand/LICENSE-brand.txt`. That licence
does not let anyone but the ArtCraft Team recolour the marks or take parts from them, so these
files need the ArtCraft Team's approval to ship.
