use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::{SiteId, Uptime};

use crate::{LeaseId, Scope, StoreOp, StoreOutcome};

#[derive(Clone, Debug)]
struct Tenure {
    lease: LeaseId,
    site: SiteId,
    ttl: Duration,
    expires_at: Uptime,
}

#[derive(Clone, Debug, Default)]
struct Record {
    epoch: u64,
    tenure: Option<Tenure>,
    reserved_for: Option<SiteId>,
}

/// A lease store in memory, for simulation and tests. It answers as etcd would while etcd
/// has a quorum.
///
/// By default a lease is free the moment it runs out. etcd is slower: see
/// [`MemoryStore::with_late_revocation`].
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    records: BTreeMap<Scope, Record>,
    late_revocation: bool,
}

impl MemoryStore {
    /// Creates a store in which a lease that has run out can no longer be renewed, but is
    /// free only after [`revoke_expired`](Self::revoke_expired).
    pub fn with_late_revocation() -> Self {
        Self {
            records: BTreeMap::new(),
            late_revocation: true,
        }
    }

    /// Frees every lease that has run out. An etcd leader does this twice a second.
    pub fn revoke_expired(&mut self, now: Uptime) {
        for record in self.records.values_mut() {
            record.tenure.take_if(|t| now >= t.expires_at);
        }
    }

    /// Performs one operation at the store's own time.
    pub fn apply(&mut self, now: Uptime, scope: &Scope, op: &StoreOp) -> StoreOutcome {
        if !self.late_revocation {
            self.revoke_expired(now);
        }
        let record = self.records.entry(scope.clone()).or_default();
        match (op, &mut record.tenure) {
            (StoreOp::Read, Some(tenure)) => StoreOutcome::Held {
                lease: tenure.lease,
                site: tenure.site.clone(),
                epoch: record.epoch,
            },
            (StoreOp::Read, None) => StoreOutcome::Free {
                reserved_for: record.reserved_for.clone(),
            },
            (StoreOp::Acquire { lease, .. }, Some(tenure)) if tenure.lease == *lease => {
                StoreOutcome::Granted {
                    epoch: record.epoch,
                    remaining: tenure.expires_at.since(now),
                }
            }
            (StoreOp::Acquire { .. }, Some(tenure)) => StoreOutcome::Held {
                lease: tenure.lease,
                site: tenure.site.clone(),
                epoch: record.epoch,
            },
            (
                StoreOp::Acquire {
                    lease,
                    site,
                    ttl,
                    above,
                    ..
                },
                tenure @ None,
            ) => {
                record.epoch = record.epoch.max(*above).saturating_add(1);
                record.reserved_for = None;
                *tenure = Some(Tenure {
                    lease: *lease,
                    site: site.clone(),
                    ttl: *ttl,
                    expires_at: now + *ttl,
                });
                StoreOutcome::Granted {
                    epoch: record.epoch,
                    remaining: *ttl,
                }
            }
            (StoreOp::Renew { lease, epoch }, Some(tenure))
                if tenure.lease == *lease && record.epoch == *epoch && now < tenure.expires_at =>
            {
                tenure.expires_at = now + tenure.ttl;
                StoreOutcome::Renewed {
                    remaining: tenure.ttl,
                }
            }
            (StoreOp::Release { lease, epoch, to }, tenure)
                if tenure.as_ref().is_some_and(|t| t.lease == *lease) && record.epoch == *epoch =>
            {
                *tenure = None;
                record.reserved_for = Some(to.clone());
                StoreOutcome::Free {
                    reserved_for: Some(to.clone()),
                }
            }
            (StoreOp::Renew { .. } | StoreOp::Release { .. }, _) => StoreOutcome::NotHeld,
        }
    }

    /// Restarts every TTL and adds `extra`, as etcd does with its election timeout when it
    /// elects a new leader. That includes a lease that ran out but was not yet revoked.
    pub fn extend_all(&mut self, now: Uptime, extra: Duration) {
        for tenure in self.records.values_mut().filter_map(|r| r.tenure.as_mut()) {
            tenure.expires_at = tenure.expires_at.max(now + tenure.ttl + extra);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: u64) -> Uptime {
        Uptime::from_millis(millis)
    }

    fn acquire(id: u64) -> StoreOp {
        StoreOp::Acquire {
            lease: LeaseId(id),
            node: "a1".into(),
            site: "a".into(),
            ttl: Duration::from_millis(2_000),
            above: 0,
        }
    }

    fn apply(store: &mut MemoryStore, now: u64, op: StoreOp) -> StoreOutcome {
        store.apply(at(now), &Scope("all".into()), &op)
    }

    fn granted(epoch: u64, remaining: u64) -> StoreOutcome {
        StoreOutcome::Granted {
            epoch,
            remaining: Duration::from_millis(remaining),
        }
    }

    #[test]
    fn inv_04_each_tenure_has_a_higher_epoch() {
        let mut store = MemoryStore::default();
        assert_eq!(apply(&mut store, 0, acquire(1)), granted(1, 2_000));
        assert!(matches!(
            apply(&mut store, 1_999, acquire(2)),
            StoreOutcome::Held { .. }
        ));
        assert_eq!(apply(&mut store, 2_000, acquire(2)), granted(2, 2_000));
        apply(
            &mut store,
            2_100,
            StoreOp::Release {
                lease: LeaseId(2),
                epoch: 2,
                to: "b".into(),
            },
        );
        let reserved = |site: Option<&str>| StoreOutcome::Free {
            reserved_for: site.map(SiteId::from),
        };
        let read = |store: &mut MemoryStore, now| apply(store, now, StoreOp::Read);
        assert_eq!(read(&mut store, 2_100), reserved(Some("b")));
        assert_eq!(apply(&mut store, 2_100, acquire(3)), granted(3, 2_000));
        // Whoever took it, the choice has been used up.
        assert_eq!(read(&mut store, 4_100), reserved(None));
    }

    #[test]
    fn a_repeated_acquire_reports_the_time_really_left() {
        let mut store = MemoryStore::default();
        apply(&mut store, 0, acquire(1));
        assert_eq!(apply(&mut store, 1_500, acquire(1)), granted(1, 500));
    }

    #[test]
    fn an_expired_tenure_cannot_be_renewed_or_released() {
        let mut store = MemoryStore::default();
        apply(&mut store, 0, acquire(1));
        let renew = StoreOp::Renew {
            lease: LeaseId(1),
            epoch: 1,
        };
        assert!(matches!(
            apply(&mut store, 1_000, renew.clone()),
            StoreOutcome::Renewed { .. }
        ));
        assert!(matches!(
            apply(&mut store, 2_999, StoreOp::Read),
            StoreOutcome::Held { .. }
        ));
        assert_eq!(apply(&mut store, 3_000, renew), StoreOutcome::NotHeld);
        apply(&mut store, 3_000, acquire(2));
        assert_eq!(
            apply(
                &mut store,
                3_000,
                StoreOp::Release {
                    lease: LeaseId(1),
                    epoch: 1,
                    to: "b".into(),
                }
            ),
            StoreOutcome::NotHeld
        );
        assert!(matches!(
            apply(&mut store, 3_000, StoreOp::Read),
            StoreOutcome::Held { .. }
        ));
    }

    #[test]
    fn a_tenure_under_a_reused_id_is_not_the_first_holders() {
        let mut store = MemoryStore::default();
        apply(&mut store, 0, acquire(1));
        // A copy of the same acquire arrives after the first tenure has run out.
        assert_eq!(apply(&mut store, 2_000, acquire(1)), granted(2, 2_000));
        let renew = StoreOp::Renew {
            lease: LeaseId(1),
            epoch: 1,
        };
        assert_eq!(apply(&mut store, 2_100, renew), StoreOutcome::NotHeld);
    }

    #[test]
    fn a_lease_that_ran_out_is_not_free_until_it_is_revoked() {
        let mut store = MemoryStore::with_late_revocation();
        apply(&mut store, 0, acquire(1));
        let renew = StoreOp::Renew {
            lease: LeaseId(1),
            epoch: 1,
        };
        assert_eq!(apply(&mut store, 2_000, renew), StoreOutcome::NotHeld);
        assert!(matches!(
            apply(&mut store, 2_000, acquire(2)),
            StoreOutcome::Held { .. }
        ));
        store.revoke_expired(at(2_000));
        assert_eq!(apply(&mut store, 2_000, acquire(2)), granted(2, 2_000));
    }

    #[test]
    fn a_new_leader_restarts_the_ttl() {
        let mut store = MemoryStore::default();
        apply(&mut store, 0, acquire(1));
        store.extend_all(at(1_900), Duration::from_millis(500));
        assert!(matches!(
            apply(&mut store, 4_399, StoreOp::Read),
            StoreOutcome::Held { .. }
        ));
        assert!(matches!(
            apply(&mut store, 4_400, StoreOp::Read),
            StoreOutcome::Free { .. }
        ));
    }

    /// INV-04: a store that has lost its data does not begin again.
    #[test]
    fn inv_04_the_epoch_is_above_all_that_the_node_knows_of() {
        let mut store = MemoryStore::default();
        let acquire = |id, seen| match acquire(id) {
            StoreOp::Acquire {
                lease,
                node,
                site,
                ttl,
                ..
            } => StoreOp::Acquire {
                lease,
                node,
                site,
                ttl,
                above: seen,
            },
            other => other,
        };
        assert_eq!(apply(&mut store, 0, acquire(1, 41)), granted(42, 2_000));
        // Asked again, it is the same.
        assert_eq!(apply(&mut store, 0, acquire(1, 99)), granted(42, 2_000));
        // Somebody who knows less does not bring it back.
        assert_eq!(apply(&mut store, 2_000, acquire(2, 7)), granted(43, 2_000));
    }
}
