//! Who may prove on a target: one lane at a time. A lease is held from `proof_begin` to
//! `proof_end`, and lapses when the session ends or nothing happened for [`IDLE`]. Only the user
//! takes it away from a lane ([`Leases::release`] without a proof).

use std::collections::HashMap;

use devbench_proto::{LaneId, ProofId, ProofLease, SessionId};

/// A lease nobody used for this long (seconds) is free again.
pub const IDLE: u64 = 20 * 60;

#[derive(Debug, Clone)]
struct Held {
    lease: ProofLease,
    last_used: u64,
}

#[derive(Debug, Default)]
pub struct Leases {
    held: HashMap<String, Held>,
}

#[derive(Debug, PartialEq)]
pub enum Take {
    Got,
    /// Another lane holds the target.
    Busy(ProofLease),
}

impl Leases {
    /// Takes `target` for a proof, unless another lane holds it. The same lane takes it over
    /// from its own earlier proof.
    pub fn take(&mut self, target: &str, lane: LaneId, session: SessionId, proof: ProofId, now: u64) -> Take {
        self.expire(now);
        if let Some(h) = self.held.get(target)
            && h.lease.lane != lane
        {
            return Take::Busy(h.lease.clone());
        }
        let lease = ProofLease { target: target.to_string(), lane, session, proof, since: now };
        self.held.insert(target.to_string(), Held { lease, last_used: now });
        Take::Got
    }

    /// The proof did something: its lease does not lapse yet.
    pub fn touch(&mut self, proof: ProofId, now: u64) {
        for h in self.held.values_mut().filter(|h| h.lease.proof == proof) {
            h.last_used = now;
        }
    }

    /// Frees `target`: the proof's own lease (`Some`), or whoever holds it (`None`, the user).
    pub fn release(&mut self, target: &str, proof: Option<ProofId>) -> bool {
        match self.held.get(target) {
            Some(h) if proof.is_none_or(|p| p == h.lease.proof) => self.held.remove(target).is_some(),
            _ => false,
        }
    }

    /// The session ended: its leases go.
    pub fn release_session(&mut self, session: SessionId) {
        self.held.retain(|_, h| h.lease.session != session);
    }

    pub fn expire(&mut self, now: u64) {
        self.held.retain(|_, h| now.saturating_sub(h.last_used) < IDLE);
    }

    pub fn list(&mut self, now: u64) -> Vec<ProofLease> {
        self.expire(now);
        let mut all: Vec<ProofLease> = self.held.values().map(|h| h.lease.clone()).collect();
        all.sort_by(|a, b| a.target.cmp(&b.target));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_lane_at_a_time_and_the_same_lane_again() {
        let mut l = Leases::default();
        assert_eq!(l.take("local", 1, 10, 100, 0), Take::Got);
        let Take::Busy(holder) = l.take("local", 2, 20, 200, 5) else { panic!("not busy") };
        assert_eq!((holder.lane, holder.proof), (1, 100));
        // Another target is free.
        assert_eq!(l.take("vm", 2, 20, 200, 5), Take::Got);
        // The first lane begins a new proof: it keeps the target.
        assert_eq!(l.take("local", 1, 10, 101, 6), Take::Got);
        assert_eq!(l.list(6).iter().find(|x| x.target == "local").map(|x| x.proof), Some(101));
    }

    #[test]
    fn a_lease_lapses_when_idle_or_when_its_session_ends() {
        let mut l = Leases::default();
        l.take("local", 1, 10, 100, 0);
        l.touch(100, IDLE - 10);
        assert!(matches!(l.take("local", 2, 20, 200, IDLE + 5), Take::Busy(_)), "used recently");
        assert_eq!(l.take("local", 2, 20, 200, 2 * IDLE), Take::Got, "idle for too long");
        l.release_session(20);
        assert!(l.list(2 * IDLE).is_empty());
    }

    #[test]
    fn only_the_proof_or_the_user_frees_a_target() {
        let mut l = Leases::default();
        l.take("local", 1, 10, 100, 0);
        assert!(!l.release("local", Some(999)), "another proof's end does not free it");
        assert!(l.release("local", None), "the user takes it over");
        l.take("local", 1, 10, 100, 0);
        assert!(l.release("local", Some(100)));
        assert!(l.list(0).is_empty());
    }
}
