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
                // Now and then the node knows of one that the store does not.
                above: rng.between(0, 60),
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
        above: 0,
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
            above: 0,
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

/// A request that is held up on its way, while another node takes the lease and gives it up. Then
/// nobody holds it, just as before, but the epoch is used.
async fn no_epoch_is_given_out_twice(store: &EtcdStore) {
    for step in 0..100u64 {
        let scope = Scope(format!("held-up-{step}"));
        let acquire = |n: u64| StoreOp::Acquire {
            lease: LeaseId(20_000 + 10 * step + n),
            node: "a1".into(),
            site: "a".into(),
            ttl: seconds(60),
            above: 0,
        };
        let mut slow = Box::pin(ask(store, 0, &scope, acquire(1)));
        // It asks several things of etcd, one after the other. Somewhere among them it stops.
        let after = Duration::from_micros(200 * step);
        let first = tokio::time::timeout(after, &mut slow).await;
        let StoreOutcome::Granted { epoch, .. } = ask(store, 1, &scope, acquire(2)).await else {
            continue;
        };
        let release = StoreOp::Release {
            lease: LeaseId(20_000 + 10 * step + 2),
            epoch,
            to: "a".into(),
        };
        let released = ask(store, 1, &scope, release).await;
        assert!(matches!(released, StoreOutcome::Free { .. }));
        assert!(first.is_err(), "both have it");
        let outcome = slow.await;
        let again = matches!(outcome, StoreOutcome::Granted { epoch: new, .. } if new <= epoch);
        assert!(!again, "{after:?}: {outcome:?} after epoch {epoch}");
    }
}

#[test]
fn inv_01_04_etcd_answers_as_the_model_does() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    lab.runtime.block_on(async {
        let store = EtcdStore::new(
            &lab.etcd_seen_from("a1"),
            production("network"),
            lab.etcd_tls("a1"),
        )
        .await
        .unwrap();
        let runs: Vec<_> = (1..=30)
            .map(|seed| tokio::spawn(same_answers(store.clone(), seed)))
            .collect();
        a_lease_runs_out(&store).await;
        one_of_many_wins(&store).await;
        no_epoch_is_given_out_twice(&store).await;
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
        let store = EtcdStore::new(members, production("network"), tls)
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

fn production(network: &str) -> Installation {
    Installation {
        lab: false,
        network: network.into(),
    }
}

fn laboratory(network: &str) -> Installation {
    Installation {
        lab: true,
        ..production(network)
    }
}

/// Tries to take the lease of this installation's network through one member. True if it did.
async fn takes(store: &EtcdStore, network: &str, endpoint: usize) -> bool {
    let op = StoreOp::Acquire {
        lease: LeaseId((caudalis_host::random() >> 2) + 1),
        node: "x".into(),
        site: "a".into(),
        ttl: Duration::from_secs(1),
        above: 0,
    };
    let request = StoreRequest {
        id: 1,
        endpoint,
        scope: Scope(network.into()),
        op,
    };
    let reply = store.ask(&request).await;
    reply.is_some_and(|reply| matches!(reply.outcome, StoreOutcome::Granted { .. }))
}

/// Runs what stands in the runbook, in one block after the other.
fn epoch_in_the_runbook(lab: &Lab, epoch: u64) -> String {
    let runbook = include_str!("../../../docs/runbooks/nobody-in-control.md");
    let (_, runbook) = runbook.split_once("### Check the epoch").unwrap();
    let blocks = runbook.split("```sh\n").skip(1);
    let blocks: Vec<_> = blocks.map(|b| b.split("```").next().unwrap()).collect();
    let [look, set] = blocks[..] else {
        panic!("{blocks:?}");
    };
    assert!(set.starts_with("epoch=1234\n"));
    let tls = "--cacert=/pki/ca.pem --cert=/pki/node-a1.pem --key=/pki/node-a1.key";
    let etcdctl = lab.docker.in_container("etcd-a1", "etcdctl", tls);
    let set = set.replace("epoch=1234", &format!("epoch={epoch}"));
    let script = format!("set -eu\n{etcdctl}{look}echo then\n{set}");
    let done = std::process::Command::new("sh")
        .args(["-c", &script])
        .output();
    let done = done.unwrap();
    assert!(done.status.success(), "{done:?}");
    String::from_utf8(done.stdout).unwrap()
}

/// Spec 017, AC4: the lease store has lost everything, and starts again where it was.
#[test]
fn inv_04_the_epoch_goes_on_after_a_total_loss() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    let scope = Scope("ring-road".into());
    lab.runtime.block_on(async {
        let members = lab.etcd_seen_from("a1");
        let store = EtcdStore::new(&members, production("ring-road"), lab.etcd_tls("a1"));
        let store = store.await.unwrap();
        for (number, epoch) in [1_234, 1, 127, 128, 16_384, 3_000_000]
            .into_iter()
            .enumerate()
        {
            let done = epoch_in_the_runbook(&lab, epoch);
            // There is nothing in a new store.
            let (found, done) = done.split_once("then\n").unwrap();
            assert_eq!(found.trim().is_empty(), number == 0, "{found}");
            assert_eq!(done.trim(), "OK");
            let acquire = StoreOp::Acquire {
                lease: LeaseId(number as u64 + 1),
                node: "b1".into(),
                site: "b".into(),
                ttl: seconds(1),
                above: 0,
            };
            let outcome = ask(&store, number % 5, &scope, acquire).await;
            let granted =
                matches!(outcome, StoreOutcome::Granted { epoch: new, .. } if new == epoch + 1);
            assert!(granted, "{outcome:?} after {epoch}");
            tokio::time::sleep(Duration::from_millis(3_000)).await;
        }
    });
}

/// Spec 009, AC4: the first node to take a lease says which installation it is, and a node of
/// another one never holds a lease there.
#[test]
fn inv_01_a_lab_node_never_holds_the_lease_of_a_production_network() {
    const MARK: &str = "caudalis/installation";
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    let members = lab.etcd_seen_from("a1");
    lab.runtime.block_on(async {
        let store = async |of| {
            EtcdStore::new(&members, of, lab.etcd_tls("a1"))
                .await
                .unwrap()
        };
        // Until the last lease has run out.
        let free = || tokio::time::sleep(Duration::from_millis(2_500));
        let ours = store(production("network")).await;
        assert!(takes(&ours, "network", 0).await && !ours.is_foreign());
        free().await;
        // Somebody mistyped the name: both would command the same signs, under the same epoch.
        for other in [laboratory("network"), production("netwrok")] {
            let foreign = store(other.clone()).await;
            for endpoint in 0..members.len() {
                assert!(
                    !takes(&foreign, &other.network, endpoint).await,
                    "{other:?}"
                );
            }
            assert!(foreign.is_foreign());
        }

        // The mark is gone, as after a repair or in a store of an older release. The leases
        // that are left may be those of real signs.
        let mut etcd = lab.etcd_client("a1").await;
        etcd.delete(MARK, None).await.unwrap();
        let foreign = store(laboratory("network")).await;
        assert!(!takes(&foreign, "network", 0).await && foreign.is_foreign());
        assert!(takes(&ours, "network", 0).await);
        let mark = etcd.get(MARK, None).await.unwrap();
        assert_eq!(mark.kvs()[0].value(), b"production network");

        // Another installation has the store now. Who had it before learns that at once, and does
        // not go on with what it knew.
        free().await;
        etcd.put(MARK, "lab network", None).await.unwrap();
        assert!(!takes(&ours, "network", 0).await && ours.is_foreign());
        assert!(takes(&foreign, "network", 0).await && !foreign.is_foreign());
        free().await;
        etcd.put(MARK, "production network", None).await.unwrap();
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
