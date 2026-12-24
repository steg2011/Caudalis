//! INV-01, INV-02 and INV-04, with several managers against one store, under lost and
//! delayed messages, pauses and clocks that run at different rates.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_lease::{
    LeaseConfig, LeaseEvent, LeaseManager, MemoryStore, Scope, StoreOutcome, StoreReply,
    StoreRequest,
};
use caudalis_proto::{SiteId, Timestamp};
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
    fn clock(&self, truth: u64) -> Timestamp {
        Timestamp::from_millis(self.offset + truth * self.rate / 100)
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
    fn inv_01_02_04_one_authority_at_a_time(lucks in prop::collection::vec(luck(), 4)) {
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
                        let outcome = store.apply(Timestamp::from_millis(now), &request.scope, &request.op);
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
            for (node, manager) in nodes.iter_mut().enumerate() {
                if !lucks[node].paused(now)
                    && let Some(request) = manager.poll(lucks[node].clock(now))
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
fn drive(
    manager: &mut LeaseManager,
    store: &mut MemoryStore,
    now: Timestamp,
) -> Option<LeaseEvent> {
    let request = manager.poll(now)?;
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

fn at(millis: u64) -> Timestamp {
    Timestamp::from_millis(millis)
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
    store.extend_all(at(1_500));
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
        asked.extend(holder.poll(now).map(|r| r.endpoint));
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
    let request = node.poll(at(0)).unwrap();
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
