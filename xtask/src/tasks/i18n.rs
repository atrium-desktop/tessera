//! Generate `crates/tessera-i18n/src/messages.rs` from the locale catalogs, or
//! verify that the committed module matches them (ADR-0283).
//!
//! # Why a generator instead of a runtime catalog
//!
//! The previous catalog was a 292-field struct with `#[derive(Deserialize)]`
//! parsed from embedded TOML at startup. Instantiating that derive's visitor is
//! one ~300 000-line IR function, and LLVM spent 4-5 minutes optimizing it on a
//! single core (`-Ztime-passes`: 294 s of the 320 s total in `LLVM_thinlto`).
//! Every build that touched the crate stalled the entire workspace behind it,
//! which is what made `scripts/run-drm-session.sh` appear to hang at compile unit
//! 224 of 228.
//!
//! Emitting one flat `match` per language removes the derive, the parser
//! dependency, and the stall: the crate compiles in under a second, and the
//! generated file is ordinary, readable Rust.
//!
//! # Single source of truth
//!
//! The locale TOML files *are* the catalog. The generated module is a build
//! product that happens to be committed (so `tessera-i18n` needs no build
//! script and editors resolve every `Message` variant). `xtask i18n` fails
//! closed when the two drift, and `xtask i18n --write` regenerates. The same
//! run rejects catalogs that no longer have a single shape:
//!
//! 1. a key missing from any declared language, or an unknown key, so a
//!    half-translated message cannot ship;
//! 2. duplicate keys;
//! 3. `{placeholder}` sets that differ between languages, which would make one
//!    translation silently drop a runtime value;
//! 4. placeholders no interpolation method supplies, and interpolation methods
//!    whose placeholders the catalog no longer defines.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Where the catalogs and the generated module live, relative to the root.
const CATALOG_DIR: &str = "crates/tessera-i18n/locales";
const GENERATED: &str = "crates/tessera-i18n/src/messages.rs";

/// The declared supported languages, in the order the generated file lists
/// them. Adding a language is one entry here plus one TOML file.
struct Language {
    /// The generated `fn` holding this language's table (`english`).
    function: &'static str,
    /// BCP-47 tag used in comments and errors.
    tag: &'static str,
    /// Catalog file name under [`CATALOG_DIR`].
    file: &'static str,
}

const LANGUAGES: &[Language] = &[
    Language {
        function: "english",
        tag: "en-US",
        file: "en-US.toml",
    },
    Language {
        function: "simplified_chinese",
        tag: "zh-CN",
        file: "zh-CN.toml",
    },
];

/// Message keys whose text is identical in every language by design: brand and
/// protocol names the translation guidelines keep untranslated. Any other key
/// whose translations match is either an unfinished translation or a copy-paste
/// mistake, so validation fails closed on it.
const LOCALE_INVARIANT: &[&str] = &["wifi"];

/// Interpolation methods on `Localizer` and the placeholders they must fill.
/// A method whose placeholders are no longer in its message would format a
/// literal `{count}`, so the mismatch is a hard error.
const INTERPOLATIONS: &[(&str, &str, &[&str])] = &[
    ("application_count", "many_applications", &["count"]),
    (
        "recent_notification_count",
        "many_recent_notifications",
        &["count"],
    ),
    ("agent_workspace_count", "many_agent_workspaces", &["count"]),
    ("muted_volume", "muted_with_level", &["level"]),
    ("charging_battery", "charging_with_level", &["percent"]),
    ("volume_level", "osd_volume_level", &["level"]),
    ("brightness_level", "osd_brightness_level", &["level"]),
    ("osd_battery_low", "osd_battery_low", &["percent"]),
    ("osd_battery_low", "osd_battery_critical", &["percent"]),
    ("osd_power_source", "osd_power_charging", &["percent"]),
    ("osd_power_source", "osd_power_plugged_in", &["percent"]),
    ("osd_power_source", "osd_power_on_battery", &["percent"]),
    ("audio_output", "osd_audio_output", &["name"]),
    (
        "skylight_workspace_position",
        "skylight_workspace_position",
        &["current", "total"],
    ),
    (
        "vista_pick_workspace_n",
        "vista_pick_workspace_n",
        &["index"],
    ),
    (
        "material_drawn_as",
        "material_drawn_as",
        &["material", "reason"],
    ),
    ("duration", "duration_minutes", &["minutes"]),
    ("duration", "duration_hours", &["hours"]),
    ("duration", "duration_hours_minutes", &["hours", "minutes"]),
    ("battery_time_left", "battery_time_left", &["time"]),
    ("battery_time_to_full", "battery_time_to_full", &["time"]),
];

#[derive(Debug, Default)]
pub struct Args {
    /// Rewrite the generated module from the catalogs.
    pub write: bool,
}

pub fn run(args: Args) -> Result<()> {
    let root = workspace::root();
    let catalog_dir = root.join(CATALOG_DIR);
    let catalogs = load_catalogs(&catalog_dir)?;
    let expected = render(&catalogs)?;

    let generated_path = root.join(GENERATED);
    if args.write {
        fs::write(&generated_path, &expected)
            .with_context(|| format!("writing {}", workspace::display(&generated_path)))?;
        println!(
            "i18n: wrote {} ({} messages × {} languages)",
            GENERATED,
            catalogs[0].messages.len(),
            LANGUAGES.len()
        );
        return Ok(());
    }

    let actual = fs::read_to_string(&generated_path)
        .with_context(|| format!("reading {}", workspace::display(&generated_path)))?;
    if actual.trim_end() == expected.trim_end() {
        println!(
            "i18n: {} matches the catalogs ({} messages × {} languages)",
            GENERATED,
            catalogs[0].messages.len(),
            LANGUAGES.len()
        );
        return Ok(());
    }

    bail!(
        "{} is stale: the locale catalogs and the generated table disagree.\n\
         Regenerate it with `cargo run -p xtask -- i18n --write` and review the diff.",
        GENERATED
    )
}

/// One language's catalog: key → text, in file order.
struct Catalog {
    language: &'static Language,
    messages: Vec<(String, String)>,
}

impl Catalog {
    fn by_key(&self) -> BTreeMap<&str, &str> {
        self.messages
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect()
    }
}

fn load_catalogs(dir: &Path) -> Result<Vec<Catalog>> {
    let mut catalogs = Vec::with_capacity(LANGUAGES.len());
    for language in LANGUAGES {
        let path = dir.join(language.file);
        let source = fs::read_to_string(&path)
            .with_context(|| format!("reading {}", workspace::display(&path)))?;
        let messages = parse_catalog(&source, language)?;
        catalogs.push(Catalog { language, messages });
    }
    validate(&catalogs)?;
    Ok(catalogs)
}

/// Parse `key = "text"` lines. The catalogs are deliberately a flat map of
/// string-to-string: nested tables or non-string values would reintroduce the
/// deriver problem this generator exists to delete, so they are rejected.
fn parse_catalog(source: &str, language: &Language) -> Result<Vec<(String, String)>> {
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_number = index + 1;
        let (key, value) = line.split_once('=').with_context(|| {
            format!("{}:{line_number}: expected `key = \"text\"`", language.file)
        })?;
        let key = key.trim();
        let value = value.trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        {
            bail!(
                "{}:{line_number}: key `{key}` must be lower_snake_case",
                language.file
            );
        }
        let text = parse_string(value).with_context(|| {
            format!(
                "{}:{line_number}: value for `{key}` must be a double-quoted string",
                language.file
            )
        })?;
        if !seen.insert(key.to_owned()) {
            bail!("{}:{line_number}: duplicate key `{key}`", language.file);
        }
        messages.push((key.to_owned(), text));
    }
    Ok(messages)
}

/// Parse a TOML basic string: `"…"` with `\"`, `\\`, `\n`, `\t`, `\r`, and
/// `\u{…}` escapes.
fn parse_string(value: &str) -> Option<String> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Everything `validate` proves about a catalog set, in the order it reports.
///
/// Each rule is its own function so a test can target exactly one of them; a
/// monolith would report whichever rule happened to run first, which is how a
/// placeholder fixture once failed on an unrelated missing key.
fn validate(catalogs: &[Catalog]) -> Result<()> {
    let reference = &catalogs[0];
    if reference.messages.is_empty() {
        bail!("{}: the catalog is empty", reference.language.file);
    }
    check_layout(catalogs)?;
    check_placeholders(catalogs)?;
    check_translated(catalogs)?;
    check_interpolations(reference, INTERPOLATIONS)?;
    check_every_placeholder_is_filled(reference, INTERPOLATIONS)?;
    Ok(())
}

/// Rule 1: every language has the same keys in the same file order.
///
/// File order is compared, not sorted order: two catalogs a translator cannot
/// diff side by side drift apart, and the generated variant order comes from
/// the reference catalog.
fn check_layout(catalogs: &[Catalog]) -> Result<()> {
    let reference = &catalogs[0];
    let reference_keys = reference.by_key();
    let reference_order: Vec<&str> = reference
        .messages
        .iter()
        .map(|(key, _)| key.as_str())
        .collect();
    for catalog in &catalogs[1..] {
        let keys = catalog.by_key();
        let missing: Vec<&str> = reference_keys
            .keys()
            .filter(|key| !keys.contains_key(*key))
            .copied()
            .collect();
        let unknown: Vec<&str> = keys
            .keys()
            .filter(|key| !reference_keys.contains_key(*key))
            .copied()
            .collect();
        if !missing.is_empty() || !unknown.is_empty() {
            bail!(
                "{} and {} disagree: missing {}, unknown {}",
                reference.language.file,
                catalog.language.file,
                describe(&missing),
                describe(&unknown),
            );
        }
        let order: Vec<&str> = catalog
            .messages
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        if order != reference_order {
            let first = reference_order
                .iter()
                .zip(&order)
                .position(|(want, got)| want != got)
                .unwrap_or(0);
            bail!(
                "{} lists keys in a different order than {} (first difference at line {}: \
                 `{}` vs `{}`); keep both catalogs in the same order",
                catalog.language.file,
                reference.language.file,
                first + 1,
                reference_order[first],
                order[first]
            );
        }
    }
    Ok(())
}

/// Rule 2: each key declares the same `{placeholders}` in every language.
/// A differing set means one translation silently drops or invents a runtime
/// value.
fn check_placeholders(catalogs: &[Catalog]) -> Result<()> {
    let reference = &catalogs[0];
    for (index, (key, text)) in reference.messages.iter().enumerate() {
        let expected = placeholders(text);
        for catalog in &catalogs[1..] {
            let other = &catalog.messages[index].1;
            let actual = placeholders(other);
            if actual != expected {
                bail!(
                    "`{key}` placeholders differ: {} has {expected:?}, {} has {actual:?}",
                    reference.language.file,
                    catalog.language.file
                );
            }
        }
    }
    Ok(())
}

/// Rule 3: every key is genuinely translated.
///
/// Text that reads the same in two languages is either unfinished work or a
/// copy-paste mistake. Brand and protocol names that must stay identical are
/// registered in [`LOCALE_INVARIANT`], so this rule cannot mask missing work
/// and a registered name that drifts is reported too.
fn check_translated(catalogs: &[Catalog]) -> Result<()> {
    let reference = &catalogs[0];
    for (index, (key, text)) in reference.messages.iter().enumerate() {
        let invariant = LOCALE_INVARIANT.contains(&key.as_str());
        for catalog in &catalogs[1..] {
            let other = &catalog.messages[index].1;
            if text == other && !invariant {
                bail!(
                    "`{key}` is identical in {} and {}; translate it, or register it in \
                     xtask's LOCALE_INVARIANT table if it is a name that must not be translated",
                    reference.language.file,
                    catalog.language.file
                );
            }
            if text != other && invariant {
                bail!(
                    "`{key}` is registered as locale-invariant but {} and {} differ",
                    reference.language.file,
                    catalog.language.file
                );
            }
        }
    }
    Ok(())
}

/// Rule 4: every `Localizer` interpolation method names a message that exists
/// and fills exactly the placeholders that message declares.
fn check_interpolations(reference: &Catalog, table: &[(&str, &str, &[&str])]) -> Result<()> {
    let keys = reference.by_key();
    for (method, key, names) in table {
        let text = keys.get(key).with_context(|| {
            format!("interpolation `Localizer::{method}` reads missing message `{key}`")
        })?;
        let actual = placeholders(text);
        let mut wanted: Vec<&str> = names.to_vec();
        wanted.sort_unstable();
        if actual != wanted {
            bail!(
                "`Localizer::{method}` fills {wanted:?} but `{key}` declares {actual:?} in {}",
                reference.language.file
            );
        }
    }
    Ok(())
}

/// Rule 5: a message that declares placeholders has a method that fills them.
/// Otherwise `Localizer::text` would hand a literal `{count}` to the screen.
fn check_every_placeholder_is_filled(
    reference: &Catalog,
    table: &[(&str, &str, &[&str])],
) -> Result<()> {
    let mut declared: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (_, key, names) in table {
        declared
            .entry(key)
            .or_default()
            .extend(names.iter().copied());
    }
    for (key, text) in &reference.messages {
        let filled = declared.get(key.as_str());
        let unfilled: Vec<&str> = placeholders(text)
            .into_iter()
            .filter(|name| !filled.is_some_and(|set| set.contains(name)))
            .collect();
        if !unfilled.is_empty() {
            bail!(
                "`{key}` declares {unfilled:?} but no `Localizer` method fills them; add one and \
                 register it in xtask's INTERPOLATIONS table"
            );
        }
    }
    Ok(())
}

fn describe(keys: &[&str]) -> String {
    if keys.is_empty() {
        "none".to_owned()
    } else {
        keys.join(", ")
    }
}

/// The `{name}` placeholders of `text`, sorted and de-duplicated.
fn placeholders(text: &str) -> Vec<&str> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        found.insert(&after[..end]);
        rest = &after[end + 1..];
    }
    found.into_iter().collect()
}

/// `snake_case` catalog key → `UpperCamelCase` Rust variant.
fn variant_name(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for part in key.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// Render the whole generated module.
fn render(catalogs: &[Catalog]) -> Result<String> {
    let reference = &catalogs[0];
    let mut out = String::new();
    let header = HEADER.replace("{generated}", GENERATED);
    out.push_str(&header);

    out.push_str(
        "\n/// One fixed or parameterized shell message.\n\
         ///\n\
         /// The variant set is exactly the key set of the embedded locale catalogs, so\n\
         /// \"key exists\" and \"key is reachable from code\" cannot drift apart.\n\
         // rustfmt cannot format a 292-arm match to one line per arm without\n\
         // rewrapping the long ones, and reflowed output would differ from what\n\
         // this generator emits. `#[rustfmt::skip]` makes the generated file\n\
         // canonical instead of fighting `cargo fmt --check`.\n\
         #[rustfmt::skip]\n\
         #[derive(Debug, Clone, Copy, PartialEq, Eq)]\n\
         pub enum Message {\n",
    );
    for (key, _) in &reference.messages {
        out.push_str(&format!("    {},\n", variant_name(key)));
    }
    out.push_str("}\n\nimpl Message {\n");
    out.push_str("    /// Every message, in catalog order.\n");
    out.push_str(&format!(
        "    pub const ALL: [Message; {}] = [\n",
        reference.messages.len()
    ));
    for (key, _) in &reference.messages {
        out.push_str(&format!("        Message::{},\n", variant_name(key)));
    }
    out.push_str("    ];\n\n");
    out.push_str("    /// The catalog key this message reads, which is also its TOML name.\n");
    out.push_str("    #[rustfmt::skip]\n");
    out.push_str("    pub const fn key(self) -> &'static str {\n        match self {\n");
    for (key, _) in &reference.messages {
        out.push_str(&format!(
            "            Message::{} => \"{key}\",\n",
            variant_name(key)
        ));
    }
    out.push_str("        }\n    }\n}\n");

    for catalog in catalogs {
        out.push_str(&format!(
            "\n/// The {} text of `message`.\n///\n/// Generated from `{CATALOG_DIR}/{}`.\n\
             #[rustfmt::skip]\n\
             pub(crate) fn {}(message: Message) -> &'static str {{\n    match message {{\n",
            catalog.language.tag, catalog.language.file, catalog.language.function
        ));
        for (key, text) in &catalog.messages {
            out.push_str(&format!(
                "        Message::{} => {},\n",
                variant_name(key),
                rust_literal(text)
            ));
        }
        out.push_str("    }\n}\n");
    }

    Ok(out)
}

/// A Rust string literal with only the escapes this file needs.
fn rust_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The generated file's preamble, kept out of [`render`] so it reads as prose.
const HEADER: &str = "\
// @generated by `xtask i18n` from `locales/en-US.toml` and `locales/zh-CN.toml`.
//
// Do not edit by hand. Change the message key in both locale files, then run
// `cargo run -p xtask -- i18n --write`. `cargo run -p xtask -- i18n` fails
// closed when this file and the locale files disagree.
//
// # Why this file exists
//
// The catalog used to be a 292-field struct that derived `serde::Deserialize`
// and was parsed from embedded TOML at startup. Instantiating that generated
// visitor is a single ~300 000-line IR function; LLVM spent 4-5 minutes on it
// in a single core even at `-Copt-level=2 -Ccodegen-units=16` (measured with
// `-Ztime-passes`: 294 s in `LLVM_thinlto`). Every `cargo build` that touched
// the crate stalled the whole workspace on it. Generating one flat `match`
// per language instead is idiomatic, has no derive, no parser dependency, and
// compiles in well under a second.
";

#[cfg(test)]
mod tests {
    use super::*;

    fn language(index: usize) -> &'static Language {
        &LANGUAGES[index]
    }

    /// Parse one in-memory catalog exactly the way the real files are parsed.
    fn catalog(index: usize, body: &str) -> Catalog {
        Catalog {
            language: language(index),
            messages: parse_catalog(body, language(index)).unwrap(),
        }
    }

    /// A fixture pair that passes every rule; each test breaks exactly one
    /// aspect of it, so a failure names the rule under test rather than
    /// whichever check happened to run first.
    fn valid_pair() -> Vec<Catalog> {
        vec![
            catalog(
                0,
                "applications = \"Applications\"\n\
                 many_agent_workspaces = \"{count} workspaces\"\n\
                 wifi = \"Wi-Fi\"\n",
            ),
            catalog(
                1,
                "applications = \"应用\"\n\
                 many_agent_workspaces = \"{count} 个工作区\"\n\
                 wifi = \"Wi-Fi\"\n",
            ),
        ]
    }

    /// Rules 1-3 are about the catalogs themselves and run on the fixture;
    /// rules 4-5 are about the method table and run against the real catalogs
    /// in `committed_module_matches_the_catalogs`, which calls `load_catalogs`.
    #[test]
    fn rules_one_to_three_accept_a_valid_pair() {
        let pair = valid_pair();
        check_layout(&pair).unwrap();
        check_placeholders(&pair).unwrap();
        check_translated(&pair).unwrap();
    }

    #[test]
    fn variants_are_upper_camel_of_the_key() {
        assert_eq!(variant_name("applications"), "Applications");
        assert_eq!(variant_name("wallpaper_mode_3d"), "WallpaperMode3d");
        assert_eq!(
            variant_name("settings_backend_unavailable_description"),
            "SettingsBackendUnavailableDescription"
        );
    }

    #[test]
    fn placeholders_are_sorted_and_deduplicated() {
        assert_eq!(
            placeholders("Workspace {current}/{total}"),
            ["current", "total"]
        );
        assert_eq!(placeholders("{count} and {count}"), ["count"]);
        assert!(placeholders("no placeholders").is_empty());
        assert!(placeholders("unterminated {brace").is_empty());
    }

    #[test]
    fn string_parsing_round_trips_escapes() {
        assert_eq!(parse_string(r#""a\"b""#).unwrap(), "a\"b");
        assert_eq!(parse_string(r#""a\\b""#).unwrap(), "a\\b");
        assert_eq!(parse_string(r#""a\nb""#).unwrap(), "a\nb");
        assert!(parse_string("unquoted").is_none());
    }

    #[test]
    fn rust_literals_escape_only_what_is_needed() {
        assert_eq!(rust_literal("plain … text"), "\"plain … text\"");
        assert_eq!(rust_literal("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(rust_literal("line\nbreak"), "\"line\\nbreak\"");
    }

    #[test]
    fn committed_module_matches_the_catalogs() {
        let root = workspace::root();
        let catalogs = load_catalogs(&root.join(CATALOG_DIR)).unwrap();
        let rendered = render(&catalogs).unwrap();
        let committed =
            fs::read_to_string(root.join(GENERATED)).expect("the generated module is committed");
        assert!(
            committed.trim_end() == rendered.trim_end(),
            "{GENERATED} is stale; run `cargo run -p xtask -- i18n --write`"
        );
    }

    #[test]
    fn rule_layout_rejects_a_missing_key() {
        let mut pair = valid_pair();
        pair[1] = catalog(1, "applications = \"应用\"\nwifi = \"Wi-Fi\"\n");
        let error = check_layout(&pair).unwrap_err().to_string();
        assert!(error.contains("missing many_agent_workspaces"), "{error}");
    }

    #[test]
    fn rule_layout_rejects_an_unknown_key() {
        let mut pair = valid_pair();
        pair[1] = catalog(
            1,
            "applications = \"应用\"\n\
             many_agent_workspaces = \"{count} 个工作区\"\n\
             wifi = \"Wi-Fi\"\n\
             extra = \"多余\"\n",
        );
        let error = check_layout(&pair).unwrap_err().to_string();
        assert!(error.contains("unknown extra"), "{error}");
    }

    #[test]
    fn rule_layout_rejects_a_reordered_key() {
        let mut pair = valid_pair();
        pair[1] = catalog(
            1,
            "wifi = \"Wi-Fi\"\n\
             applications = \"应用\"\n\
             many_agent_workspaces = \"{count} 个工作区\"\n",
        );
        let error = check_layout(&pair).unwrap_err().to_string();
        assert!(error.contains("different order"), "{error}");
    }

    #[test]
    fn rule_placeholders_rejects_a_differing_placeholder_set() {
        let mut pair = valid_pair();
        pair[1] = catalog(
            1,
            "applications = \"应用\"\n\
             many_agent_workspaces = \"{total} 个工作区\"\n\
             wifi = \"Wi-Fi\"\n",
        );
        let error = check_placeholders(&pair).unwrap_err().to_string();
        assert!(error.contains("placeholders differ"), "{error}");
    }

    #[test]
    fn rule_translated_rejects_untouched_copy() {
        let mut pair = valid_pair();
        pair[1] = catalog(
            1,
            "applications = \"Applications\"\n\
             many_agent_workspaces = \"{count} 个工作区\"\n\
             wifi = \"Wi-Fi\"\n",
        );
        let error = check_translated(&pair).unwrap_err().to_string();
        assert!(error.contains("is identical"), "{error}");
    }

    #[test]
    fn rule_translated_permits_registered_invariant_names() {
        let pair = valid_pair();
        assert!(LOCALE_INVARIANT.contains(&"wifi"));
        check_translated(&pair).unwrap();
    }

    #[test]
    fn rule_translated_rejects_a_drifting_invariant_name() {
        let mut pair = valid_pair();
        pair[1] = catalog(
            1,
            "applications = \"应用\"\n\
             many_agent_workspaces = \"{count} 个工作区\"\n\
             wifi = \"无线网络\"\n",
        );
        let error = check_translated(&pair).unwrap_err().to_string();
        assert!(error.contains("locale-invariant"), "{error}");
    }

    #[test]
    fn rule_interpolations_rejects_a_method_with_the_wrong_placeholders() {
        let reference = catalog(0, "many_applications = \"{count} implementations\"\n");
        let table: &[(&str, &str, &[&str])] =
            &[("application_count", "many_applications", &["total"])];
        let error = check_interpolations(&reference, table)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("Localizer::application_count") && error.contains("many_applications"),
            "{error}"
        );
    }

    #[test]
    fn rule_interpolations_rejects_a_method_reading_a_missing_message() {
        let reference = catalog(0, "applications = \"Applications\"\n");
        let table: &[(&str, &str, &[&str])] =
            &[("application_count", "many_applications", &["count"])];
        let error = check_interpolations(&reference, table)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing message"), "{error}");
    }

    #[test]
    fn rule_filled_placeholders_rejects_an_orphan_message() {
        let reference = catalog(0, "orphan = \"{count} orphans\"\n");
        let table: &[(&str, &str, &[&str])] = &[("some_count", "some_other_message", &["count"])];
        let error = check_every_placeholder_is_filled(&reference, table)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no `Localizer` method fills"), "{error}");
    }

    #[test]
    fn parse_rejects_duplicate_and_bad_keys() {
        let language = language(0);
        let duplicate = parse_catalog("a = \"A\"\na = \"A\"\n", language)
            .unwrap_err()
            .to_string();
        assert!(duplicate.contains("duplicate key"), "{duplicate}");
        let bad = parse_catalog("Not_A_Key = \"A\"\n", language)
            .unwrap_err()
            .to_string();
        assert!(bad.contains("lower_snake_case"), "{bad}");
    }
}
