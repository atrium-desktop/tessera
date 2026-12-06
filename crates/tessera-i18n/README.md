# tessera-i18n

`tessera-i18n` owns locale negotiation and the translated message tables that
every chrome surface, the standalone Settings application, and the Control
Center read.

## Responsibilities

- POSIX message-locale precedence negotiation (`LC_ALL` > `LC_MESSAGES` >
  `LANG`) with BCP-47 subtag handling, including the Traditional-Chinese
  fallback rule.
- The embedded, generated message tables (`src/messages.rs`) and the
  interpolation methods that fill their `{placeholders}`.
- The typed `Localizer` surface consumed by chrome, Settings, and launch
  services.

## Where the text lives

`locales/en-US.toml` and `locales/zh-CN.toml` are the single source of truth.
`src/messages.rs` is **generated** from them:

```bash
cargo run -p xtask -- i18n           # verify the committed table is current
cargo run -p xtask -- i18n --write   # regenerate after editing a catalog
```

`xtask i18n` fails closed when the catalogs and the generated table disagree,
when a key is missing from or unknown to a language, when the two catalogs are
not in the same key order, when `{placeholders}` differ between languages, when
a message is left untranslated, or when an interpolation method and its message
disagree about placeholders (ADR-0283).

## Non-goals

- No filesystem I/O at render time: the text is compiled into the binary.
- No runtime catalog parser, no derive-generated visitor, and no dependencies.
  That shape previously cost every build 4-5 minutes of single-core LLVM
  time; see ADR-0283 for the measurement and the rejection record.
- No fluent-style interpolation beyond a named `{placeholder}` substitution.
