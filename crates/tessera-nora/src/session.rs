//! Modular multi-turn session facade for Nora (ADR-0341).
//!
//! Keeps Nora's conversational memory, policy enforcement, and unified desktop
//! entry execution cleanly encapsulated behind one embeddable session API so
//! any future frontend (CLI, overlay, voice, daemon) can attach without
//! duplicating orchestration logic.

use std::collections::VecDeque;

use crate::planner::NoraProvider;
use crate::policy::NoraPolicy;
use crate::steward::{ConfirmationHandler, DesktopBackend, Steward, StewardReport};

/// Default upper bound on retained conversation turns per session.
pub const DEFAULT_MAX_HISTORY: usize = 32;

/// One completed user/Nora exchange.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TurnRecord {
    pub prompt: String,
    pub report: StewardReport,
}

/// High-cohesion, frontend-agnostic Nora session wrapping [`Steward`] and a
/// bounded turn history.
pub struct NoraSession<B, P, C> {
    steward: Steward<B, P, C>,
    history: VecDeque<TurnRecord>,
    max_history: usize,
}

impl<B, P, C> NoraSession<B, P, C>
where
    B: DesktopBackend,
    P: NoraProvider,
    C: ConfirmationHandler<B>,
{
    pub fn new(backend: B, provider: P, confirm: C, policy: NoraPolicy) -> Self {
        Self {
            steward: Steward::with_policy(backend, provider, confirm, policy),
            history: VecDeque::new(),
            max_history: DEFAULT_MAX_HISTORY,
        }
    }

    pub fn with_max_history(mut self, max_history: usize) -> Self {
        self.max_history = max_history.max(1);
        while self.history.len() > self.max_history {
            self.history.pop_front();
        }
        self
    }

    pub fn send(&mut self, prompt: &str) -> Result<StewardReport, String> {
        let report = self.steward.handle(prompt)?;
        if self.history.len() == self.max_history {
            self.history.pop_front();
        }
        self.history.push_back(TurnRecord {
            prompt: prompt.to_string(),
            report: report.clone(),
        });
        Ok(report)
    }

    pub fn history(&self) -> &VecDeque<TurnRecord> {
        &self.history
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    pub fn steward_mut(&mut self) -> &mut Steward<B, P, C> {
        &mut self.steward
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::LocalIntentProvider;
    use serde_json::{Value, json};
    use std::io;
    use tessera_protocol::{DesktopContextSnapshot, EntryDescriptor, EntryRisk};

    struct StubBackend;
    impl DesktopBackend for StubBackend {
        fn list_entries(&mut self) -> io::Result<Vec<EntryDescriptor>> {
            Ok(tessera_protocol::entry_catalog())
        }
        fn get_desktop_context(&mut self) -> io::Result<DesktopContextSnapshot> {
            Ok(DesktopContextSnapshot::default())
        }
        fn invoke_entry(
            &mut self,
            id: &str,
            _params: Value,
        ) -> io::Result<(String, EntryRisk, Value)> {
            let risk =
                tessera_protocol::entry_descriptor(id).map_or(EntryRisk::Reversible, |d| d.risk);
            Ok((id.to_string(), risk, json!({ "ok": true })))
        }
    }

    struct DenyAll;
    impl ConfirmationHandler<StubBackend> for DenyAll {
        fn confirm(
            &mut self,
            _: &mut StubBackend,
            _: &EntryDescriptor,
            _: &Value,
            _: &str,
        ) -> Result<bool, String> {
            Ok(false)
        }
    }

    #[test]
    fn session_retains_bounded_turn_history() {
        let mut session = NoraSession::new(
            StubBackend,
            LocalIntentProvider,
            DenyAll,
            NoraPolicy::default(),
        )
        .with_max_history(2);
        session.send("mute").unwrap();
        session.send("set volume to 30%").unwrap();
        session.send("status").unwrap();
        assert_eq!(session.history().len(), 2);
        assert_eq!(session.history()[0].prompt, "set volume to 30%");
        assert_eq!(session.history()[1].prompt, "status");
    }
}
