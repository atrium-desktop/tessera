# Internationalization

Status: **Partial**.

Tessera shell chrome currently negotiates English (`en-US`) and Simplified
Chinese (`zh-CN`) from POSIX locale variables or BCP 47 tags. Unknown locales
and Traditional Chinese fall back to English. The message catalogs are
strongly typed, embedded, and generated from the locale files (`xtask i18n`),
so missing keys fail a gate rather than leaking identifiers into the UI
(ADR-0283).

Localization is not yet unified across every executable. Some lock-screen
copy uses local English and Chinese selection, and right-to-left layout is not
implemented.

## Message rules

- Store user-visible copy under a typed message identifier; do not scatter
  locale branches through presentation code.
- Translate complete messages, not concatenated fragments.
- Keep application names, protocol names, keyboard glyphs, and user content
  separate from surrounding translatable grammar.
- Format dates, times, numbers, percentages, and units from the active locale
  rather than embedding English punctuation or order.
- Give translators context for control type, variables, and security impact.
- Treat missing or incomplete catalogs as a test failure for a declared
  supported language.

## Layout and text expansion

Components solve from measured text and available bounds. They allow labels
and descriptions to grow vertically, preserve primary actions, and avoid
fixed widths derived from English copy. Test at least long English, complete
Simplified Chinese, and the maximum supported text scale.

Truncation is limited to bounded secondary identifiers such as long window or
application titles. The full value remains available to semantic tools or an
accessible secondary presentation.

## Right-to-left layout

RTL is a reserved design requirement, not a current capability. When added,
layout direction mirrors reading-order relationships:

- leading and trailing replace hard-coded left and right for content layout;
- navigation progression, disclosure indicators, and directional icons
  mirror when their meaning is spatial;
- media controls, clocks, numeric data, and brand marks retain their intrinsic
  direction where appropriate;
- pointer coordinates and physical output geometry remain physical and are
  not silently mirrored in domain models.

## CJK typography

- Resolve a CJK-capable fallback face with compatible weight and vertical
  metrics.
- Avoid synthetic letter spacing intended for Latin uppercase.
- Do not rely on italic styling for semantic emphasis.
- Review line breaking around punctuation and mixed Latin/CJK text.
- Measure icon and text alignment against actual CJK glyph metrics rather
  than a Latin baseline sample alone.

## Adoption work

- Move all Tessera-owned UI copy behind one catalog contract.
- Add parameterized messages, plural support, and locale-aware formatting.
- Introduce layout direction into shared component and geometry APIs.
- Add pseudo-localized expansion and RTL examples to the component catalog.

## Catalog contract

The message set lives in `crates/tessera-i18n/locales/en-US.toml` and
`zh-CN.toml`; these are the only hand-edited catalogs. `crates/tessera-i18n/src/messages.rs`
is generated from them, so the `Message` enum, `Message::ALL`, and the per-language
tables cannot drift from the catalogs (ADR-0283).

To add or change copy:

1. Edit the key in **every** catalog, keeping the two files in the same key order.
2. Run `cargo run -p xtask -- i18n --write` and review the regenerated table.
3. Use `Localizer::text(Message::…)` for a fixed message. If the text declares a
   `{placeholder}`, read it through a `Localizer` interpolation method instead;
   `xtask i18n` fails closed when a placeholder has no method, or a method and
   its message disagree about placeholders.
4. Run `cargo run -p xtask -- i18n` (CI runs the same check) — it also rejects a
   missing key, an unknown key, a differing placeholder set, duplicate keys, and
   a key left untranslated. Brand or protocol names that must stay identical are
   registered in `LOCALE_INVARIANT` in `xtask/src/tasks/i18n.rs`.

A message that is identical in two languages is a gate failure on purpose: it is
the signature of copy-paste that skipped translation. Register a genuine
exception instead of leaving it to review.

See [Typography](../foundations/typography.md) and
[Component Documentation](../tooling/component-documentation.md).
