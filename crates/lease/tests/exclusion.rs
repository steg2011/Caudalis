//! INV-01, INV-02 and INV-04, with several managers against one store, under lost and
//! delayed messages, pauses and clocks that run at different rates.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_lease::{
    LeaseConfig, LeaseEvent, LeaseManager, MemoryStore, Scope, StoreOp, StoreOutcome, StoreReply,
    StoreRequest,
};
use caudalis_proto::{SiteId, Uptime};
use proptest::prelude::*;

const STEP: u64 = 10;

/// One node's luck: how its clock errs, and what happens to each of its messages.
#[derive(Clone, Debug)]
struct Luck {
    offset: u64,
    /// Percent of true rate.
    rate: u64,
    /// For each message in turn: `None` to lose it, or its delay.
    messages: Vec<Option<u64>>,
    /// Pauses, as start and length.
    pauses: Vec<(u64, u64)>,
}

impl Luck {
    fn clock(&self, truth: u64) -> Uptime {
        Uptime::from_millis(self.offset + truth * self.rate / 100)
    }

    fn paused(&self, truth: u64) -> bool {
        self.pauses
            .iter()
            .any(|(from, length)| (*from..from + length).contains(&truth))
    }
}

fn luck() -> impl Strategy<Value = Luck> {
    let message = prop_oneof![1 => Just(None), 4 => (0..60u64).prop_map(Some), 1 => (0..3_000u64).prop_map(Some)];
    (
        0..1_000_000u64,
        // Five percent either way: far worse than any real clock.
        95..=105u64,
        prop::collection::vec(message, 20..60),
        prop::collection::vec((0..20_000u64, 100..5_000u64), 0..4),
    )
        .prop_map(|(offset, rate, messages, pauses)| Luck {
            offset,
            rate,
            messages,
            pauses,
        })
}

fn manager(node: usize, luck: &Luck) -> LeaseManager {
    let site = SiteId::new(if node < 2 { "a" } else { "b" });
    let config = LeaseConfig::new(
        Scope("all".into()),
        format!("n{node}").as_str().into(),
        site,
        3,
    );
    LeaseManager::new(config, (node as u64 + 1) << 32, luck.clock(0))
}

enum Message {
    Request(StoreRequest),
    Reply(StoreReply),
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn inv_01_02_04_one_authority_at_a_time(
        lucks in prop::collection::vec(luck(), 4),
        releases in prop::collection::vec((0..25_000u64, 0..4usize), 0..40),
    ) {
        let mut store = MemoryStore::default();
        let mut nodes: Vec<_> = lucks.iter().enumerate().map(|(i, l)| manager(i, l)).collect();
        let mut sent = [0usize; 4];
        let mut in_transit: BTreeMap<(u64, usize), (usize, Message)> = BTreeMap::new();
        let mut count = 0;
        let mut last_epoch = 0;

        for now in (0..25_000).step_by(STEP as usize) {
            let mut outbox = Vec::new();
            // Deliver what is due. A paused node's messages wait for it.
            let due: Vec<_> = in_transit.range(..(now + 1, 0)).map(|(k, _)| *k).collect();
            for key in due {
                let (node, message) = in_transit.remove(&key).unwrap();
                match message {
                    Message::Reply(reply) if lucks[node].paused(now) => {
                        in_transit.insert((now + STEP, key.1), (node, Message::Reply(reply)));
                    }
                    Message::Reply(reply) => {
                        let event = nodes[node].on_reply(lucks[node].clock(now), &reply);
                        if let Some(LeaseEvent::Acquired { epoch }) = event {
                            prop_assert!(epoch > last_epoch, "epoch {epoch} after {last_epoch}");
                            last_epoch = epoch;
                        }
                    }
                    Message::Request(request) => {
                        let outcome = store.apply(Uptime::from_millis(now), &request.scope, &request.op);
                        if let StoreOutcome::Granted { epoch, .. } = outcome {
                            // INV-02: every earlier holder has already stopped.
                            for (other, manager) in nodes.iter().enumerate() {
                                let clock = lucks[other].clock(now);
                                let authority = manager.authority(clock);
                                prop_assert!(authority.is_none_or(|e| e == epoch), "{other} still commands");
                            }
                        }
                        outbox.push((node, Message::Reply(StoreReply { id: request.id, outcome })));
                    }
                }
            }
            for (at, node) in &releases {
                if *at / STEP == now / STEP && !lucks[*node].paused(now) {
                    nodes[*node].release(lucks[*node].clock(now), SiteId::new("b"));
                }
            }
            for (node, manager) in nodes.iter_mut().enumerate() {
                // A node is not ready for the lease all the time, and each at other times.
                let ready = !(now / 700 + node as u64).is_multiple_of(4);
                if !lucks[node].paused(now)
                    && let Some(request) = manager.poll(lucks[node].clock(now), ready)
                {
                    outbox.push((node, Message::Request(request)));
                }
            }
            for (node, message) in outbox {
                let fate = lucks[node].messages[sent[node] % lucks[node].messages.len()];
                sent[node] += 1;
                if let Some(delay) = fate {
                    count += 1;
                    in_transit.insert((now + delay.max(1), count), (node, message));
                }
            }
            // INV-01: a paused node counts too. It may be about to wake and send.
            let holders = nodes.iter().zip(&lucks).filter(|(n, l)| n.authority(l.clock(now)).is_some());
            prop_assert!(holders.count() <= 1, "two nodes have authority at {now}");
        }
    }
}

/// Runs one manager against a store that answers at once.
fn drive(manager: &mut LeaseManager, store: &mut MemoryStore, now: Uptime) -> Option<LeaseEvent> {
    let request = manager.poll(now, true)?;
    let outcome = store.apply(now, &request.scope, &request.op);
    manager.on_reply(
        now,
        &StoreReply {
            id: request.id,
            outcome,
        },
    )
}

fn steady() -> Luck {
    Luck {
        offset: 0,
        rate: 100,
        messages: Vec::new(),
        pauses: Vec::new(),
    }
}

fn at(millis: u64) -> Uptime {
    Uptime::from_millis(millis)
}

#[test]
fn inv_02_fence_comes_before_the_lease_can_run_out() {
    let mut store = MemoryStore::default();
    let mut holder = manager(0, &steady());
    for now in 0..=5 {
        drive(&mut holder, &mut store, at(now));
    }
    let fence = holder.fence_at().unwrap();
    assert_eq!(holder.authority(fence - Duration::from_millis(1)), Some(1));
    assert_eq!(holder.authority(fence), None);
    // At the fence the store still counts the lease as held, with the margin to spare.
    let read = |store: &mut MemoryStore, now| {
        store.apply(now, &Scope("all".into()), &caudalis_lease::StoreOp::Read)
    };
    let margin = Duration::from_millis(290);
    assert!(matches!(
        read(&mut store, fence + margin),
        StoreOutcome::Held { .. }
    ));
}

#[test]
fn holder_resumes_under_the_same_epoch_if_it_still_has_the_lease() {
    let mut store = MemoryStore::default();
    let mut holder = manager(0, &steady());
    for now in 0..=5 {
        drive(&mut holder, &mut store, at(now));
    }
    // A new store leader restarts the TTL while the holder cannot reach it.
    store.extend_all(at(1_500), Duration::ZERO);
    assert_eq!(holder.authority(at(2_500)), None);
    assert_eq!(drive(&mut holder, &mut store, at(2_500)), None);
    assert_eq!(holder.authority(at(2_501)), Some(1));
}

#[test]
fn tries_every_endpoint_before_the_fence() {
    let mut store = MemoryStore::default();
    let mut holder = manager(0, &steady());
    for now in 0..=5 {
        drive(&mut holder, &mut store, at(now));
    }
    let fence = holder.fence_at().unwrap();
    let mut asked = Vec::new();
    let mut now = at(5);
    while now < fence - Duration::from_millis(250) {
        asked.extend(holder.poll(now, true).map(|r| r.endpoint));
        now = now + Duration::from_millis(10);
    }
    assert_eq!(asked.get(..3), Some(&[0, 1, 2][..]));
}

#[test]
fn a_lost_reply_to_an_acquire_is_recovered_with_the_true_time_left() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    drive(&mut node, &mut store, at(0));
    // The acquire reaches the store but the reply is lost.
    let request = node.poll(at(0), true).unwrap();
    store.apply(at(0), &request.scope, &request.op);
    assert_eq!(
        drive(&mut node, &mut store, at(1_000)),
        Some(LeaseEvent::Acquired { epoch: 1 })
    );
    // One second is left, not two.
    assert!(node.fence_at().unwrap() < at(2_000));
}

#[test]
fn a_node_at_the_last_holders_site_goes_first() {
    let mut store = MemoryStore::default();
    let mut holder = manager(0, &steady());
    let (mut peer, mut remote) = (manager(1, &steady()), manager(2, &steady()));
    for now in 0..100 {
        drive(&mut holder, &mut store, at(now));
        drive(&mut remote, &mut store, at(now));
        drive(&mut peer, &mut store, at(now));
    }
    // The holder dies.
    let mut winner = None;
    for now in 100..4_000 {
        // The remote node is asked first, and still loses.
        if drive(&mut remote, &mut store, at(now)).is_some() {
            winner = winner.or(Some("remote"));
        }
        if drive(&mut peer, &mut store, at(now)).is_some() {
            winner = winner.or(Some("peer"));
        }
    }
    assert_eq!(winner, Some("peer"));
}

/// The store counts from some moment after the request was sent. The holder does not know
/// which, so it must assume the earliest.
#[test]
fn inv_02_the_fence_counts_from_sending_not_from_the_reply() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    drive(&mut node, &mut store, at(0));
    let mut slowly = |node: &mut LeaseManager, now: u64| {
        let request = node.poll(at(now), true).unwrap();
        let outcome = store.apply(at(now), &request.scope, &request.op);
        let id = request.id;
        node.on_reply(at(now + 200), &StoreReply { id, outcome });
    };
    // Two seconds, less the margin of 300 ms.
    slowly(&mut node, 0);
    assert_eq!(node.fence_at(), Some(at(1_700)));
    slowly(&mut node, 400);
    assert_eq!(node.fence_at(), Some(at(2_100)));
}

/// The reply to an acquire is lost, and by the time the node asks again it only reads.
#[test]
fn a_node_that_finds_it_holds_the_lease_already_takes_it_up() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    drive(&mut node, &mut store, at(0));
    let acquire = node.poll(at(0), true).unwrap();
    // The request is slow. The node gives up on it and hears that the lease is still free.
    let retry = node.poll(at(250), true).unwrap();
    node.on_reply(
        at(250),
        &StoreReply {
            id: retry.id,
            outcome: StoreOutcome::Free { reserved_for: None },
        },
    );
    // Now the slow request arrives.
    store.apply(at(260), &acquire.scope, &acquire.op);
    let held = store.apply(at(300), &acquire.scope, &StoreOp::Read);
    let request = node.poll(at(500), true).unwrap();
    let id = request.id;
    node.on_reply(at(500), &StoreReply { id, outcome: held });
    let event = drive(&mut node, &mut store, at(510));
    assert_eq!(event, Some(LeaseEvent::Acquired { epoch: 1 }));
    // Counted from when the store granted it, at 260.
    assert_eq!(node.fence_at(), Some(at(260 + 1_700)));
}

/// The reply to an acquire is lost, and when the node hears that it has the lease, it may not
/// have it any more. Nobody else can take it until it has run out, so it goes back at once.
#[test]
fn inv_24_26_a_lease_that_its_holder_may_not_have_goes_back_at_once() {
    let mut store = MemoryStore::default();
    let (mut node, mut peer) = (manager(0, &steady()), manager(1, &steady()));
    drive(&mut node, &mut store, at(0));
    let acquire = node.poll(at(0), true).unwrap();
    store.apply(at(0), &acquire.scope, &acquire.op);
    let mut requests = 0;
    let mut taken_at = None;
    for now in (250..2_500).step_by(10) {
        // It has fallen behind meanwhile.
        if let Some(request) = node.poll(at(now), false) {
            requests += 1;
            let outcome = store.apply(at(now), &request.scope, &request.op);
            let id = request.id;
            assert_eq!(node.on_reply(at(now), &StoreReply { id, outcome }), None);
        }
        assert_eq!(node.authority(at(now)), None);
        if drive(&mut peer, &mut store, at(now)).is_some() {
            taken_at.get_or_insert(now);
        }
    }
    // The other node at its site need not wait for two seconds.
    assert!(taken_at.unwrap() < 600, "{taken_at:?}");
    // And it does not ask at every turn.
    assert!(requests < 60, "{requests}");
}

/// What a lost reply leaves behind does not let a node jump the queue later.
#[test]
fn a_node_that_was_told_it_holds_the_lease_waits_its_turn_afterwards() {
    let mut store = MemoryStore::default();
    let (mut holder, mut remote) = (manager(0, &steady()), manager(2, &steady()));
    for now in 5_000..5_030 {
        drive(&mut holder, &mut store, at(now));
    }
    // The holder gives the lease to its own site, which the remote node must leave alone for a second.
    holder.release(at(5_040), SiteId::new("a"));
    drive(&mut holder, &mut store, at(5_040));
    // The remote node is not ready, and is told once that the lease is its own, by a store that
    // does not know the epoch.
    let request = remote.poll(at(5_050), false).unwrap();
    let outcome = StoreOutcome::Held {
        lease: remote.lease_id(),
        site: SiteId::new("b"),
        epoch: 0,
    };
    let id = request.id;
    remote.on_reply(at(5_050), &StoreReply { id, outcome });
    for now in 5_051..5_300 {
        if let Some(request) = remote.poll(at(now), false) {
            let outcome = store.apply(at(now), &request.scope, &request.op);
            let id = request.id;
            remote.on_reply(at(now), &StoreReply { id, outcome });
        }
    }
    let mut taken_at = None;
    for now in 5_300..8_000 {
        if drive(&mut remote, &mut store, at(now)).is_some() {
            taken_at.get_or_insert(now);
        }
    }
    assert!(taken_at.unwrap() >= 6_040, "{taken_at:?}");
}

fn lease_id(op: &StoreOp) -> Option<caudalis_lease::LeaseId> {
    match op {
        StoreOp::Acquire { lease, .. } => Some(*lease),
        _ => None,
    }
}

#[test]
fn every_tenure_and_every_lost_race_uses_up_a_lease_id() {
    let mut node = manager(0, &steady());
    let mut ids = Vec::new();
    let mut now = 0;
    // The node asks until it tries to acquire, and gets this answer.
    let mut answer = |node: &mut LeaseManager, outcome: StoreOutcome| {
        loop {
            now += 10;
            let Some(request) = node.poll(at(now), true) else {
                continue;
            };
            let id = request.id;
            if let Some(lease) = lease_id(&request.op) {
                ids.push(lease);
                node.on_reply(at(now), &StoreReply { id, outcome });
                return;
            }
            let outcome = match request.op {
                StoreOp::Renew { .. } => StoreOutcome::NotHeld,
                _ => StoreOutcome::Free { reserved_for: None },
            };
            node.on_reply(at(now), &StoreReply { id, outcome });
        }
    };
    let taken = StoreOutcome::Held {
        lease: caudalis_lease::LeaseId(7),
        site: "a".into(),
        epoch: 4,
    };
    answer(&mut node, taken);
    let granted = StoreOutcome::Granted {
        epoch: 5,
        remaining: Duration::from_secs(2),
    };
    answer(&mut node, granted.clone());
    // It is told that it lost the lease, and tries again.
    answer(&mut node, granted);
    ids.dedup();
    assert_eq!(ids.len(), 3);
}

/// Runs managers in turn, every 10 ms. Returns who acquires the lease first, and when.
fn first(
    nodes: &mut [&mut LeaseManager],
    store: &mut MemoryStore,
    from: u64,
) -> Option<(usize, u64)> {
    (from..from + 5_000).step_by(10).find_map(|now| {
        let mut nodes = nodes.iter_mut().enumerate();
        let event = nodes.find_map(|(n, node)| Some((n, drive(node, store, at(now))?)));
        event
            .filter(|(_, e)| matches!(e, LeaseEvent::Acquired { .. }))
            .map(|(n, _)| (n, now))
    })
}

#[test]
fn inv_28_a_released_lease_goes_to_the_chosen_site_at_once() {
    let mut store = MemoryStore::default();
    let mut holder = manager(0, &steady());
    let (mut peer, mut remote) = (manager(1, &steady()), manager(2, &steady()));
    assert_eq!(first(&mut [&mut holder], &mut store, 0), Some((0, 10)));
    // Everybody knows who holds it.
    for now in (20..1_000).step_by(10) {
        for node in [&mut holder, &mut peer, &mut remote] {
            assert_eq!(drive(node, &mut store, at(now)), None);
        }
    }
    assert!(holder.release(at(1_000), "b".into()));
    // INV-02: it stops before it tells anybody.
    assert_eq!(holder.authority(at(1_000)), None);
    assert!(!holder.release(at(1_000), "b".into()));
    let mut all = [&mut holder, &mut peer, &mut remote];
    let (winner, when) = first(&mut all, &mut store, 1_000).unwrap();
    assert_eq!(winner, 2);
    assert!(when <= 1_200, "{when}");

    // The other way, but nobody is left at the chosen site.
    assert!(remote.release(at(3_000), "a".into()));
    let (_, when) = first(&mut [&mut remote], &mut store, 3_000).unwrap();
    assert!((4_000..4_200).contains(&when), "{when}");
}

#[test]
fn a_release_is_repeated_until_the_store_has_heard_it() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    first(&mut [&mut node], &mut store, 0);
    // A renewal is on its way when the node releases, and its reply comes after.
    let renewal = node.poll(at(500), true).unwrap();
    let outcome = store.apply(at(500), &renewal.scope, &renewal.op);
    node.release(at(500), "b".into());
    let lost = node.poll(at(500), true).unwrap();
    assert!(matches!(lost.op, StoreOp::Release { .. }));
    let id = renewal.id;
    node.on_reply(at(510), &StoreReply { id, outcome });
    assert_eq!(node.authority(at(510)), None);
    let again = node.poll(at(750), true).unwrap();
    assert_eq!(again.op, lost.op);
    assert_ne!(again.endpoint, lost.endpoint);
    let outcome = store.apply(at(750), &again.scope, &again.op);
    let id = again.id;
    assert_eq!(
        node.on_reply(at(750), &StoreReply { id, outcome }),
        None,
        "it knows already"
    );
    let next = node.poll(at(1_000), true).unwrap();
    assert_eq!(next.op, StoreOp::Read);
}

#[test]
fn inv_24_a_node_that_may_not_acquire_only_reads_but_keeps_what_it_has() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    for now in (0..5_000).step_by(10) {
        if let Some(request) = node.poll(at(now), false) {
            assert_eq!(request.op, StoreOp::Read);
            let outcome = store.apply(at(now), &request.scope, &request.op);
            let id = request.id;
            node.on_reply(at(now), &StoreReply { id, outcome });
        }
    }
    assert!(first(&mut [&mut node], &mut store, 5_000).is_some());
    let renewal = (5_010..6_000).find_map(|now| node.poll(at(now), false));
    assert!(matches!(renewal.unwrap().op, StoreOp::Renew { .. }));
}

/// Spec 018, AC2: the store is replaced by an empty one.
#[test]
fn inv_04_a_node_remembers_the_epoch_for_the_store() {
    let mut store = MemoryStore::default();
    let mut node = manager(0, &steady());
    for now in 0..=5 {
        drive(&mut node, &mut store, at(now));
    }
    assert_eq!(node.authority(at(5)), Some(1));
    // By the log there has been more.
    node.has_seen(7);
    node.has_seen(3);
    let mut store = MemoryStore::default();
    let mut epoch = None;
    for now in 6..10_000 {
        if let Some(LeaseEvent::Acquired { epoch: new }) = drive(&mut node, &mut store, at(now)) {
            epoch = epoch.or(Some(new));
        }
    }
    assert_eq!(epoch, Some(8));
}

/// A node on standby reads who holds the lease. That is how it learns of an epoch in which nothing
/// happened that it would hear of otherwise.
#[test]
fn inv_04_a_node_on_standby_remembers_the_epochs_of_others() {
    let mut store = MemoryStore::default();
    let (mut holder, mut other) = (manager(0, &steady()), manager(2, &steady()));
    for tenure in 1..=3 {
        let from = tenure * 10_000;
        let taken = first(&mut [&mut holder], &mut store, from);
        let (_, taken) = taken.unwrap();
        for now in (taken..taken + 1_000).step_by(10) {
            assert_eq!(drive(&mut other, &mut store, at(now)), None);
        }
        // It dies, and starts again.
        holder = manager(0, &steady());
    }
    let mut store = MemoryStore::default();
    let mut nodes = [&mut other];
    assert!(first(&mut nodes, &mut store, 40_000).is_some());
    assert_eq!(
        other.authority(other.fence_at().unwrap() - Duration::from_millis(1)),
        Some(4)
    );
}
