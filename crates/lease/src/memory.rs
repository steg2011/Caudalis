use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::{SiteId, Timestamp};

use crate::{LeaseId, Scope, StoreOp, StoreOutcome};

#[derive(Clone, Debug)]
struct Tenure {
    lease: LeaseId,
    site: SiteId,
    ttl: Duration,
    expires_at: Timestamp,
}

#[derive(Clone, Debug, Default)]
struct Record {
    epoch: u64,
    tenure: Option<Tenure>,
}

/// A lease store in memory, for simulation and tests. It answers as etcd would while etcd
/// has a quorum.
#[derive(Clone, Debug, Default)]
pub struct MemoryStore {
    records: BTreeMap<Scope, Record>,
}

impl MemoryStore {
    /// Performs one operation at the store's own time.
    pub fn apply(&mut self, now: Timestamp, scope: &Scope, op: &StoreOp) -> StoreOutcome {
        let record = self.records.entry(scope.clone()).or_default();
        if record.tenure.as_ref().is_some_and(|t| now >= t.expires_at) {
            record.tenure = None;
        }
        match (op, &mut record.tenure) {
            (StoreOp::Read, Some(tenure)) => StoreOutcome::Held {
                lease: tenure.lease,
                site: tenure.site.clone(),
            },
            (StoreOp::Read, None) => StoreOutcome::Free,
            (StoreOp::Acquire { lease, .. }, Some(tenure)) if tenure.lease == *lease => {
                StoreOutcome::Granted {
                    epoch: record.epoch,
                    remaining: tenure.expires_at.since(now),
                }
            }
            (StoreOp::Acquire { .. }, Some(tenure)) => StoreOutcome::Held {
                lease: tenure.lease,
                site: tenure.site.clone(),
            },
            (
                StoreOp::Acquire {
                    lease, site, ttl, ..
                },
                tenure @ None,
            ) => {
                record.epoch += 1;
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
                if tenure.lease == *lease && record.epoch == *epoch =>
            {
                tenure.expires_at = now + tenure.ttl;
                StoreOutcome::Renewed {
                    remaining: tenure.ttl,
                }
            }
            (StoreOp::Release { lease, epoch }, tenure)
                if tenure.as_ref().is_some_and(|t| t.lease == *lease) && record.epoch == *epoch =>
            {
                *tenure = None;
                StoreOutcome::Free
            }
            (StoreOp::Renew { .. } | StoreOp::Release { .. }, _) => StoreOutcome::NotHeld,
        }
    }

    /// Restarts every TTL, as etcd does when it elects a new leader.
    pub fn extend_all(&mut self, now: Timestamp) {
        for tenure in self.records.values_mut().filter_map(|r| r.tenure.as_mut()) {
            tenure.expires_at = tenure.expires_at.max(now + tenure.ttl);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: u64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn acquire(id: u64) -> StoreOp {
        StoreOp::Acquire {
            lease: LeaseId(id),
            node: "a1".into(),
            site: "a".into(),
            ttl: Duration::from_millis(2_000),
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
            },
        );
        assert_eq!(apply(&mut store, 2_100, acquire(3)), granted(3, 2_000));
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
                    epoch: 1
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
    fn a_new_leader_restarts_the_ttl() {
        let mut store = MemoryStore::default();
        apply(&mut store, 0, acquire(1));
        store.extend_all(at(1_900));
        assert!(matches!(
            apply(&mut store, 3_899, StoreOp::Read),
            StoreOutcome::Held { .. }
        ));
        assert_eq!(apply(&mut store, 3_900, StoreOp::Read), StoreOutcome::Free);
    }
}
