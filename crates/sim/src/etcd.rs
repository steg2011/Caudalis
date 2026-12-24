use std::time::Duration;

use caudalis_lease::{MemoryStore, StoreReply, StoreRequest};
use caudalis_proto::Uptime;

use crate::{Endpoint, Rng};

/// A simulated etcd cluster (spec 002, A7 and A8).
///
/// The store itself is one linearizable copy. What is simulated is when it answers: only
/// while an elected leader can reach a majority, and only through a member that can reach
/// that leader.
#[derive(Debug)]
pub struct EtcdCluster {
    store: MemoryStore,
    members: Vec<Endpoint>,
    leader: Option<Endpoint>,
    election_at: Option<Uptime>,
    revoke_at: Uptime,
}

/// The election timeout etcd is configured with. A new leader adds it to every lease.
const ELECTION_TIMEOUT: Duration = Duration::from_millis(500);

/// How often a leader looks for leases that have run out.
const REVOKE_EVERY: Duration = Duration::from_millis(500);

impl EtcdCluster {
    /// Starts a cluster with a leader in place.
    pub fn new(members: Vec<Endpoint>, leader: Endpoint) -> Self {
        Self {
            store: MemoryStore::with_late_revocation(),
            members,
            leader: Some(leader),
            election_at: None,
            revoke_at: Uptime::default(),
        }
    }

    /// The cluster is replaced by one that knows nothing, and that has a leader from then on.
    pub fn replace(&mut self, from: Uptime) {
        self.store = MemoryStore::with_late_revocation();
        self.leader = None;
        self.election_at = Some(from);
    }

    #[cfg(test)]
    pub fn leader(&self) -> Option<&Endpoint> {
        self.leader.as_ref()
    }

    /// Notices the loss of a leader and, one election timeout later, elects another.
    /// `linked` says whether two machines are both running and can talk to each other.
    /// Returns the new leader when there is one.
    pub fn on_tick(
        &mut self,
        now: Uptime,
        rng: &mut Rng,
        linked: impl Fn(&Endpoint, &Endpoint) -> bool,
    ) -> Option<Endpoint> {
        if self
            .leader
            .as_ref()
            .is_some_and(|l| self.has_majority(l, &linked))
        {
            if now >= self.revoke_at {
                self.revoke_at = now + REVOKE_EVERY;
                self.store.revoke_expired(now);
            }
            return None;
        }
        self.leader = None;
        let election_at = *self.election_at.get_or_insert_with(|| {
            now + ELECTION_TIMEOUT.mul_f64(1.0 + rng.between(0, 100) as f64 / 100.0)
        });
        if now < election_at {
            return None;
        }
        self.election_at = None;
        let candidates: Vec<_> = self
            .members
            .iter()
            .filter(|m| self.has_majority(m, &linked))
            .cloned()
            .collect();
        self.leader = rng.pick(&candidates).cloned();
        if self.leader.is_some() {
            self.store.extend_all(now, ELECTION_TIMEOUT);
            self.revoke_at = now + REVOKE_EVERY;
        }
        self.leader.clone()
    }

    /// Performs a request that has arrived at a member, or `None` if it cannot.
    pub fn answer(
        &mut self,
        now: Uptime,
        member: &Endpoint,
        request: &StoreRequest,
        linked: impl Fn(&Endpoint, &Endpoint) -> bool,
    ) -> Option<StoreReply> {
        let leader = self.leader.as_ref()?;
        if !linked(member, leader) || !self.has_majority(leader, &linked) {
            return None;
        }
        let outcome = self.store.apply(now, &request.scope, &request.op);
        Some(StoreReply {
            id: request.id,
            outcome,
        })
    }

    fn has_majority(
        &self,
        member: &Endpoint,
        linked: impl Fn(&Endpoint, &Endpoint) -> bool,
    ) -> bool {
        let reached = self
            .members
            .iter()
            .filter(|other| linked(member, other))
            .count();
        reached > self.members.len() / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_lease::{Scope, StoreOp};

    fn cluster(leader: &str) -> EtcdCluster {
        let members = ["a1", "a2", "b1", "b2", "w"].map(Endpoint::new);
        EtcdCluster::new(members.to_vec(), leader.into())
    }

    fn ask(
        cluster: &mut EtcdCluster,
        member: &str,
        linked: fn(&Endpoint, &Endpoint) -> bool,
    ) -> bool {
        let request = StoreRequest {
            id: 1,
            endpoint: 0,
            scope: Scope("all".into()),
            op: StoreOp::Read,
        };
        cluster
            .answer(Uptime::default(), &member.into(), &request, linked)
            .is_some()
    }

    fn site(e: &Endpoint) -> &str {
        &e.as_str()[..1]
    }

    /// The two sites cannot see each other, but both see the witness.
    fn sites_cut(a: &Endpoint, b: &Endpoint) -> bool {
        site(a) == site(b) || site(a) == "w" || site(b) == "w"
    }

    #[test]
    fn answers_only_through_a_member_that_reaches_the_leader() {
        let mut cluster = cluster("b1");
        assert!(ask(&mut cluster, "a1", |_, _| true));
        assert!(!ask(&mut cluster, "a1", sites_cut));
        assert!(ask(&mut cluster, "w", sites_cut));
        assert!(ask(&mut cluster, "b2", sites_cut));
    }

    #[test]
    fn keeps_its_leader_while_that_leader_has_a_majority() {
        let mut cluster = cluster("b1");
        let mut rng = Rng::new(1);
        for ms in 0..5_000 {
            assert_eq!(
                cluster.on_tick(Uptime::from_millis(ms), &mut rng, sites_cut),
                None
            );
        }
        assert_eq!(cluster.leader(), Some(&"b1".into()));
    }

    #[test]
    fn elects_a_leader_that_has_a_majority_within_a_second() {
        let mut cluster = cluster("b1");
        let mut rng = Rng::new(1);
        // Site b is alone. Site a has the witness.
        let linked = |a: &Endpoint, b: &Endpoint| (site(a) == "b") == (site(b) == "b");
        let elected =
            (0..=1_000).find_map(|ms| cluster.on_tick(Uptime::from_millis(ms), &mut rng, linked));
        assert_ne!(site(&elected.unwrap()), "b");
        assert!(!ask(&mut cluster, "b2", linked));
    }
}
