//! Declarative entry-level policy plane for Nora (ADR-0341 `[INV-NORA-03]`).
//!
//! Rules target exact entry ids (e.g. `window.close`), domain wildcards
//! (e.g. `audio.*`), or `*`, with strict fail-closed precedence:
//!
//! 1. Any matching `Deny` wins unconditionally.
//! 2. Exact entry id rule.
//! 3. Domain wildcard rule (`<domain>.*`).
//! 4. Global wildcard rule (`*`).
//! 5. Default by `EntryRisk` (`ReadOnly`/`Reversible` -> `Allow`,
//!    `Disruptive`/`Sensitive` -> `Ask`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tessera_protocol::EntryDescriptor;

/// Action taken by Nora before dispatching a desktop entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    /// Execute within the connection's authorized compositor scope.
    Allow,
    /// Require explicit human confirmation (`PickConfirm` or interactive prompt).
    Ask,
    /// Refuse unconditionally without prompting or dispatching.
    Deny,
}

/// Declarative user policy governing Nora's autonomous vs gated entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NoraPolicy {
    #[serde(default)]
    pub rules: BTreeMap<String, PolicyDecision>,
}

impl NoraPolicy {
    /// Resolve the effective policy decision for `entry`.
    pub fn evaluate(&self, entry: &EntryDescriptor) -> PolicyDecision {
        let domain_key = format!("{}.*", entry.domain);
        let exact = self.rules.get(&entry.id).copied();
        let domain = self.rules.get(&domain_key).copied();
        let global = self.rules.get("*").copied();

        // [INV-NORA-03]: explicit Deny always overrides any broader or narrower Allow/Ask.
        if matches!(exact, Some(PolicyDecision::Deny))
            || matches!(domain, Some(PolicyDecision::Deny))
            || matches!(global, Some(PolicyDecision::Deny))
        {
            return PolicyDecision::Deny;
        }

        if let Some(decision) = exact.or(domain).or(global) {
            return decision;
        }

        if entry.risk.requires_confirmation() {
            PolicyDecision::Ask
        } else {
            PolicyDecision::Allow
        }
    }

    /// Canonical user policy path: `$XDG_CONFIG_HOME/tessera/nora-policy.json`
    /// or `$HOME/.config/tessera/nora-policy.json`.
    pub fn default_path() -> Option<PathBuf> {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("tessera").join("nora-policy.json"));
        }
        std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| {
            PathBuf::from(h)
                .join(".config")
                .join("tessera")
                .join("nora-policy.json")
        })
    }

    /// Load a policy file if present; returns `Ok(Self::default())` when absent
    /// and fails closed on malformed JSON.
    pub fn load_optional(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map_err(|e| format!("invalid Nora policy file {}: {e}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(format!(
                "failed to read Nora policy file {}: {err}",
                path.display()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inv_nora_policy_precedence_and_deny_override() {
        let vol = tessera_protocol::entry_descriptor("audio.set_volume").unwrap();
        let mic = tessera_protocol::entry_descriptor("audio.toggle_mic_mute").unwrap();
        let close = tessera_protocol::entry_descriptor("window.close").unwrap();
        let power_off = tessera_protocol::entry_descriptor("session.power_off").unwrap();

        // Default policy follows EntryRisk.
        let default = NoraPolicy::default();
        assert_eq!(default.evaluate(&vol), PolicyDecision::Allow);
        assert_eq!(default.evaluate(&mic), PolicyDecision::Ask);
        assert_eq!(default.evaluate(&close), PolicyDecision::Ask);
        assert_eq!(default.evaluate(&power_off), PolicyDecision::Ask);

        // Explicit Deny on domain wildcard overrides exact Allow (fail-closed).
        let mut policy = NoraPolicy::default();
        policy.rules.insert("audio.*".into(), PolicyDecision::Deny);
        policy
            .rules
            .insert("audio.set_volume".into(), PolicyDecision::Allow);
        assert_eq!(policy.evaluate(&vol), PolicyDecision::Deny);
        assert_eq!(policy.evaluate(&mic), PolicyDecision::Deny);

        // Exact rule overrides domain wildcard when neither is Deny.
        let mut custom = NoraPolicy::default();
        custom.rules.insert("window.*".into(), PolicyDecision::Ask);
        custom
            .rules
            .insert("window.close".into(), PolicyDecision::Deny);
        assert_eq!(custom.evaluate(&close), PolicyDecision::Deny);
    }
}
