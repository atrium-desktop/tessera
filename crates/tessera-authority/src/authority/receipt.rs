use std::collections::{BTreeMap, VecDeque};

use crate::interaction_domain::InteractionDomainId;
use tessera_primitives::WindowId;

use super::{ActorActionReceipt, ActorActionRefusal, ActorPrincipal};

const MAX_RETAINED_DISPOSITIONS: usize = 4_096;
const MAX_DISPOSITIONS_PER_PRINCIPAL: usize = 512;

/// A numeric reservation is unique only within the issuing compositor process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActorActionKey {
    pub compositor_lifetime: u64,
    pub action_id: u64,
}

/// Authoritative disposition of one pre-reserved Actor action key (ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionDisposition {
    /// Admitted on the compositor main loop, outbound dispatch in flight.
    Pending,
    /// Refused before any outbound input was produced.
    Refused { refusal: ActorActionRefusal },
    /// Dispatched to the target application seat with a complete receipt.
    Dispatched { receipt: ActorActionReceipt },
    /// Failure occurred after partial outbound delivery; caller must re-observe.
    Uncertain { applied_count: u32, reason: String },
    /// Evicted, never admitted, or compositor restarted since key reservation.
    Unknown,
}

struct RetainedDisposition {
    principal: Option<ActorPrincipal>,
    interaction_domain: InteractionDomainId,
    target_window: Option<WindowId>,
    disposition: ActionDisposition,
}

/// Bounded, transient control-plane disposition table for reply recovery within
/// one compositor lifetime (ADR-0301).
pub struct ActionDispositionRegistry {
    compositor_lifetime: u64,
    entries: BTreeMap<u64, RetainedDisposition>,
    order: VecDeque<u64>,
}

impl ActionDispositionRegistry {
    pub fn new(compositor_lifetime: u64) -> Self {
        Self {
            compositor_lifetime,
            entries: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn compositor_lifetime(&self) -> u64 {
        self.compositor_lifetime
    }

    fn reserve_slot(
        &mut self,
        principal: Option<&ActorPrincipal>,
    ) -> Result<(), ActorActionRefusal> {
        if let Some(p) = principal {
            let count = self
                .entries
                .values()
                .filter(|e| e.principal.as_ref() == Some(p))
                .count();
            if count >= MAX_DISPOSITIONS_PER_PRINCIPAL && !self.evict_oldest_terminal_for(Some(p)) {
                return Err(ActorActionRefusal::CapacityExhausted);
            }
        }
        if self.entries.len() >= MAX_RETAINED_DISPOSITIONS && !self.evict_oldest_terminal_for(None)
        {
            return Err(ActorActionRefusal::CapacityExhausted);
        }
        Ok(())
    }

    /// Reserve capacity and mark an action as `Pending` before any outbound input is produced.
    /// Evicts the oldest terminal entry if global or per-principal bounds are reached.
    /// Refuses with [`ActorActionRefusal::CapacityExhausted`] if all retained slots are `Pending`.
    pub fn mark_pending(
        &mut self,
        action_id: u64,
        principal: Option<ActorPrincipal>,
        interaction_domain: InteractionDomainId,
        target_window: WindowId,
    ) -> Result<(), ActorActionRefusal> {
        self.reserve_slot(principal.as_ref())?;
        self.entries.insert(
            action_id,
            RetainedDisposition {
                principal,
                interaction_domain,
                target_window: Some(target_window),
                disposition: ActionDisposition::Pending,
            },
        );
        self.order.push_back(action_id);
        Ok(())
    }

    /// Record a terminal refusal before any outbound input was produced.
    pub fn record_refused(
        &mut self,
        action_id: u64,
        principal: Option<ActorPrincipal>,
        interaction_domain: InteractionDomainId,
        target_window: Option<WindowId>,
        refusal: ActorActionRefusal,
    ) {
        if let Some(entry) = self.entries.get_mut(&action_id) {
            entry.disposition = ActionDisposition::Refused { refusal };
            return;
        }
        if self.reserve_slot(principal.as_ref()).is_ok() {
            self.entries.insert(
                action_id,
                RetainedDisposition {
                    principal,
                    interaction_domain,
                    target_window,
                    disposition: ActionDisposition::Refused { refusal },
                },
            );
            self.order.push_back(action_id);
        }
    }

    /// Publish a terminal dispatched receipt before sending the IPC reply (ADR-0301).
    pub fn record_dispatched(&mut self, receipt: ActorActionReceipt) {
        if let Some(entry) = self.entries.get_mut(&receipt.action_id) {
            entry.target_window = Some(receipt.target_window);
            entry.disposition = ActionDisposition::Dispatched { receipt };
        }
    }

    /// Publish an uncertain outcome after partial delivery.
    pub fn record_uncertain(&mut self, action_id: u64, applied_count: u32, reason: String) {
        if let Some(entry) = self.entries.get_mut(&action_id) {
            entry.disposition = ActionDisposition::Uncertain {
                applied_count,
                reason,
            };
        }
    }

    /// Look up the disposition of `action_id` for `caller_principal` in `interaction_domain`.
    ///
    /// - Rechecks live domain & window read grants (`permits_domain`, `permits_window`).
    /// - A denied lookup reveals no record existence (returns `Err("out of scope")`).
    /// - Different principal or evicted/missing record returns `Unknown` (never leaking another
    ///   principal's receipt).
    pub fn lookup(
        &self,
        caller_principal: Option<&ActorPrincipal>,
        interaction_domain: InteractionDomainId,
        key: ActorActionKey,
        permits_domain: impl FnOnce(InteractionDomainId) -> bool,
        permits_window: impl FnOnce(WindowId) -> bool,
    ) -> Result<ActionDisposition, &'static str> {
        if !permits_domain(interaction_domain) {
            return Err("out of scope");
        }
        if key.compositor_lifetime != self.compositor_lifetime {
            return Ok(ActionDisposition::Unknown);
        }
        let Some(entry) = self.entries.get(&key.action_id) else {
            return Ok(ActionDisposition::Unknown);
        };
        if entry.interaction_domain != interaction_domain {
            return Ok(ActionDisposition::Unknown);
        }
        if entry.principal.as_ref() != caller_principal {
            return Ok(ActionDisposition::Unknown);
        }
        if let Some(window) = entry.target_window
            && !permits_window(window)
        {
            return Err("out of scope");
        }
        Ok(entry.disposition.clone())
    }

    fn evict_oldest_terminal_for(&mut self, principal: Option<&ActorPrincipal>) -> bool {
        let mut victim_pos = None;
        for (idx, id) in self.order.iter().enumerate() {
            let Some(entry) = self.entries.get(id) else {
                victim_pos = Some(idx);
                break;
            };
            if matches!(entry.disposition, ActionDisposition::Pending) {
                continue;
            }
            if principal.is_none() || entry.principal.as_ref() == principal {
                victim_pos = Some(idx);
                break;
            }
        }
        if let Some(pos) = victim_pos {
            if let Some(id) = self.order.remove(pos) {
                self.entries.remove(&id);
            }
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_share_the_actor_budget_and_cannot_evict_pending_actions() {
        let mut reg = ActionDispositionRegistry::new(42);
        let actor = Some(principal("agent"));
        let domain = InteractionDomainId(2);
        reg.mark_pending(1, actor.clone(), domain, WindowId(1))
            .unwrap();
        for id in 2..=(MAX_DISPOSITIONS_PER_PRINCIPAL as u64 + 2) {
            reg.record_refused(
                id,
                actor.clone(),
                domain,
                None,
                ActorActionRefusal::WindowGone,
            );
        }
        assert_eq!(reg.entries.len(), MAX_DISPOSITIONS_PER_PRINCIPAL);
        assert_eq!(reg.entries[&1].disposition, ActionDisposition::Pending);
        assert!(!reg.entries.contains_key(&2));
    }

    fn principal(name: &str) -> ActorPrincipal {
        ActorPrincipal::new(name).unwrap()
    }

    #[test]
    fn receipt_lookup_is_principal_and_scope_bound_without_leaking_existence() {
        let mut reg = ActionDispositionRegistry::new(42);
        let p_a = principal("agent-a");
        let p_b = principal("agent-b");
        let domain = InteractionDomainId(2);
        let win = WindowId(7);

        let key = ActorActionKey {
            compositor_lifetime: 42,
            action_id: 1,
        };
        reg.mark_pending(1, Some(p_a.clone()), domain, win).unwrap();
        assert_eq!(
            reg.lookup(Some(&p_a), domain, key, |_| true, |_| true),
            Ok(ActionDisposition::Pending)
        );
        let receipt = ActorActionReceipt {
            action_id: 1,
            compositor_lifetime: 42,
            interaction_domain: domain,
            target_window: win,
            authority_revision: 5,
            actions_applied: 1,
            committed_mono_ms: 1234,
            view_cursor: "v1:42:2:9".into(),
        };
        reg.record_dispatched(receipt.clone());

        // Same principal on a new connection recovers the receipt.
        assert_eq!(
            reg.lookup(Some(&p_a), domain, key, |_| true, |_| true),
            Ok(ActionDisposition::Dispatched { receipt })
        );
        // Different principal sees Unknown (no cross-principal leak).
        assert_eq!(
            reg.lookup(Some(&p_b), domain, key, |_| true, |_| true),
            Ok(ActionDisposition::Unknown)
        );
        // Narrowed domain or window scope denies without revealing existence.
        assert!(
            reg.lookup(Some(&p_a), domain, key, |_| false, |_| true)
                .is_err()
        );
        assert!(
            reg.lookup(Some(&p_a), domain, key, |_| true, |_| false)
                .is_err()
        );
        // Identical principal, domain and ID in another lifetime cannot alias this receipt.
        assert_eq!(
            reg.lookup(
                Some(&p_a),
                domain,
                ActorActionKey {
                    compositor_lifetime: 41,
                    ..key
                },
                |_| true,
                |_| true
            ),
            Ok(ActionDisposition::Unknown)
        );
        assert_eq!(
            reg.lookup(
                Some(&p_a),
                domain,
                ActorActionKey {
                    action_id: 999,
                    ..key
                },
                |_| true,
                |_| true
            ),
            Ok(ActionDisposition::Unknown)
        );
    }
}
