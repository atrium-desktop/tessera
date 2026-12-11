use std::collections::{BTreeMap, VecDeque};

use crate::interaction_domain::{InteractionDomainId, InteractionGroupId};
use tessera_primitives::{Rect, WindowId};

use super::ActorPrincipal;

const MAX_RETAINED_CHANGES_PER_DOMAIN: usize = 512;

/// Bounded wait predicates over authorized compositor state (ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActorWaitPredicate {
    /// A toplevel joins the specified interaction group.
    ToplevelJoinedGroup { group: InteractionGroupId },
    /// The specified window closes.
    WindowClosed { window: WindowId },
    /// A new directed scene update affects the specified window region.
    /// Establishes visual change only (not UI stability) and requires pixel observation grant.
    WindowRegionUpdated { window: WindowId, region: Rect },
}

impl ActorWaitPredicate {
    pub fn requires_pixel_grant(&self) -> bool {
        matches!(self, Self::WindowRegionUpdated { .. })
    }
}

/// One scoped compositor-ordered fact matched by an [`ActorWaitPredicate`] (ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActorChangeFact {
    ToplevelJoinedGroup {
        group: InteractionGroupId,
        window: WindowId,
    },
    WindowClosed {
        window: WindowId,
    },
    WindowRegionUpdated {
        window: WindowId,
        region: Rect,
    },
}

/// Result of waiting for a scoped compositor change after a view cursor (ADR-0301).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActorWaitOutcome {
    Matched {
        fact: ActorChangeFact,
        view_cursor: String,
    },
    Timeout {
        view_cursor: String,
    },
    Cancelled {
        reason: String,
    },
    Gap {
        reason: String,
    },
}

#[derive(Debug, Clone)]
struct RecordedChange {
    seq: u64,
    fact: ActorChangeFact,
}

#[derive(Debug, Default)]
struct DomainChangeRing {
    next_seq: u64,
    oldest_seq: u64,
    entries: VecDeque<RecordedChange>,
}

/// Bounded per-domain change log serialized at the compositor commit/dispatch ordering point
/// (ADR-0301). External view cursors are opaque strings bound to `(compositor_lifetime, domain,
/// principal_tag, seq)`.
pub struct ActorChangeLog {
    compositor_lifetime: u64,
    domains: BTreeMap<InteractionDomainId, DomainChangeRing>,
}

impl ActorChangeLog {
    pub fn new(compositor_lifetime: u64) -> Self {
        Self {
            compositor_lifetime,
            domains: BTreeMap::new(),
        }
    }

    pub fn compositor_lifetime(&self) -> u64 {
        self.compositor_lifetime
    }

    /// Issue an opaque view cursor at the current ordering point for `(principal, domain)`.
    pub fn current_cursor(
        &self,
        principal: Option<&ActorPrincipal>,
        domain: InteractionDomainId,
    ) -> String {
        let seq = self.domains.get(&domain).map_or(0, |r| r.next_seq);
        encode_cursor(self.compositor_lifetime, domain, principal, seq)
    }

    /// Record a compositor-ordered change fact for `domain` and return its sequence number.
    pub fn record(&mut self, domain: InteractionDomainId, fact: ActorChangeFact) -> u64 {
        let ring = self.domains.entry(domain).or_default();
        ring.next_seq = ring.next_seq.saturating_add(1);
        let seq = ring.next_seq;
        if ring.entries.len() >= MAX_RETAINED_CHANGES_PER_DOMAIN {
            ring.entries.pop_front();
        }
        ring.entries.push_back(RecordedChange { seq, fact });
        ring.oldest_seq = ring.entries.front().map_or(seq, |e| e.seq);
        seq
    }

    /// Validate `after_cursor` for `(principal, domain)` and scan retained changes for the first
    /// authorized match of `predicate`.
    ///
    /// Returns:
    /// - `Ok(Some((fact, new_cursor)))` if a retained change already satisfies `predicate`.
    /// - `Ok(None)` if the cursor is valid and continuous, with no match yet (caller may park a waiter).
    /// - `Err(gap_reason)` if the cursor is malformed, belongs to another principal/domain/lifetime,
    ///   or fell behind the retained ring buffer (`Gap`).
    pub fn check_retained(
        &self,
        principal: Option<&ActorPrincipal>,
        domain: InteractionDomainId,
        after_cursor: &str,
        predicate: &ActorWaitPredicate,
        permits_window: impl Fn(WindowId) -> bool,
    ) -> Result<Option<(ActorChangeFact, String)>, String> {
        let after_seq = decode_cursor(after_cursor, self.compositor_lifetime, domain, principal)?;
        let Some(ring) = self.domains.get(&domain) else {
            return if after_seq == 0 {
                Ok(None)
            } else {
                Err("view cursor is ahead of domain change history".into())
            };
        };
        if after_seq > ring.next_seq {
            return Err("view cursor is ahead of domain change history".into());
        }
        if !ring.entries.is_empty() && after_seq.saturating_add(1) < ring.oldest_seq {
            return Err(
                "view cursor fell behind retained change history; fresh observation required"
                    .into(),
            );
        }
        for entry in &ring.entries {
            if entry.seq <= after_seq {
                continue;
            }
            if fact_matches_predicate(&entry.fact, predicate, &permits_window) {
                let cursor = encode_cursor(self.compositor_lifetime, domain, principal, entry.seq);
                return Ok(Some((entry.fact.clone(), cursor)));
            }
        }
        Ok(None)
    }
}

pub fn fact_matches_predicate(
    fact: &ActorChangeFact,
    predicate: &ActorWaitPredicate,
    permits_window: &impl Fn(WindowId) -> bool,
) -> bool {
    match (fact, predicate) {
        (
            ActorChangeFact::ToplevelJoinedGroup { group, window },
            ActorWaitPredicate::ToplevelJoinedGroup {
                group: target_group,
            },
        ) => group == target_group && permits_window(*window),
        (
            ActorChangeFact::WindowClosed { window },
            ActorWaitPredicate::WindowClosed { window: target },
        ) => window == target && permits_window(*window),
        (
            ActorChangeFact::WindowRegionUpdated { window, region },
            ActorWaitPredicate::WindowRegionUpdated {
                window: target,
                region: target_region,
            },
        ) => {
            window == target && permits_window(*window) && rects_intersect(*region, *target_region)
        }
        _ => false,
    }
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    if a.size.w <= 0 || a.size.h <= 0 || b.size.w <= 0 || b.size.h <= 0 {
        return false;
    }
    let ax2 = a.origin.x.saturating_add(a.size.w);
    let ay2 = a.origin.y.saturating_add(a.size.h);
    let bx2 = b.origin.x.saturating_add(b.size.w);
    let by2 = b.origin.y.saturating_add(b.size.h);
    a.origin.x < bx2 && ax2 > b.origin.x && a.origin.y < by2 && ay2 > b.origin.y
}

fn principal_tag(principal: Option<&ActorPrincipal>) -> &str {
    principal.map_or("_local", ActorPrincipal::as_str)
}

fn encode_cursor(
    lifetime: u64,
    domain: InteractionDomainId,
    principal: Option<&ActorPrincipal>,
    seq: u64,
) -> String {
    format!(
        "v1:{lifetime}:{}:{}:{seq}",
        domain.0,
        principal_tag(principal)
    )
}

fn decode_cursor(
    cursor: &str,
    expected_lifetime: u64,
    expected_domain: InteractionDomainId,
    expected_principal: Option<&ActorPrincipal>,
) -> Result<u64, String> {
    let mut parts = cursor.splitn(5, ':');
    let version = parts
        .next()
        .ok_or_else(|| "invalid view cursor".to_owned())?;
    if version != "v1" {
        return Err("unsupported view cursor version".into());
    }
    let lifetime: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "invalid view cursor lifetime".to_owned())?;
    if lifetime != expected_lifetime {
        return Err("view cursor belongs to a previous compositor lifetime".into());
    }
    let domain_id: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "invalid view cursor domain".to_owned())?;
    if domain_id != expected_domain.0 {
        return Err("view cursor belongs to a different interaction domain".into());
    }
    let p_tag = parts
        .next()
        .ok_or_else(|| "invalid view cursor principal".to_owned())?;
    if p_tag != principal_tag(expected_principal) {
        return Err("view cursor belongs to a different principal".into());
    }
    let seq: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "invalid view cursor sequence".to_owned())?;
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_log_catches_immediate_commits_and_detects_overflow_gaps() {
        let mut log = ActorChangeLog::new(77);
        let p = ActorPrincipal::new("agent-a").unwrap();
        let other = ActorPrincipal::new("agent-b").unwrap();
        let domain = InteractionDomainId(2);
        let group = InteractionGroupId(1);

        let c0 = log.current_cursor(Some(&p), domain);
        // Dialog opens immediately after observation before caller calls wait().
        log.record(
            domain,
            ActorChangeFact::ToplevelJoinedGroup {
                group,
                window: WindowId(55),
            },
        );
        let matched = log
            .check_retained(
                Some(&p),
                domain,
                &c0,
                &ActorWaitPredicate::ToplevelJoinedGroup { group },
                |_| true,
            )
            .unwrap()
            .expect("retained fact must match");
        assert_eq!(
            matched.0,
            ActorChangeFact::ToplevelJoinedGroup {
                group,
                window: WindowId(55)
            }
        );
        // Different principal cannot resume this cursor.
        assert!(
            log.check_retained(
                Some(&other),
                domain,
                &c0,
                &ActorWaitPredicate::ToplevelJoinedGroup { group },
                |_| true,
            )
            .is_err()
        );
        // Overflow past MAX_RETAINED_CHANGES_PER_DOMAIN triggers a Gap.
        for i in 0..(MAX_RETAINED_CHANGES_PER_DOMAIN + 10) {
            log.record(
                domain,
                ActorChangeFact::WindowClosed {
                    window: WindowId(1000 + i as u64),
                },
            );
        }
        assert!(
            log.check_retained(
                Some(&p),
                domain,
                &c0,
                &ActorWaitPredicate::WindowClosed {
                    window: WindowId(9999)
                },
                |_| true,
            )
            .is_err()
        );
    }
}
