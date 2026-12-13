---
id: ADR-0283
title: "Translation catalogs are generated match tables, not a derived runtime catalog"
status: accepted
date: 2026-12-05
scope: shell/i18n, settings, tooling/xtask, build, docs
superseded_by: null
negative_knowledge: true
---

# 0283. Translation Catalogs Are Generated Match Tables, Not a Derived Runtime Catalog

- Status: Accepted
- Date: 2026-12-05
- Deciders: Tessera Maintainers
- Amends: [ADR-0164](0164-universal-domain-pruning-and-primitives-canonization.md), [ADR-0206](0206-pure-compositor-dependency-hygiene-and-build-parallelism.md)

---

## Context and Problem Statement

`scripts/run-drm-session.sh` builds six packages, which Cargo schedules as 228
units. Every build of the workspace appeared to hang "around 224 of 228" and
then finish minutes later. It was not an orchestration defect and not a linker
step: 227 of 228 units were done in about 57 seconds, and the entire remaining
wall time was one crate.

`tessera-i18n` declared the shell catalog as a 292-field struct that derived
`serde::Deserialize` and parsed embedded TOML at startup:

```rust
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    applications: String,
    untitled: String,
    // …290 more fields…
}

fn catalog(language: Language) -> &'static Catalog {
    // …
    toml::from_str(source).unwrap_or_else(|error| panic!(/* … */))
}
```

Instantiating that derive generates one `deserialize` function with a branch
and a field-visitor per key — roughly 300k lines of LLVM IR in three codegen
units. The `release-fast` profile compiles it at `opt-level = 2`, and rustc's
time-passes report was unambiguous:

```text
time: 320.086  total
time: 318.847  finish_ongoing_codegen
time: 294.092    └─ LLVM_thinlto
time:  24.892    └─ LLVM_passes
time:   2.430  frontend (expansion + type checking)
```

Measured end to end on the reference machine (16 cores):

| Build | Wall time |
| :--- | ---: |
| `-p tessera-i18n`, `release-fast` | **4 m 57 s** |
| `-p tessera-i18n`, `dev` | 3 m 34 s |
| `-p tessera-i18n`, `release` (thin LTO, 1 CGU) | 1 m 46 s |
| whole six-package `release-fast` build, clean | 5 m 21 s |
| whole six-package `release-fast` build, once the crate is fixed | **45 s** |

The cost was almost entirely one side of the trade the profile makes, and it
was paid on every build of every crate above `tessera-i18n` — the shell,
Settings, the Control Center, and the compositor. The parallel build collapsed
to a single core for five minutes while 15 cores idled.

Two details mattered for the decision. First, the obvious knobs do not work:
`codegen-units` (1 → 227 s, 256 → 276 s), dropping debuginfo (265 s),
`opt-level = 1` (202 s) and removing `deny_unknown_fields` (281 s) all leave the
stall in place, because the problem is the size of *one* function, not the
profile or the concurrency. Second, the same catalog with 292 fields split
across eight structures (36 fields each) compiles in 17 s, and at
`opt-level = 0` the whole crate is 1.8 s — the shape of the generated code is
the lever, not the flags.

## Decision Drivers

- **The dependency graph must not serialize on a leaf crate.** A crate that
  four other crates and every binary depend on may not own the build's critical
  path for minutes.
- **The catalog must stay strongly typed and complete.** Missing keys and
  unreachable keys have to be impossible, not merely discouraged; that property
  is why the typed catalog exists.
- **One source of truth.** Four hand-maintained representations of the same
  message set (enum variants, struct fields, match arms, TOML keys) had already
  drifted: the Chinese catalog listed two keys in a different order than the
  English one, and nothing noticed.
- **No parser at runtime and no parser in the graph.** Startup should not parse
  embedded text, and a text catalog should not pull a TOML parser into a
  compositor process.
- **The contract must be mechanically enforced.** Prose and review did not
  catch the drift; a gate has to.

## Decision Outcome

### 1. The locale TOML files are the single source of truth

`crates/tessera-i18n/locales/en-US.toml` and `zh-CN.toml` remain plain
`key = "text"` catalogs. They are the only hand-edited representation of the
message set.

### 2. `xtask i18n` generates the typed table

A new `xtask` task renders `crates/tessera-i18n/src/messages.rs` from the
catalogs: the `Message` enum (one variant per key, `UpperCamelCase` of the
key), `Message::ALL`, `Message::key`, and one flat `match` per language. The
generated file is committed so the crate needs no build script and editors
resolve every variant; `xtask i18n` verifies it and `xtask i18n --write`
regenerates it. The build has no code generation step and no `include!` of
generated data.

`Localizer::text(Message)` is a call through the language's table function: a
`match` the optimizer folds into a constant per call site. Reading a message
costs a branch, not a parse or a hash lookup.

### 3. Placeholders are proved, not documented

`xtask i18n` fails closed on:

1. a key missing from, or unknown to, any declared language;
2. catalogs not in the same key order (a translator cannot diff them side by
   side otherwise, and generated variant order comes from the reference
   catalog);
3. `{placeholder}` sets that differ between languages, which would make one
   translation silently drop a runtime value;
4. duplicate keys, and keys that are not `lower_snake_case`;
5. a message left identical across languages, unless it is registered in
   `LOCALE_INVARIANT` because it is a brand or protocol name the translation
   guidelines keep untranslated (`wifi = "Wi-Fi"`); a registered name that
   *does* drift is also an error;
6. an interpolation method whose placeholders do not match its message, or
   whose message does not exist;
7. a message that declares a placeholder no `Localizer` method fills — the
   defect that would otherwise render a literal `{count}` on screen.

Items 6 and 7 are what let `Localizer` expose a single generic
`text_with(message, name, value)` without reopening the "typo in the placeholder
name" hole: the pairing between method and message is checked at generation
time, not at the call site.

### 4. The crate has no dependencies

`tessera-i18n` drops `serde` and `toml` from its manifest and from
`xtask/dependency-policy.toml`. The compositor's graph no longer contains a TOML
parser for the sake of reading chrome labels, and the crate cannot re-acquire
the derived visitor without a visible manifest change that the boundary policy
and this record make reviewable.

## Consequences

### Positive

- A clean six-package `release-fast` build drops from 5 m 21 s to 45 s, and an
  incremental build of `tessera-i18n` is 0.36 s. The workspace's critical path
  no longer has a five-minute tail on one core.
- The message set has one source of truth. A new key is one line per locale
  file plus `xtask i18n --write`; the enum, the tables, `Message::ALL`, and the
  key mapping cannot drift.
- Untranslated, half-translated, and placeholder-mismatched messages fail the
  gate instead of shipping.
- Reading a message is a foldable `match`; there is no startup parse, no
  `OnceLock`, and no poisonable initialization.

### Negative

- Adding a message touches two files and needs a regeneration step, and
  `src/messages.rs` is a large generated file (about 1,500 lines for 292
  messages in two languages). It is reviewable as a flat table, and the gate
  reports exactly which rule a bad catalog breaks.
- The generator is repository tooling that must itself be maintained: the
  language list, `INTERPOLATIONS`, and `LOCALE_INVARIANT` are declarative
  tables in `xtask/src/tasks/i18n.rs`, and changing them is a reviewable edit.
- `xtask i18n` joins the mechanical gates, so a catalog edit without a
  regeneration fails CI rather than silently using stale text.

### Neutral

- The `Message` variant set grew from 273 to 292, because the previous enum had
  silently omitted 19 keys that only parameterized messages read (and had a
  `WallpaperMode3d` variant whose key was `wallpaper_mode_3d`). The generated
  enum is exactly the key set, which is the invariant the record claims.

## Rejected Alternatives & Negative Knowledge

### Alternative A: Lower `tessera-i18n`'s `opt-level` in `release-fast` (Rejected)

- **Why considered**: one-line fix; `-C opt-level=0` takes the crate to 1.8 s
  and the measured six-package build to 45 s.
- **Why rejected**: it buys the win by disabling optimization for a crate the
  chrome calls hundreds of times per frame, and it leaves the actual defect —
  a 300k-line derived function — in place. It also makes the profile's
  guarantee ("`release-fast` runs release codegen") conditional per package,
  which the diagnostic-profile gate exists to prevent (ADR-0279). The shape of
  the code was the lever; the flags were not.

### Alternative B: Keep serde but split `Catalog` into eight sub-structs (Rejected)

- **Why considered**: it measures 17 s instead of 281 s, and keeps the derived
  parser.
- **Why rejected**: 17 s is still the worst crate in the graph, it is paid on
  every build, and it preserves four representations of the message set
  (enum/struct/arms/TOML) that had already drifted. The generator removes the
  class instead of shrinking it.

### Alternative C: Keep `serde` and use a flattened map / `toml::Value` (Rejected)

- **Why considered**: no struct, no giant derive.
- **Why rejected**: it trades a compile-time stall for startup parsing, a hash
  lookup per message read, a runtime panic path for a missing key, and a parser
  in the compositor's dependency graph. It also loses the "missing key is a
  test failure" property, which is the reason the typed catalog exists.

### Alternative D: `phf`/static map lookup keyed by the message (Rejected)

- **Why considered**: one table, no generator.
- **Why rejected**: it reintroduces a dependency and a runtime lookup where a
  `match` compiles to a branch, and it still needs the enum and the key mapping
  to be hand-maintained.

### Alternative E: Accept the cost; it is only paid on a rebuild (Rejected)

- **Why considered**: the crate rarely changes.
- **Why rejected**: it changes whenever any copy changes, and a copy change is
  a routine chrome edit. The cost was not "a slow rebuild of this crate"; it was
  five minutes of a single core at the end of *every* build of six packages,
  which is the loop `run-drm-session.sh --build-only` exists to keep short.

### Alternative F: Split every message into its own crate (Rejected)

- **Why considered**: parallelism.
- **Why rejected**: it multiplies the unit count and the manifest surface and
  still leaves each derived visitor large; the summary of the measurement is
  that function size, not unit count, was the bottleneck.

## Verification

- `cargo run -p xtask -- i18n` verifies the committed module against the
  catalogs and runs in the `fmt-and-clippy` CI job.
- `xtask/src/tasks/i18n.rs` carries unit tests for each rejection class: layout
  (missing, unknown, reordered), placeholders (differing sets), translation
  (untouched copy, a registered invariant name drifting), interpolation
  (wrong placeholders, a missing message), an orphan placeholder, and parsing
  (duplicate keys, bad key syntax). Each rule is a separate function so a
  fixture fails on the rule under test.
- `crates/tessera-i18n/src/lib.rs` tests that every message resolves to
  non-empty text in every language and that each translation differs, which is
  the same invariant the generator proves.
- `cargo run -p xtask -- check-boundaries` proves the crate still has no
  dependency edges.
- The end-to-end measurement is `cargo build --profile release-fast -p tessera
  -p tessera-idle -p tessera-lock -p tessera-network-system -p tessera-cast
  -p tessera-settings` on a clean target directory, with
  `cargo build --timings` read to confirm no unit spans the wall clock.
