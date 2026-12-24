//! Which signs of an earlier road a node may forget (spec 011, A8 and A8a).
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;

use caudalis_control::{PlanState, fixture};
use caudalis_core::{Commander, DEFAULT_VALIDITY, Replica, ReplicaConfig, SiteConfig, SiteCore};
use caudalis_lease::{LeaseConfig, LeaseManager, Scope};
use common::*;

/// A node that is in repair must not keep a sign that has moved out of use.
#[test]
fn a_sign_that_moved_is_free_once_its_old_cabinet_is_silent() {
    for peers in [vec![], vec![("b2".into(), "b".into())]] {
        let config = LeaseConfig::new(Scope("all".into()), "a1".into(), "a".into(), 3);
        let lease = LeaseManager::new(config, 100, up(0));
        // It never says anything.
        let config = ReplicaConfig::new("a1".into(), peers.into_iter().collect());
        let replica = Replica::start(config, Disk::default(), 1, up(0)).unwrap();
        let mut bench = Bench::new();
        bench.core = SiteCore::new(
            SiteConfig::default(),
            Commander::new(lease, vec!["a1".into()], DEFAULT_VALIDITY),
            replica,
            PlanState {
                road: fixture::road(),
                ..PlanState::default()
            },
        );
        bench.now = 0;
        let sign = fixture::road().signs().next().unwrap().clone();
        let assigned = BTreeMap::from([("a".into(), 0), ("b".into(), 0)]);
        let free = |bench: &Bench, moved| {
            let kept = [(&sign, moved)];
            !bench.core.let_go(up(bench.now), kept, &assigned).is_empty()
        };
        bench.wait(50_000);
        assert!(!free(&bench, true), "its cabinet may come back");
        bench.wait(20_000);
        assert!(free(&bench, true));
        // Of one that has only left the road, silence says nothing.
        assert!(!free(&bench, false));
    }
}
