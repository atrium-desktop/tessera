//! One ephemeral desktop lease. Only the frame owner activates it after
//! compositor consent. No persisted grant can stand in for that consent.
use super::ActorBinding;
use std::time::{Duration, Instant};

pub const DESKTOP_CONTROL_LIMIT: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct DesktopLease {
    holder: Option<Holder>,
    generation: u64,
}

struct Holder {
    actor: ActorBinding,
    deadline: Instant,
    paused: bool,
}

impl DesktopLease {
    pub fn owner(&self, now: Instant) -> Option<&ActorBinding> {
        self.holder
            .as_ref()
            .filter(|h| now < h.deadline)
            .map(|h| &h.actor)
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        self.holder.as_ref().map_or(Duration::ZERO, |h| {
            h.deadline.saturating_duration_since(now)
        })
    }

    pub fn generation(&self, now: Instant) -> Option<u64> {
        self.holder
            .as_ref()
            .filter(|h| !h.paused && now < h.deadline)
            .map(|_| self.generation)
    }

    pub fn can_start(&self, actor: &ActorBinding, now: Instant) -> bool {
        actor.principal.is_some()
            && self
                .owner(now)
                .is_none_or(|owner| owner == actor && self.generation(now).is_none())
    }

    pub fn start_confirmed(
        &mut self,
        actor: ActorBinding,
        lease_deadline: Instant,
        now: Instant,
    ) -> Result<(), String> {
        if !self.can_start(&actor, now) || now >= lease_deadline {
            return Err("desktop unavailable or control request expired".into());
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or("desktop generation exhausted")?;
        self.holder = Some(Holder {
            actor,
            deadline: lease_deadline.min(now + DESKTOP_CONTROL_LIMIT),
            paused: false,
        });
        Ok(())
    }

    /// A first-use prompt interrupted an active handoff. Consent covers
    /// this one operation and resumption of the same unexpired reservation.
    /// Neither the initial deadline nor the transport deadline can move.
    pub fn resume_confirmed(
        &mut self,
        actor: &ActorBinding,
        previous: u64,
        now: Instant,
    ) -> Result<(), String> {
        if self.owner(now) != Some(actor)
            || previous != self.generation
            || self.generation(now).is_some()
        {
            return Err("desktop reservation changed during confirmation".into());
        }
        let deadline = self
            .holder
            .as_ref()
            .ok_or("missing desktop reservation")?
            .deadline;
        self.start_confirmed(actor.clone(), deadline, now)
    }

    pub fn pause(&mut self) {
        if let Some(holder) = &mut self.holder {
            holder.paused = true;
        }
    }

    pub fn end(&mut self) {
        self.holder = None;
    }

    pub fn disconnect(&mut self, connection: u64) {
        if self
            .holder
            .as_ref()
            .is_some_and(|h| h.actor.connection_id == connection)
        {
            self.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{ActorPrincipal, ActorSessionId};

    fn actor(id: u64) -> ActorBinding {
        ActorBinding {
            session: ActorSessionId(id),
            connection_id: id,
            principal: Some(ActorPrincipal::new("paired").unwrap()),
        }
    }

    #[test]
    fn same_principal_cannot_inherit_control_across_connections() {
        let mut lease = DesktopLease::default();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(600);
        lease.start_confirmed(actor(1), deadline, now).unwrap();
        let first = lease.generation(now).unwrap();
        assert!(!lease.can_start(&actor(1), now));
        assert!(lease.start_confirmed(actor(2), deadline, now).is_err());
        lease.pause();
        assert_eq!(lease.generation(now), None);
        assert!(!lease.can_start(&actor(2), now));
        lease.start_confirmed(actor(1), deadline, now).unwrap();
        assert_ne!(lease.generation(now).unwrap(), first);
        lease.disconnect(2);
        assert_eq!(lease.owner(now), Some(&actor(1)));
        assert_eq!(lease.owner(now + DESKTOP_CONTROL_LIMIT), None);
        lease.disconnect(1);
        assert_eq!(lease.owner(now), None);
    }

    #[test]
    fn operation_consent_cannot_reopen_or_extend_a_handoff() {
        let mut lease = DesktopLease::default();
        let now = Instant::now();
        let deadline = now + Duration::from_secs(90);
        lease.start_confirmed(actor(1), deadline, now).unwrap();
        let epoch = lease.generation(now).unwrap();
        lease.pause();
        assert!(lease.resume_confirmed(&actor(2), epoch, now).is_err());
        lease
            .resume_confirmed(&actor(1), epoch, now + Duration::from_secs(30))
            .unwrap();
        let next = lease.generation(now).unwrap();
        assert_ne!(epoch, next);
        assert_eq!(lease.generation(deadline), None);
        lease.pause();
        assert!(lease.resume_confirmed(&actor(1), epoch, now).is_err());
        lease.end();
        assert!(lease.resume_confirmed(&actor(1), next, now).is_err());
    }

    #[test]
    fn transport_deadline_and_anonymous_callers_fail_closed() {
        let mut lease = DesktopLease::default();
        let now = Instant::now();
        let until = now + Duration::from_secs(2);
        let mut anonymous = actor(1);
        anonymous.principal = None;
        assert!(lease.start_confirmed(anonymous, until, now).is_err());
        assert!(lease.start_confirmed(actor(1), until, until).is_err());
        lease.start_confirmed(actor(1), until, now).unwrap();
        assert_eq!(lease.generation(until), None);
    }
}
