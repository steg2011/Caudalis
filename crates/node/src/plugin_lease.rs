use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use caudalis_lease::{LeaseId, Scope, StoreOp, StoreOutcome, StoreRequest};
use caudalis_proto::plugin::lease_answer::Outcome;
use caudalis_proto::plugin::lease_request::Operation;
use caudalis_proto::plugin::{
    LeaseAnswer, LeaseFree, LeaseGranted, LeaseHeld, LeaseNotHeld, LeaseRenewed, LeaseRequest,
};
use caudalis_proto::{NodeId, SiteId, Uptime};
use ring::digest::{Context, SHA256};

const TTL_MS: std::ops::RangeInclusive<u32> = 1_000..=10_000;

/// The leases of plugins have IDs from here on, those of nodes stay below. To etcd a lease ID
/// is all it takes to keep a lease alive, so a plugin must not be able to name one of a node.
pub(crate) const PLUGIN_LEASES: u64 = 1 << 62;

/// The lease of a plugin is kept in the store under this and its name. The lease of a network is kept
/// under the name of the network, so no network may begin like this: a plugin of that name would
/// compete for control.
pub const PLUGIN_SCOPE: &str = "plugin-";

/// The etcd lease that stands for a tenure of a plugin.
fn lease_id(plugin: &str, lease: u64) -> LeaseId {
    // Nobody can find a number that leads to the lease of another plugin.
    let mut hash = Context::new(&SHA256);
    hash.update(plugin.as_bytes());
    // Ends the name, which has none.
    hash.update(&[0]);
    hash.update(&lease.to_le_bytes());
    let hash = hash.finish();
    let first = hash.as_ref().iter().take(8);
    let hash = first.fold(0, |hash, byte| (hash << 8) | u64::from(*byte));
    LeaseId(PLUGIN_LEASES | (hash & (PLUGIN_LEASES - 1)))
}

/// How many operations that write a plugin has at once, and how long it takes to get one back.
/// Each stays in etcd's history for a while, which must not fill its disk.
const WRITES: u32 = 10;
const WRITE_EVERY: Duration = Duration::from_secs(1);

/// How often the log says that a plugin asks for something it may not have. Any process on the bus
/// can ask as often as it likes, and must not be able to fill the log with that.
const COMPLAIN_EVERY: Duration = Duration::from_secs(10);

/// Limits how often a refusal is logged.
#[derive(Debug, Default)]
pub(crate) struct Complaints {
    last: Option<Uptime>,
    left_out: u64,
}

impl Complaints {
    /// Whether to log this one. If so, how many were left out since the last.
    pub fn due(&mut self, now: Uptime) -> Option<u64> {
        if self
            .last
            .is_some_and(|last| now.since(last) < COMPLAIN_EVERY)
        {
            self.left_out = self.left_out.saturating_add(1);
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.left_out))
    }
}

/// Limits how often a plugin has something written.
#[derive(Debug, Default)]
pub(crate) struct WriteLimit {
    /// When all of them are back.
    full_at: Uptime,
}

impl WriteLimit {
    /// Whether this request may go ahead. Reading and renewing write nothing.
    pub(crate) fn allows(&mut self, now: Uptime, request: &StoreRequest) -> bool {
        if !matches!(
            request.op,
            StoreOp::Acquire { .. } | StoreOp::Release { .. }
        ) {
            return true;
        }
        let full_at = self.full_at.max(now) + WRITE_EVERY;
        let allowed = full_at.since(now) <= WRITE_EVERY * WRITES;
        if allowed {
            self.full_at = full_at;
        }
        allowed
    }
}

/// The highest epoch of a plugin's lease that this node has heard of. A system outside may compare
/// epochs, and would refuse every instance if they began again after a loss of the lease store
/// (INV-04).
#[derive(Debug, Default)]
pub(crate) struct SeenEpoch(AtomicU64);

impl SeenEpoch {
    /// Takes in what the store said.
    pub(crate) fn hear(&self, outcome: &StoreOutcome) {
        if let StoreOutcome::Held { epoch, .. } | StoreOutcome::Granted { epoch, .. } = outcome {
            self.0.fetch_max(*epoch, Ordering::Relaxed);
        }
    }

    pub(crate) fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// What to ask of the lease store for a plugin (spec 007, A7). `None` if the request makes no
/// sense. A new epoch will be above `seen`.
///
/// Whatever the plugin says, this is about its own lease, and the node speaks for itself.
pub(crate) fn to_store(
    plugin: &str,
    node: &NodeId,
    site: &SiteId,
    sites: &BTreeSet<SiteId>,
    seen: &SeenEpoch,
    request: &LeaseRequest,
) -> Option<StoreRequest> {
    if request.lease == 0 {
        return None;
    }
    let lease = lease_id(plugin, request.lease);
    let op = match request.operation.as_ref()? {
        Operation::Read(_) => StoreOp::Read,
        Operation::Acquire(acquire) if TTL_MS.contains(&acquire.ttl_ms) => StoreOp::Acquire {
            lease,
            node: node.clone(),
            site: site.clone(),
            ttl: Duration::from_millis(acquire.ttl_ms.into()),
            above: seen.get(),
        },
        Operation::Acquire(_) => return None,
        Operation::Renew(renew) => StoreOp::Renew {
            lease,
            epoch: renew.epoch,
        },
        // It is written as it is, so it must be one that exists.
        Operation::Release(release) if !sites.contains(release.to_site.as_str()) => return None,
        Operation::Release(release) => StoreOp::Release {
            lease,
            epoch: release.epoch,
            to: SiteId::new(&release.to_site),
        },
    };
    Some(StoreRequest {
        id: request.request,
        endpoint: 0,
        scope: Scope(format!("{PLUGIN_SCOPE}{plugin}")),
        op,
    })
}

/// The answer to a plugin.
pub(crate) fn to_answer(
    plugin: &str,
    request: &LeaseRequest,
    outcome: StoreOutcome,
) -> LeaseAnswer {
    let millis = |time: Duration| u32::try_from(time.as_millis()).unwrap_or(u32::MAX);
    let outcome = match outcome {
        StoreOutcome::Free { reserved_for } => Outcome::Free(LeaseFree {
            reserved_for_site: reserved_for
                .map(|site| site.as_str().to_owned())
                .unwrap_or_default(),
        }),
        StoreOutcome::Held { lease, site, .. } => Outcome::Held(LeaseHeld {
            by_you: lease == lease_id(plugin, request.lease),
            site_id: site.as_str().to_owned(),
        }),
        StoreOutcome::Granted { epoch, remaining } => Outcome::Granted(LeaseGranted {
            epoch,
            remaining_ms: millis(remaining),
        }),
        StoreOutcome::Renewed { remaining } => Outcome::Renewed(LeaseRenewed {
            remaining_ms: millis(remaining),
        }),
        StoreOutcome::NotHeld => Outcome::NotHeld(LeaseNotHeld {}),
    };
    LeaseAnswer {
        request: request.request,
        instance: request.instance,
        outcome: Some(outcome),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::plugin::{LeaseAcquire, LeaseRead, LeaseRelease, LeaseRenew};

    use super::*;

    #[test]
    fn a_plugin_cannot_fill_the_log_with_refusals() {
        let mut complaints = Complaints::default();
        let at = |ms: u64| Uptime::from_millis(ms);
        let logged = (0..25_000)
            .step_by(10)
            .filter_map(|ms| complaints.due(at(ms)));
        assert_eq!(logged.collect::<Vec<_>>(), [0, 999, 999]);
    }

    fn asked(plugin: &str, lease: u64, operation: Option<Operation>) -> Option<StoreRequest> {
        asked_after(&SeenEpoch::default(), plugin, lease, operation)
    }

    fn asked_after(
        seen: &SeenEpoch,
        plugin: &str,
        lease: u64,
        operation: Option<Operation>,
    ) -> Option<StoreRequest> {
        let request = LeaseRequest {
            request: 7,
            instance: 8,
            lease,
            operation,
        };
        let sites = ["a".into(), "b".into()].into();
        to_store(plugin, &"a1".into(), &"a".into(), &sites, seen, &request)
    }

    fn acquire(ttl_ms: u32) -> Option<Operation> {
        Some(Operation::Acquire(LeaseAcquire { ttl_ms }))
    }

    /// AC7.
    #[test]
    fn what_makes_no_sense_is_not_asked() {
        assert_eq!(asked("p", 1, None), None);
        assert_eq!(asked("p", 0, Some(Operation::Read(LeaseRead {}))), None);
        assert_eq!(asked("p", 1, acquire(999)), None);
        assert_eq!(asked("p", 1, acquire(10_001)), None);
        assert!(asked("p", 1, acquire(1_000)).is_some());
        assert!(asked("p", 1, acquire(10_000)).is_some());
        let release = |to: &str| {
            let to_site = to.to_owned();
            let release = LeaseRelease { epoch: 1, to_site };
            asked("p", 1, Some(Operation::Release(release)))
        };
        assert_eq!((release(""), release("c")), (None, None));
        assert!(
            matches!(release("b").unwrap().op, StoreOp::Release { epoch: 1, to, .. } if to == "b".into())
        );
    }

    /// AC13.
    #[test]
    fn a_plugin_cannot_fill_the_lease_store() {
        let now = |second: u64| Uptime::from_millis(second * 1_000);
        let mut limit = WriteLimit::default();
        let write = asked("p", 1, acquire(2_000)).unwrap();
        let read = asked("p", 1, Some(Operation::Read(LeaseRead {}))).unwrap();
        let mut allowed = |second, request| limit.allows(now(second), request);
        let at_once = (0..100).filter(|_| allowed(100, &write)).count();
        assert_eq!(at_once, 10);
        assert!(allowed(100, &read));
        let later = (100..200).flat_map(|second| [second; 5]);
        assert_eq!(later.filter(|second| allowed(*second, &write)).count(), 99);
    }

    #[test]
    fn an_answer_says_what_the_store_said() {
        let request = LeaseRequest {
            request: 3,
            instance: 4,
            ..LeaseRequest::default()
        };
        let remaining = Duration::from_millis(1_234);
        let granted = StoreOutcome::Granted {
            epoch: 9,
            remaining,
        };
        let answer = to_answer("p", &request, granted);
        assert_eq!((answer.request, answer.instance), (3, 4));
        let expected = LeaseGranted {
            epoch: 9,
            remaining_ms: 1_234,
        };
        assert_eq!(answer.outcome, Some(Outcome::Granted(expected)));
        let renewed = to_answer("p", &request, StoreOutcome::Renewed { remaining });
        let expected = LeaseRenewed {
            remaining_ms: 1_234,
        };
        assert_eq!(renewed.outcome, Some(Outcome::Renewed(expected)));
    }

    /// AC7.
    #[test]
    fn inv_01_a_plugin_reaches_only_its_own_lease() {
        let id = |plugin: &str, lease| match asked(plugin, lease, acquire(2_000)).unwrap() {
            StoreRequest {
                op: StoreOp::Acquire { lease, node, .. },
                scope,
                ..
            } => {
                assert_eq!(scope, Scope(format!("plugin-{plugin}")));
                assert_eq!(node, "a1".into());
                lease
            }
            other => panic!("{other:?}"),
        };
        assert_ne!(id("p", 1), id("q", 1));
        assert_ne!(id("p", 1), id("p", 2));
        // Whatever it asks for, it is no lease of a node, and etcd accepts it.
        for lease in [1, u64::MAX >> 2, PLUGIN_LEASES, u64::MAX] {
            assert!((PLUGIN_LEASES..1 << 63).contains(&id("p", lease).0));
        }
        let renew = Some(Operation::Renew(LeaseRenew { epoch: 3 }));
        let expected = StoreOp::Renew {
            lease: id("p", 5),
            epoch: 3,
        };
        assert_eq!(asked("p", 5, renew).unwrap().op, expected);
    }

    /// As for the nodes (spec 018, A4): the store may have forgotten what this node remembers.
    #[test]
    fn inv_04_the_epoch_of_a_plugin_is_above_all_that_the_node_knows_of() {
        let seen = SeenEpoch::default();
        let above = || match asked_after(&seen, "p", 1, acquire(2_000)).unwrap().op {
            StoreOp::Acquire { above, .. } => above,
            other => panic!("{other:?}"),
        };
        assert_eq!(above(), 0);
        let remaining = Duration::from_secs(2);
        seen.hear(&StoreOutcome::Granted {
            epoch: 4,
            remaining,
        });
        assert_eq!(above(), 4);
        let held = |epoch| StoreOutcome::Held {
            lease: LeaseId(1),
            site: "b".into(),
            epoch,
        };
        seen.hear(&held(6));
        seen.hear(&held(1));
        seen.hear(&StoreOutcome::NotHeld);
        assert_eq!(above(), 6);
    }

    #[test]
    fn a_plugin_knows_its_own_lease() {
        let request = LeaseRequest {
            lease: 5,
            ..LeaseRequest::default()
        };
        let held = |by| {
            let outcome = StoreOutcome::Held {
                lease: lease_id("p", by),
                site: "b".into(),
                epoch: 3,
            };
            to_answer("p", &request, outcome).outcome.unwrap()
        };
        assert!(matches!(held(5), Outcome::Held(held) if held.by_you && held.site_id == "b"));
        assert!(matches!(held(6), Outcome::Held(held) if !held.by_you));
    }
}
