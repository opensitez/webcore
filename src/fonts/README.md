# Variable Font Selection Probe

The deterministic tests in `selection_tests.rs` use the repository's licensed
Roboto fixture with a synthetic weight-axis table. They require no downloads.

`downloaded_variable_font_selection_probe` is an optional real-font check for
the variable-weight fallback regression observed on the saved Shopify page.
It verifies Latin character coverage, prints variation axes, and checks that
the preferred family supplies glyphs at the requested weight despite an
exact-weight common fallback. It is ignored during ordinary test runs.

Supply an externally licensed WOFF2 variable font that covers `Devenez` and
supports weight 300. Obtain permission to use the asset independently; this
test does not grant a license. Keep the downloaded file under `target/` or
outside the repository. Do not commit Shopify's font as a test fixture.

From the webcore directory, run:

```sh
WEBCORE_FONT_SELECTION_PROBE=/absolute/path/to/licensed-variable-latin.woff2 \
  cargo test --lib downloaded_variable_font_selection_probe -- --ignored --nocapture
```

The original investigation used Shopify's `b2ba26f35a9189c443bbbd74242e6b0e.woff2`
asset. Its weight axis spans 100-900. A saved local copy can repeat that exact
check when its license permits; the probe itself makes no network requests.

## Composite Subset Regression

`disjoint_variable_subsets_remain_in_preferred_family` is a deterministic shared
shaping regression. It builds two
same-family variable faces with disjoint Latin cmaps from the licensed local
fixture. The first covers `D`; the second covers `evenz`. It expects both faces
to supply `Devenez` at weights 300 and 330 without a common fallback replacing
the second subset. Additional tests verify declared ranges intersect the cmap,
overlap priority follows authored order rather than arrival order, and coverage
does not bypass the best CSS weight class.

```sh
cargo test --lib fonts::selection_tests -- --nocapture
```

The shared matcher selects sibling faces and uses reusable internal aliases to
bind the covering physical face before cosmic-text shaping. Alias font bytes
remain shared with their registered sources.
