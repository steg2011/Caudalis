//! Spec 005: the lease on a real etcd cluster.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use caudalis_core::Alarm;
use caudalis_etcd::{EtcdStore, Installation};
use caudalis_host::Tls;
use caudalis_integration::{Event, Lab, NODES, Record, site_of};
use caudalis_lease::{
    LeaseConfig, LeaseId, LeaseManager, MemoryStore, Scope, StoreOp, StoreOutcome, StoreRequest,
};
use caudalis_proto::Uptime;
use caudalis_sim::Rng;

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

async fn ask(store: &EtcdStore, endpoint: usize, scope: &Scope, op: StoreOp) -> StoreOutcome {
    let request = StoreRequest {
        id: 1,
        endpoint,
        scope: scope.clone(),
        op,
    };
    store.ask(&request).await.expect("etcd answers").outcome
}

/// The outcome without the time left, which depends on when etcd is asked.
fn timeless(outcome: &StoreOutcome, ttl: Duration) -> StoreOutcome {
    let mut outcome = outcome.clone();
    if let StoreOutcome::Granted { remaining, .. } | StoreOutcome::Renewed { remaining } =
        &mut outcome
    {
        assert!(*remaining <= ttl && *remaining >= ttl / 2, "{remaining:?}");
        *remaining = ttl;
    }
    outcome
}

/// AC1: random sequences of operations, each on a lease of its own, asked of any member.
async fn same_answers(store: EtcdStore, seed: u64) {
    let mut rng = Rng::new(seed);
    let scope = Scope(format!("contract-{seed}"));
    let ttl = seconds(60);
    let mut memory = MemoryStore::default();
    let mut epoch = 0;
    let mut trace = Vec::new();
    for _ in 0..40 {
        let node = NODES[rng.between(0, 3) as usize];
        // Two IDs, so that a request often comes from the holder.
        let lease = LeaseId(seed * 10 + rng.between(1, 2));
        // Mostly the right epoch.
        let epoch_given = epoch - u64::from(epoch > 0 && rng.chance(200));
        let op = match rng.between(0, 5) {
            0 => StoreOp::Read,
            1 | 2 => StoreOp::Acquire {
                lease,
                node: node.into(),
                site: node[..1].into(),
                ttl,
            },
            3 | 4 => StoreOp::Renew {
                lease,
                epoch: epoch_given,
            },
            _ => StoreOp::Release {
                lease,
                epoch: epoch_given,
                to: site_of(node)[0][..1].into(),
            },
        };
        let endpoint = rng.between(0, 4) as usize;
        let expected = memory.apply(Uptime::default(), &scope, &op);
        let actual = ask(&store, endpoint, &scope, op.clone()).await;
        trace.push(format!("{op:?} -> {actual:?}"));
        assert_eq!(
            timeless(&actual, ttl),
            timeless(&expected, ttl),
            "seed {seed}: {trace:#?}"
        );
        if let StoreOutcome::Granted { epoch: new, .. } = expected {
            epoch = new;
        }
    }
}

/// AC1: what time does to a lease.
async fn a_lease_runs_out(store: &EtcdStore) {
    let scope = Scope("time".into());
    let acquire = |id| StoreOp::Acquire {
        lease: LeaseId(id),
        node: "a1".into(),
        site: "a".into(),
        ttl: seconds(2),
    };
    let renew = |id, epoch| StoreOp::Renew {
        lease: LeaseId(id),
        epoch,
    };
    let granted = |epoch, remaining| StoreOutcome::Granted {
        epoch,
        remaining: seconds(remaining),
    };
    assert_eq!(ask(store, 0, &scope, acquire(901)).await, granted(1, 2));
    for _ in 0..4 {
        tokio::time::sleep(seconds(1)).await;
        let remaining = seconds(2);
        let renewed = ask(store, 1, &scope, renew(901, 1)).await;
        assert_eq!(renewed, StoreOutcome::Renewed { remaining });
    }
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    // The reply to the first acquire was lost, say. The TTL has not started again.
    assert_eq!(ask(store, 2, &scope, acquire(901)).await, granted(1, 0));
    tokio::time::sleep(seconds(3)).await;
    let free = StoreOutcome::Free { reserved_for: None };
    assert_eq!(ask(store, 3, &scope, StoreOp::Read).await, free);
    assert_eq!(
        ask(store, 3, &scope, renew(901, 1)).await,
        StoreOutcome::NotHeld
    );
    assert_eq!(ask(store, 4, &scope, acquire(902)).await, granted(2, 2));
}

/// AC1: requests that arrive together, some of them twice. One of them gets the lease.
async fn one_of_many_wins(store: &EtcdStore) {
    for round in 0..20 {
        let scope = Scope(format!("race-{round}"));
        let acquire = |n: u64| StoreOp::Acquire {
            lease: LeaseId(5_000 + 10 * round + n / 2),
            node: NODES[(n / 2) as usize].into(),
            site: "a".into(),
            ttl: seconds(60),
        };
        let asks = (0..8).map(|n| {
            let request = StoreRequest {
                id: 1,
                endpoint: n as usize % 5,
                scope: scope.clone(),
                op: acquire(n),
            };
            let store = store.clone();
            tokio::spawn(async move { store.ask(&request).await })
        });
        let mut outcomes = Vec::new();
        for ask in asks.collect::<Vec<_>>() {
            // None is an error: etcd refuses the second of two copies now and then.
            outcomes.push(ask.await.unwrap().map(|reply| reply.outcome));
        }
        let won = |n: &usize| matches!(outcomes[*n], Some(StoreOutcome::Granted { .. }));
        let winners: BTreeSet<_> = (0..8).filter(won).map(|n| n / 2).collect();
        assert_eq!(winners.len(), 1, "{outcomes:?}");
        let winner = winners.into_iter().next().unwrap();
        // Nothing that the others left behind ends it.
        let renew = StoreOp::Renew {
            lease: LeaseId(5_000 + 10 * round + winner as u64),
            epoch: 1,
        };
        let renewed = ask(store, 0, &scope, renew).await;
        assert!(
            matches!(renewed, StoreOutcome::Renewed { .. }),
            "{renewed:?}"
        );
    }
}

#[test]
fn inv_01_04_etcd_answers_as_the_model_does() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    lab.runtime.block_on(async {
        let store = EtcdStore::new(
            &lab.etcd_seen_from("a1"),
            Installation::Production,
            lab.etcd_tls("a1"),
        )
        .await
        .unwrap();
        let runs: Vec<_> = (1..=30)
            .map(|seed| tokio::spawn(same_answers(store.clone(), seed)))
            .collect();
        a_lease_runs_out(&store).await;
        one_of_many_wins(&store).await;
        for run in runs {
            run.await.unwrap();
        }
    });
}

/// One node's lease manager, as the node's program runs it. It blocks its thread now and
/// then, and gives the lease up now and then.
fn compete(
    node: &'static str,
    members: &[String],
    tls: Option<Tls>,
    record: &Record,
    stop: &AtomicBool,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut rng = Rng::new(caudalis_host::random());
        let store = EtcdStore::new(members, Installation::Production, tls)
            .await
            .unwrap();
        let config = LeaseConfig::new(
            Scope("exclusion".into()),
            node.into(),
            node[..1].into(),
            members.len(),
        );
        let boot = caudalis_host::random() >> 2;
        let mut lease = LeaseManager::new(config, boot, record.now());
        let (sender, mut replies) = tokio::sync::mpsc::channel(100);
        while !stop.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if let Some(request) = lease.poll(record.now(), true) {
                let (store, sender) = (store.clone(), sender.clone());
                tokio::spawn(async move {
                    if let Some(reply) = store.ask(&request).await {
                        let _ = sender.send(reply).await;
                    }
                });
            }
            while let Ok(reply) = replies.try_recv() {
                lease.on_reply(record.now(), &reply);
            }
            // Between looking and commanding, a program can be held up at any point.
            if rng.chance(3) {
                std::thread::sleep(Duration::from_millis(rng.between(100, 4_000)));
            }
            let now = record.now();
            if let Some(epoch) = lease.authority(now) {
                let until = lease.fence_at().unwrap();
                let node = node.to_owned();
                let ended = Event::Ended {
                    node: node.clone(),
                    epoch,
                };
                record.add(Event::Authority { node, epoch, until });
                if rng.chance(5) {
                    let to = if rng.chance(500) { "a" } else { "b" };
                    if lease.release(record.now(), to.into()) {
                        record.add(ended);
                    }
                }
            }
        }
    });
}

/// AC2.
#[test]
fn inv_01_02_04_never_two_holders() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    let stop = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        for node in NODES {
            let (members, record, stop) = (lab.etcd_seen_from(node), &lab.record, stop.clone());
            let tls = lab.etcd_tls(node);
            scope.spawn(move || compete(node, &members, tls, record, &stop));
        }
        let mut rng = Rng::new(caudalis_host::random());
        // How often the lease changes hands is up to chance. Go on until it was often enough, or
        // far too long.
        let enough = |cuts| cuts >= 12 && lab.record.holders().len() > 5;
        for cuts in 0..40 {
            if enough(cuts) {
                break;
            }
            // Any machine loses its links to any others for a while.
            let machine = caudalis_integration::ETCD[rng.between(0, 4) as usize];
            let others: Vec<_> = caudalis_integration::ETCD
                .into_iter()
                .filter(|_| rng.chance(700))
                .collect();
            lab.record.note(format!("cut {machine} from {others:?}"));
            lab.links.set_cut(&[machine], &others, true);
            std::thread::sleep(Duration::from_millis(rng.between(300, 4_000)));
            lab.links.set_cut(&[machine], &others, false);
            std::thread::sleep(Duration::from_millis(rng.between(0, 1_500)));
        }
        std::thread::sleep(seconds(5));
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!(lab.record.check(), Vec::<String>::new());
    let holders = lab.record.holders();
    println!("{} tenures", holders.len());
    assert!(holders.len() > 5, "{holders:?}");
}

/// Spec 009, AC4: the first node says what kind of installation it is, and a node of another
/// kind never holds the lease.
#[test]
fn inv_01_a_lab_node_never_holds_the_lease_of_a_production_network() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    let scope = Scope("network".into());
    let members = lab.etcd_seen_from("a1");
    let acquire = |lease| StoreOp::Acquire {
        lease: LeaseId(lease),
        node: "x".into(),
        site: "a".into(),
        ttl: Duration::from_secs(2),
    };
    lab.runtime.block_on(async {
        let store = async |kind| {
            EtcdStore::new(&members, kind, lab.etcd_tls("a1"))
                .await
                .unwrap()
        };
        let try_to = async |store: &EtcdStore, endpoint, lease| {
            let request = StoreRequest {
                id: 1,
                endpoint,
                scope: scope.clone(),
                op: acquire(lease),
            };
            store.ask(&request).await
        };
        let ours = store(Installation::Production).await;
        assert!(try_to(&ours, 0, 1).await.is_some() && !ours.is_foreign());
        // The lease is free again, and still a lab node does not get it.
        tokio::time::sleep(Duration::from_secs(4)).await;
        let foreign = store(Installation::Lab).await;
        for endpoint in 0..members.len() {
            assert_eq!(try_to(&foreign, endpoint, 2).await, None);
        }
        assert!(foreign.is_foreign());
        assert!(
            try_to(&store(Installation::Production).await, 0, 3)
                .await
                .is_some()
        );
    });
    // The whole node says so, and works otherwise.
    lab.start_node_as("a1", true);
    lab.start_node_as("b1", false);
    let said = |node: &str| {
        let of =
            |(from, alarm): &(String, Alarm)| from == node && *alarm == Alarm::WrongInstallation;
        lab.record.alarms().iter().any(of)
    };
    lab.wait_until("b1 is in control", seconds(30), || {
        lab.holder() == Some("b1")
    });
    lab.wait_until("a1 says why it is not", seconds(5), || said("a1"));
    assert!(!said("b1"));
    lab.kill_program("b1");
    std::thread::sleep(seconds(8));
    assert_eq!(lab.holder(), None);
}
