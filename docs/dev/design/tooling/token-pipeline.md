# Token Pipeline

Bundled color inputs live in [theme files](../../../../crates/tessera-theme/themes/).
The `tessera-theme` build script validates them in filename order and emits
a typed catalog and Settings presets into Cargo's build directory. Custom
files pass through the same decoder at runtime. Product surface mappings,
shape, type and material tokens live in `tessera-design`.

## Current flow

| Stage | Owner | Contract |
|------|-------|----------|
| Color inputs and resolution | `tessera-theme` | Two variants, status defaults, accent override and contrast targets |
| Product colors | `tessera-design::colors` | Surface mappings, fixed identity colors and scene paints |
| Non-color definition | `tessera-design::tokens` | Shape, material, typography, and presentation policy |
| Composition | `tessera-design::themes` and `materials` | Pure factories that convert roles into `optics-ui` options |
| Reuse | `tessera-shell::widgets` and `tessera-settings::kit` | Shared component metrics and composition |
| Consumption | Chrome and first-party application crates | Resolved design snapshot; no local replacement palette |
| Verification | Rust unit tests | Exact values, literal placement, scheme invariance, and monotonic scales |

## Token model

Token names describe role, not raw value or component appearance. Prefer
`application_text` or `glass_panel` over `gray_100` or `rounded_large`.
Foundational tokens may feed semantic roles internally, but reusable callers
consume the semantic layer.

A token definition records:

- stable semantic name and type;
- owning foundation and intended consumers;
- light, dark, and accessibility-variant behavior;
- logical versus physical unit;
- invariants shared across appearances;
- deprecation or migration path when replaced.

## Change workflow

1. Identify a repeated semantic role rather than a repeated number.
2. Add or change the typed token and its relationship tests.
3. Update theme or material factories that translate the role.
4. Migrate all in-scope consumers in the same change.
5. Update the relevant foundation and component documentation.
6. Review both appearances, supported scales, and accessibility states.

## Verification

Run `cargo test -p tessera-theme` for decoder and contrast tests.
Run `cargo run -p xtask -- check-boundaries` to check dependency edges
and direct color literals in Design, Settings, Shell, Shell Client and Lock.
The source check flags calls to `Color::rgb`, `Color::rgba` and
`Color::from_raw` with a literal first argument outside the design color
module. Review computed colors separately.

See the [theme guide](../../../../crates/tessera-theme/README.md) for
the gallery command and [ADR-0046](../../../adr/0046-design-system-crate.md)
for the design crate boundary.
