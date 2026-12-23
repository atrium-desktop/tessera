//! Documentation link, anchor, and audience-boundary gate.
//!
//! Fails closed on:
//! 1. **Link targets** — every inline relative link resolves inside the repo.
//! 2. **Anchors** — every `#fragment` resolves to a GitHub-style heading slug.
//! 3. **Scope firewall** — public quadrants (`tutorials/`, `how-to/`,
//!    `reference/`, `explanation/`) never link into `docs/dev/**`.

use crate::error::{Context, Result, bail};
use crate::workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

const PUBLIC_QUADRANTS: [&str; 4] = [
    "docs/tutorials",
    "docs/how-to",
    "docs/reference",
    "docs/explanation",
];

const FRONT_DOORS: [&str; 3] = ["README.md", "CONTRIBUTING.md", "docs/index.md"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    line: usize,
    target: String,
}

/// GitHub's heading slug: lower-case, spaces to hyphens, punctuation dropped.
fn slug(heading: &str) -> String {
    let mut out = String::new();
    for ch in heading.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if ch == ' ' {
            out.push('-');
        }
    }
    out
}

/// Every heading anchor a Markdown document exposes.
fn anchors(markdown: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut fenced = false;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if !(1..=6).contains(&hashes) {
            continue;
        }
        let text = trimmed[hashes..].trim_start();
        if text.is_empty() {
            continue;
        }
        let base = slug(text);
        let occurrence = seen.entry(base.clone()).or_insert(0);
        found.insert(if *occurrence == 0 {
            base
        } else {
            format!("{base}-{occurrence}")
        });
        *occurrence += 1;
    }
    found
}

/// Inline links `[text](target "title")`, skipping fenced code blocks.
fn links(markdown: &str) -> Vec<Link> {
    let mut found = Vec::new();
    let mut fenced = false;
    for (index, line) in markdown.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        for target in destinations(line) {
            found.push(Link {
                line: index + 1,
                target,
            });
        }
    }
    found
}

fn destinations(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = line[cursor..].find("](") {
        let start = cursor + offset + 2;
        let rest = &line[start..];
        let mut depth = 0usize;
        let mut end = None;
        for (position, ch) in rest.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = Some(position);
                    break;
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        let Some(end) = end else { break };
        let raw = rest[..end].trim();
        let destination = match raw.strip_prefix('<').and_then(|r| r.split_once('>')) {
            Some((path, _)) => path.trim(),
            None => raw.split_whitespace().next().unwrap_or_default(),
        };
        if !destination.is_empty() {
            found.push(destination.to_owned());
        }
        cursor = start + end + 1;
        if cursor >= line.len() {
            break;
        }
    }
    found
}

fn is_relative(target: &str) -> bool {
    !(target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("mailto:")
        || target.starts_with("tel:"))
}

fn is_public_quadrant(shown: &str) -> bool {
    PUBLIC_QUADRANTS
        .iter()
        .any(|prefix| shown.starts_with(prefix))
}

fn split_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (target, None),
    }
}

pub fn run() -> Result<()> {
    let root = workspace::root();
    let documents = workspace::files(&root, |path| path.extension().is_some_and(|e| e == "md"))?;
    let mut violations = Vec::new();

    let mut anchor_cache: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for document in &documents {
        let text = fs::read_to_string(document)
            .with_context(|| format!("reading {}", document.display()))?;
        anchor_cache.insert(document.clone(), anchors(&text));
    }

    for document in &documents {
        let shown = workspace::display(document);
        let text = fs::read_to_string(document)?;
        let public = is_public_quadrant(&shown) && !FRONT_DOORS.contains(&shown.as_str());

        for link in links(&text) {
            let target = link.target.as_str();
            if !is_relative(target) || target.contains("NNNN") || target.contains('<') {
                continue;
            }
            let (path, fragment) = split_target(target);
            let resolved = if path.is_empty() {
                document.clone()
            } else {
                let joined = document.parent().unwrap_or(&root).join(path);
                joined.canonicalize().unwrap_or(joined)
            };
            if !resolved.starts_with(&root) {
                violations.push(format!(
                    "{shown}:{}: `{target}` escapes the repository",
                    link.line
                ));
                continue;
            }
            if !resolved.exists() {
                violations.push(format!(
                    "{shown}:{}: `{target}` does not resolve",
                    link.line
                ));
                continue;
            }
            if let Some(fragment) = fragment
                && !fragment.is_empty()
            {
                let known = match anchor_cache.get(&resolved) {
                    Some(known) => known,
                    None => {
                        let entry = anchors(&fs::read_to_string(&resolved)?);
                        anchor_cache.insert(resolved.clone(), entry);
                        &anchor_cache[&resolved]
                    }
                };
                if !known.contains(fragment) {
                    violations.push(format!(
                        "{shown}:{}: `#{fragment}` is not a heading in {}",
                        link.line,
                        workspace::display(&resolved)
                    ));
                }
            }
            if public {
                let shown_target = workspace::display(&resolved);
                if shown_target.starts_with("docs/dev/") {
                    violations.push(format!(
                        "{shown}:{}: public documentation links into internal `{shown_target}`",
                        link.line
                    ));
                }
            }
        }
    }

    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("docs: {violation}");
        }
        bail!("{} documentation violation(s)", violations.len());
    }
    println!(
        "Documentation: OK ({} documents, links and anchors resolve)",
        documents.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_github_kebab_case() {
        assert_eq!(slug("Build & Run Guide"), "build--run-guide");
        assert_eq!(slug("`system/` Mirrors"), "system-mirrors");
    }

    #[test]
    fn anchors_ignore_fenced_code() {
        let text = "# Title\n## Real Heading\n```text\n# not a heading\n```\n";
        let found = anchors(text);
        assert!(found.contains("title"));
        assert!(found.contains("real-heading"));
        assert!(!found.contains("not-a-heading"));
    }

    #[test]
    fn links_skip_code_and_read_titles() {
        let text = "[a](one.md) [b](two.md \"title\") [c](<spaced path.md>)\n\
                    ```\n[f](ignored.md)\n```\n";
        let found = links(text);
        assert_eq!(
            found.iter().map(|l| l.target.as_str()).collect::<Vec<_>>(),
            ["one.md", "two.md", "spaced path.md"]
        );
    }
}
