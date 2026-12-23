//! Enforce core ADR registry invariants (`docs/adr/`):
//!
//! 1. Unique 4-digit `NNNN` filenames whose frontmatter `id` matches `ADR-NNNN`.
//! 2. Required frontmatter (`id`, `title`, `status`, `date`) and valid `status`.
//! 3. `superseded` records declare a resolving `superseded_by` (and non-superseded
//!    records do not).
//! 4. `docs/adr/index.md` lists every record once, in ascending order, with no
//!    dangling rows. Relative links across ADRs are verified by `check-docs`.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const STATUSES: &[&str] = &["draft", "accepted", "superseded", "rejected", "deprecated"];

struct Record {
    file: String,
    number: String,
    id: Option<String>,
    title: Option<String>,
    status: Option<String>,
    date: Option<String>,
    superseded_by: Option<String>,
}

/// Split `---\nkey: value\n---` frontmatter into raw key/value pairs.
fn frontmatter(source: &str) -> Vec<(&str, &str)> {
    let mut lines = source.lines();
    if lines.next() != Some("---") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in lines {
        if line.trim_end() == "---" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            out.push((key.trim(), value.trim()));
        }
    }
    out
}

fn field(fm: &[(&str, &str)], key: &str) -> Option<String> {
    fm.iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.trim_matches('"').to_owned())
        .filter(|v| !v.is_empty() && v != "null")
}

/// `NNNN` number from `NNNN-slug.md`.
fn parse_number(file_name: &str) -> Option<&str> {
    let stem = file_name.strip_suffix(".md")?;
    let (number, _) = stem.split_once('-')?;
    if number.len() == 4 && number.bytes().all(|b| b.is_ascii_digit()) {
        Some(number)
    } else {
        None
    }
}

fn load_records(dir: &Path) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(number) = parse_number(name) else {
            continue;
        };
        let source = fs::read_to_string(&path)?;
        let fm = frontmatter(&source);
        records.push(Record {
            file: name.to_owned(),
            number: number.to_owned(),
            id: field(&fm, "id"),
            title: field(&fm, "title"),
            status: field(&fm, "status"),
            date: field(&fm, "date"),
            superseded_by: field(&fm, "superseded_by"),
        });
    }
    Ok(records)
}

pub fn run() -> Result<()> {
    let dir = workspace::root().join("docs/adr");
    let records = load_records(&dir)?;
    if records.is_empty() {
        bail!("no ADR records found in {}", dir.display());
    }

    let mut violations = Vec::new();
    let mut by_number: BTreeMap<&str, &Record> = BTreeMap::new();

    for record in &records {
        if let Some(previous) = by_number.insert(&record.number, record) {
            violations.push(format!(
                "duplicate number {}: {} and {}",
                record.number, previous.file, record.file
            ));
        }
        match &record.id {
            None => violations.push(format!("{}: missing frontmatter `id`", record.file)),
            Some(id) if *id != format!("ADR-{}", record.number) => violations.push(format!(
                "{}: frontmatter id `{id}` does not match filename number (ADR-{})",
                record.file, record.number
            )),
            _ => {}
        }
        for (key, value) in [
            ("title", &record.title),
            ("status", &record.status),
            ("date", &record.date),
        ] {
            if value.is_none() {
                violations.push(format!("{}: missing frontmatter `{key}`", record.file));
            }
        }
        match record.status.as_deref() {
            Some(status) if !STATUSES.contains(&status) => violations.push(format!(
                "{}: status `{status}` is not one of {STATUSES:?}",
                record.file
            )),
            Some("superseded") if record.superseded_by.is_none() => violations.push(format!(
                "{}: status superseded requires `superseded_by`",
                record.file
            )),
            Some(status) if status != "superseded" && record.superseded_by.is_some() => {
                violations.push(format!(
                    "{}: `superseded_by` is set but status is `{status}`",
                    record.file
                ));
            }
            _ => {}
        }
    }

    let ids: BTreeSet<&str> = records.iter().filter_map(|r| r.id.as_deref()).collect();
    for record in &records {
        if let Some(target) = &record.superseded_by
            && !ids.contains(target.as_str())
        {
            violations.push(format!(
                "{}: superseded_by `{target}` does not resolve to a record",
                record.file
            ));
        }
    }

    let index = fs::read_to_string(dir.join("index.md")).context("read index.md")?;
    let mut indexed_files: BTreeSet<&str> = BTreeSet::new();
    let mut previous: Option<u32> = None;
    for (row, line) in index.lines().enumerate() {
        let Some(rest) = line.strip_prefix("| [") else {
            continue;
        };
        let Some((number, tail)) = rest.split_once("](") else {
            continue;
        };
        if number.len() != 4 || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let target = tail.split(')').next().unwrap_or_default();
        let row_line = row + 1;
        if !dir.join(target).exists() {
            violations.push(format!("index.md:{row_line}: `{target}` does not exist"));
        }
        if !indexed_files.insert(target) {
            violations.push(format!(
                "index.md:{row_line}: `{target}` is listed more than once"
            ));
        }
        let Ok(value) = number.parse::<u32>() else {
            continue;
        };
        if let Some(prev) = previous
            && value <= prev
        {
            violations.push(format!(
                "index.md:{row_line}: row {number} is not after {prev:04}"
            ));
        }
        previous = Some(value);
    }

    for record in &records {
        if !indexed_files.contains(record.file.as_str()) {
            violations.push(format!("{}: not registered in index.md", record.file));
        }
    }

    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("ADR registry violation: {violation}");
        }
        bail!("{} ADR registry violation(s)", violations.len());
    }

    println!(
        "ADR registry: OK ({} records, index in sync)",
        records.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_and_fields() {
        let fm = frontmatter("---\nid: ADR-0001\ntitle: \"X\"\nstatus: accepted\n---\nbody");
        assert_eq!(field(&fm, "id").as_deref(), Some("ADR-0001"));
        assert_eq!(field(&fm, "title").as_deref(), Some("X"));
        assert_eq!(field(&fm, "superseded_by"), None);
    }

    #[test]
    fn parse_number_requires_four_digits() {
        assert!(parse_number("0008-x.md").is_some());
        assert!(parse_number("index.md").is_none());
        assert!(parse_number("08-x.md").is_none());
    }
}
