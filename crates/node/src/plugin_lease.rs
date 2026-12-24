use std::time::Duration;

use caudalis_lease::{LeaseId, Scope, StoreOp, StoreOutcome, StoreRequest};
use caudalis_proto::plugin::lease_answer::Outcome;
use caudalis_proto::plugin::lease_request::Operation;
use caudalis_proto::plugin::{
    LeaseAnswer, LeaseFree, LeaseGranted, LeaseHeld, LeaseNotHeld, LeaseRenewed, LeaseRequest,
};
use caudalis_proto::{NodeId, SiteId, fnv};

const TTL_MS: std::ops::RangeInclusive<u32> = 1_000..=10_000;

/// The leases of plugins have IDs from here on, those of nodes stay below. To etcd a lease ID
/// is all it takes to keep a lease alive, so a plugin must not be able to name one of a node.
pub(crate) const PLUGIN_LEASES: u64 = 1 << 62;

/// The etcd lease that stands for a tenure of a plugin.
fn lease_id(plugin: &str, lease: u64) -> LeaseId {
    // The zero byte ends the name, which has none.
    let hash = fnv(fnv(caudalis_proto::FNV_OFFSET, plugin.as_bytes()), &[0]);
    let hash = fnv(hash, &lease.to_le_bytes());
    LeaseId(PLUGIN_LEASES | (hash & (PLUGIN_LEASES - 1)))
}

/// What to ask of the lease store for a plugin (spec 007, A7). `None` if the request makes no
/// sense.
///
/// Whatever the plugin says, this is about its own lease, and the node speaks for itself.
pub(crate) fn to_store(
    plugin: &str,
    node: &NodeId,
    site: &SiteId,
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
        },
        Operation::Acquire(_) => return None,
        Operation::Renew(renew) => StoreOp::Renew {
            lease,
            epoch: renew.epoch,
        },
        Operation::Release(release) if release.to_site.is_empty() => return None,
        Operation::Release(release) => StoreOp::Release {
            lease,
            epoch: release.epoch,
            to: SiteId::new(&release.to_site),
        },
    };
    Some(StoreRequest {
        id: request.request,
        endpoint: 0,
        scope: Scope(format!("plugin-{plugin}")),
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
        StoreOutcome::Held { lease, site } => Outcome::Held(LeaseHeld {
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

    fn asked(plugin: &str, lease: u64, operation: Option<Operation>) -> Option<StoreRequest> {
        let request = LeaseRequest {
            request: 7,
            instance: 8,
            lease,
            operation,
        };
        to_store(plugin, &"a1".into(), &"a".into(), &request)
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
        let release = LeaseRelease::default();
        assert_eq!(asked("p", 1, Some(Operation::Release(release))), None);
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
            };
            to_answer("p", &request, outcome).outcome.unwrap()
        };
        assert!(matches!(held(5), Outcome::Held(held) if held.by_you && held.site_id == "b"));
        assert!(matches!(held(6), Outcome::Held(held) if !held.by_you));
    }
}
