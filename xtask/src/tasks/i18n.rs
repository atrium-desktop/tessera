//! Generate `crates/tessera-i18n/src/messages.rs` from the locale catalogs, or
//! verify that the committed module matches them (ADR-0283).
//!
//! Emitting one flat `match` per language avoids a 292-field `serde::Deserialize`
//! derive that previously stalled LLVM for 4-5 minutes per build, keeping
//! `tessera-i18n` dependency-free and fast to compile.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const CATALOG_DIR: &str = "crates/tessera-i18n/locales";
const GENERATED: &str = "crates/tessera-i18n/src/messages.rs";

struct Language {
    function: &'static str,
    tag: &'static str,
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

#[derive(Debug, Default)]
pub struct Args {
    /// Rewrite the generated module from the catalogs.
    pub write: bool,
}

pub fn run(args: Args) -> Result<()> {
    let root = workspace::root();
    let catalogs = load_catalogs(&root.join(CATALOG_DIR))?;
    let expected = render(&catalogs);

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

    bail!("{GENERATED} is stale; regenerate with `cargo run -p xtask -- i18n --write`")
}

struct Catalog {
    language: &'static Language,
    messages: Vec<(String, String)>,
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

/// Parse a flat `key = "text"` TOML catalog while preserving file key order.
fn parse_catalog(source: &str, language: &Language) -> Result<Vec<(String, String)>> {
    let table: toml::Table =
        toml::from_str(source).with_context(|| format!("parsing {}", language.file))?;
    let mut values = BTreeMap::new();
    for (key, value) in table {
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        {
            bail!("{}: key `{key}` must be lower_snake_case", language.file);
        }
        let Some(text) = value.as_str() else {
            bail!("{}: value for `{key}` must be a string", language.file);
        };
        values.insert(key, text.to_owned());
    }

    // Recover file order from top-level `key = ...` lines.
    let mut ordered = Vec::with_capacity(values.len());
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            let key = key.trim();
            if let Some(text) = values.remove(key) {
                ordered.push((key.to_owned(), text));
            }
        }
    }
    for (key, text) in values {
        ordered.push((key, text));
    }
    Ok(ordered)
}

fn validate(catalogs: &[Catalog]) -> Result<()> {
    let reference = &catalogs[0];
    if reference.messages.is_empty() {
        bail!("{}: the catalog is empty", reference.language.file);
    }
    let ref_order: Vec<&str> = reference.messages.iter().map(|(k, _)| k.as_str()).collect();
    let ref_keys: BTreeSet<&str> = ref_order.iter().copied().collect();

    for catalog in &catalogs[1..] {
        let order: Vec<&str> = catalog.messages.iter().map(|(k, _)| k.as_str()).collect();
        let keys: BTreeSet<&str> = order.iter().copied().collect();
        let missing: Vec<&str> = ref_keys.difference(&keys).copied().collect();
        let unknown: Vec<&str> = keys.difference(&ref_keys).copied().collect();
        if !missing.is_empty() || !unknown.is_empty() {
            bail!(
                "{} and {} disagree: missing [{}], unknown [{}]",
                reference.language.file,
                catalog.language.file,
                missing.join(", "),
                unknown.join(", "),
            );
        }
        if order != ref_order {
            let first = ref_order
                .iter()
                .zip(&order)
                .position(|(want, got)| want != got)
                .unwrap_or(0);
            bail!(
                "{} lists keys in a different order than {} (first difference at #{}: `{}` vs `{}`)",
                catalog.language.file,
                reference.language.file,
                first + 1,
                ref_order[first],
                order[first]
            );
        }
        for (index, (key, text)) in reference.messages.iter().enumerate() {
            let expected = placeholders(text);
            let actual = placeholders(&catalog.messages[index].1);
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

fn render(catalogs: &[Catalog]) -> String {
    let reference = &catalogs[0];
    let mut out = String::from(HEADER);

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

    out
}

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

    fn catalog(index: usize, body: &str) -> Catalog {
        let language = &LANGUAGES[index];
        Catalog {
            language,
            messages: parse_catalog(body, language).unwrap(),
        }
    }

    #[test]
    fn committed_module_matches_the_catalogs() {
        let root = workspace::root();
        let catalogs = load_catalogs(&root.join(CATALOG_DIR)).unwrap();
        let rendered = render(&catalogs);
        let committed = fs::read_to_string(root.join(GENERATED)).unwrap();
        assert_eq!(committed.trim_end(), rendered.trim_end());
    }

    #[test]
    fn rejects_key_or_placeholder_drift() {
        let a = catalog(0, "a = \"{count} items\"\nb = \"B\"\n");
        let missing = catalog(1, "a = \"{count} 项\"\n");
        assert!(validate(&[a, missing]).is_err());

        let a = catalog(0, "a = \"{count} items\"\n");
        let wrong_ph = catalog(1, "a = \"{total} 项\"\n");
        assert!(validate(&[a, wrong_ph]).is_err());

        let a = catalog(0, "a = \"A\"\nb = \"B\"\n");
        let reordered = catalog(1, "b = \"乙\"\na = \"甲\"\n");
        assert!(validate(&[a, reordered]).is_err());
    }
}
