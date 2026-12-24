//! Spec 004: the replicated event log and the projection built from it.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use caudalis_core::{Alarm, LogStore, Projection, Replica, ReplicaConfig};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::log::event::Change;
use caudalis_proto::log::peer_message::Body;
use caudalis_proto::log::{Deletion, Event, LogRecord, Override, PeerMessage, Records};
use caudalis_proto::{EventId, Message, NodeId, SiteId};
use common::{Disk, up};
use proptest::prelude::*;

fn record(epoch: u64, index: u64, entity: &str, kmh: Option<u32>) -> LogRecord {
    let change = match kmh {
        Some(kmh) => Change::Override(Override {
            device_id: "s1".into(),
            value: Some(Value::SpeedKmh(kmh).into()),
        }),
        None => Change::Deletion(Deletion::default()),
    };
    let event = Event {
        entity_id: entity.into(),
        corridor: "north".into(),
        change: Some(change),
        ..Event::default()
    };
    raw(epoch, index, &event.encode_to_vec())
}

fn raw(epoch: u64, index: u64, event: &[u8]) -> LogRecord {
    let id = EventId { epoch, index };
    LogRecord {
        id: Some(id.into()),
        event: event.to_vec().into(),
    }
}

proptest! {
    /// AC1. The reference knows only the rule, not how it is kept.
    #[test]
    fn inv_22_23_the_order_of_events_does_not_matter(
        events in prop::collection::btree_map((1..4u64, 1..6u64), (0..3u8, prop::option::of(1..120u32)), 1..15),
        order in prop::collection::vec(any::<prop::sample::Index>(), 0..60),
    ) {
        let records: Vec<_> = events
            .iter()
            .map(|((epoch, index), (entity, kmh))| record(*epoch, *index, &entity.to_string(), *kmh))
            .collect();
        let mut in_order = Projection::default();
        records.iter().for_each(|r| in_order.apply(r).unwrap());
        let mut shuffled = Projection::default();
        for index in &order {
            shuffled.apply(index.get(&records)).unwrap();
        }
        records.iter().rev().for_each(|r| shuffled.apply(r).unwrap());
        prop_assert_eq!(in_order.hashes(), shuffled.hashes());

        let (live, deleted) = shuffled.entities();
        for entity in 0..3u8 {
            let mine = events.values().filter(|(e, _)| *e == entity);
            let states: Vec<_> = mine.map(|(_, kmh)| *kmh).collect();
            let name = entity.to_string();
            let gone = states.contains(&None);
            prop_assert_eq!(deleted.contains(name.as_str()), gone);
            prop_assert_eq!(live.contains(name.as_str()), !gone && !states.is_empty());
            if let (false, Some(Some(last))) = (gone, states.last()) {
                let overrides = shuffled.overrides();
                let sets = &overrides["s1"];
                let set = sets.iter().find(|(id, _)| *id == name).unwrap().1;
                prop_assert_eq!(set.value.clone(), Some(Value::SpeedKmh(*last).into()));
            }
        }
    }
}

#[test]
fn hashes_see_every_difference() {
    let hash = |records: &[LogRecord]| {
        let mut projection = Projection::default();
        records.iter().for_each(|r| projection.apply(r).unwrap());
        projection.hashes()
    };
    let all = [
        hash(&[]),
        hash(&[record(1, 1, "a", Some(60))]),
        hash(&[record(1, 1, "a", Some(80))]),
        hash(&[record(1, 2, "a", Some(60))]),
        hash(&[record(2, 1, "a", Some(60))]),
        hash(&[record(1, 1, "b", Some(60))]),
        hash(&[record(1, 1, "a", None)]),
        hash(&[record(1, 1, "a", Some(60)), record(1, 2, "b", Some(60))]),
    ];
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
}

/// Replicas and the links between them. Messages arrive at once unless a node is cut off.
struct Net {
    now: u64,
    nodes: BTreeMap<NodeId, Replica<Disk>>,
    active: NodeId,
    cut: BTreeSet<NodeId>,
}

const NAMES: [&str; 3] = ["a1", "a2", "b1"];

fn site(node: &str) -> SiteId {
    SiteId::new(&node[..1])
}

fn start(node: &str, disk: &Disk, now: u64) -> Replica<Disk> {
    let peers = NAMES.iter().filter(|n| **n != node);
    let peers = peers.map(|n| ((*n).into(), site(n))).collect();
    let config = ReplicaConfig::new(node.into(), peers);
    Replica::start(config, disk.clone(), now + 7, up(now)).unwrap()
}

impl Net {
    fn new(disks: &BTreeMap<&str, Disk>) -> Self {
        let nodes = NAMES.map(|n| (n.into(), start(n, &disks[n], 0)));
        Self {
            now: 0,
            nodes: nodes.into(),
            active: "a1".into(),
            cut: BTreeSet::new(),
        }
    }

    fn run(&mut self, millis: u64) {
        for _ in 0..millis / 10 {
            self.now += 10;
            let mut sent = Vec::new();
            for (name, node) in &mut self.nodes {
                node.on_tick(up(self.now), *name == self.active);
                sent.extend(node.take_messages());
            }
            while let Some((to, message)) = sent.pop() {
                let from = NodeId::new(&message.node_id);
                let lost = self.cut.contains(&from) || self.cut.contains(&to);
                if let Some(node) = self.nodes.get_mut(&to).filter(|_| !lost) {
                    node.on_message(up(self.now), &message, to == self.active);
                    sent.extend(node.take_messages());
                }
            }
        }
    }

    /// An event that the last holder wrote, or that only looks like one.
    fn inject(&mut self, at: &str, record: LogRecord) {
        let records = vec![record];
        let message = PeerMessage {
            node_id: NAMES.iter().find(|n| **n != at).unwrap().to_string(),
            body: Some(Body::Records(Records { records })),
        };
        let node = self.nodes.get_mut(at).unwrap();
        node.on_message(up(self.now), &message, false);
    }

    fn node(&self, name: &str) -> &Replica<Disk> {
        &self.nodes[name]
    }

    fn live(&self, name: &str) -> Vec<&str> {
        let (live, _) = self.node(name).projection().entities();
        live.into_iter().collect()
    }
}

fn disks() -> BTreeMap<&'static str, Disk> {
    NAMES.map(|n| (n, Disk::default())).into()
}

/// AC5. The event that `b1` lacks is on both the others.
#[test]
fn inv_24_a_returning_node_is_ready_only_when_it_has_everything() {
    let disks = disks();
    for name in ["a1", "a2"] {
        for index in 1..=250 {
            let record = record(1, index, &format!("e{index}"), Some(60));
            disks[name].append(&record).unwrap();
        }
    }
    let mut net = Net::new(&disks);
    net.cut.insert("b1".into());
    net.run(9_900);
    assert!(!net.node("b1").ready());
    // The others have each other, but wait for b1 too.
    assert!(!net.node("a1").ready());
    net.run(200);
    // Nobody answers, so there is nobody to catch up with.
    assert!(net.nodes.values().all(Replica::ready));
    assert_eq!(net.live("b1").len(), 0);

    // It hears the others again. Now it knows better.
    net.run(5_000);
    net.cut.clear();
    let mut was_unready = false;
    for _ in 0..100 {
        net.run(10);
        let b1 = net.node("b1");
        was_unready |= !b1.ready();
        assert!(!b1.ready() || net.live("b1").len() == 250 || b1.extent().last(1) == 0);
    }
    assert!(was_unready);
    assert!(net.node("b1").ready());
    assert_eq!(net.live("b1").len(), 250);
}

#[test]
fn inv_24_a_node_waits_for_events_it_was_told_of() {
    let disks = disks();
    disks["a1"].append(&record(1, 1, "e", Some(60))).unwrap();
    let mut net = Net::new(&disks);
    // The disk takes nothing, so b1 cannot catch up, however long it takes.
    *disks["b1"].full.borrow_mut() = true;
    net.run(30_000);
    assert!(net.node("a2").ready());
    assert!(!net.node("b1").ready());
    *disks["b1"].full.borrow_mut() = false;
    net.run(500);
    assert!(net.node("b1").ready());
    assert_eq!(net.live("b1"), ["e"]);
}

/// AC6: nonsense from an earlier holder.
#[test]
fn inv_25_a_malformed_event_is_set_aside_everywhere() {
    let disks = disks();
    let mut net = Net::new(&disks);
    net.run(1_000);
    let bad = EventId { epoch: 1, index: 1 };
    net.inject("a2", raw(1, 1, &[0xff; 5]));
    net.inject("a2", raw(1, 2, &Event::default().encode_to_vec()));
    net.inject("a2", record(1, 3, "good", Some(60)));
    net.run(1_000);
    let worse = EventId { index: 2, ..bad };
    for name in NAMES {
        assert_eq!(net.node(name).dead_letters(), &[bad, worse].into());
        assert_eq!(net.live(name), ["good"]);
        assert!(net.node(name).ready());
        assert_eq!(net.node(name).extent().last(1), 3);
    }
    // They are not a difference between nodes.
    net.run(20_000);
    let alarms = net.nodes.values_mut().map(|n| n.take_alarms().len());
    assert_eq!(alarms.collect::<Vec<_>>(), [2, 2, 2]);
}

/// AC7, for one node: the count is on disk before each try.
#[test]
fn inv_25_an_event_that_kills_the_process_is_given_up_on() {
    let bad = EventId { epoch: 1, index: 1 };
    let disk = Disk::default();
    disk.append(&record(1, 1, "bad", Some(60))).unwrap();
    disk.append(&record(1, 2, "good", Some(60))).unwrap();
    for tries in 1..=3 {
        // It starts, begins, and is gone.
        start("a1", &disk, 0);
        disk.trying(bad, tries).unwrap();
    }
    let mut node = start("a1", &disk, 0);
    node.on_tick(up(0), false);
    assert_eq!(node.dead_letters(), &[bad].into());
    assert_eq!(node.projection().entities().0, ["good"].into());
    let alarms = node.take_alarms();
    assert!(matches!(&alarms[..], [Alarm::EventSetAside { event, .. }] if *event == bad));
    // And it stays that way, without another try.
    let mut node = start("a1", &disk, 0);
    node.on_tick(up(0), false);
    assert_eq!(disk.stored.borrow().tries, [(bad, 3)].into());
    assert_eq!(node.dead_letters().len(), 1);
}

/// The count goes to disk before the event is touched, not after.
#[test]
fn inv_25_nothing_is_tried_that_cannot_be_counted() {
    let disk = Disk::default();
    disk.append(&record(1, 1, "e", Some(60))).unwrap();
    let mut node = start("a1", &disk, 0);
    *disk.full.borrow_mut() = true;
    node.on_tick(up(0), false);
    assert!(node.projection().entities().0.is_empty());
    *disk.full.borrow_mut() = false;
    node.on_tick(up(10), false);
    assert_eq!(node.projection().entities().0, ["e"].into());
    assert!(disk.stored.borrow().tries.is_empty());
}

/// AC4.
#[test]
fn inv_23_a_damaged_projection_is_repaired_with_an_alarm() {
    for damaged in ["b1", "a1"] {
        let disks = disks();
        for index in 1..=3 {
            let record = record(1, index, &format!("e{index}"), Some(60));
            disks["a1"].append(&record).unwrap();
        }
        let mut net = Net::new(&disks);
        net.run(20_000);
        for node in net.nodes.values_mut() {
            assert_eq!(node.take_alarms(), []);
        }
        let node = net.nodes.get_mut(damaged).unwrap();
        assert!(node.projection_mut().damage("e2"));
        net.run(15_000);
        let drift = Alarm::Drift {
            corridor: "north".into(),
        };
        let node = net.nodes.get_mut(damaged).unwrap();
        assert!(node.take_alarms().contains(&drift), "{damaged}");
        for name in NAMES {
            assert_eq!(net.live(name), ["e1", "e2", "e3"], "{name}");
        }
        net.nodes.values_mut().for_each(|n| drop(n.take_alarms()));
        net.run(20_000);
        assert!(net.nodes.values_mut().all(|n| n.take_alarms().is_empty()));
    }
}

/// AC2, at the level of the log: closed at one site, edited at the other.
#[test]
fn inv_22_a_deletion_survives_a_later_edit_from_the_other_side() {
    let disks = disks();
    let created = record(1, 1, "i", Some(60));
    for name in NAMES {
        disks[name].append(&created).unwrap();
    }
    // The old holder deleted it and died before it told anybody.
    disks["a1"].append(&record(1, 2, "i", None)).unwrap();
    // The next one knew nothing of that.
    disks["b1"].append(&record(2, 1, "i", Some(80))).unwrap();
    let mut net = Net::new(&disks);
    net.run(1_000);
    for name in NAMES {
        assert_eq!(net.live(name), Vec::<&str>::new(), "{name}");
        assert_eq!(net.node(name).extent().last(2), 1);
    }
}

/// A12: an event of a later release is kept, passed on and compared.
#[test]
fn inv_29_an_unknown_kind_of_event_is_kept_whole() {
    let mut bytes = Event {
        entity_id: "x/1".into(),
        corridor: "north".into(),
        ..Event::default()
    }
    .encode_to_vec();
    // Field 99 holds an empty message.
    bytes.extend([0x9a, 0x06, 0x00]);
    let disks = disks();
    let mut net = Net::new(&disks);
    net.run(1_000);
    let sent = raw(1, 1, &bytes);
    net.inject("a1", sent.clone());
    net.run(10_000);
    for name in NAMES {
        assert_eq!(net.live(name), ["x/1"]);
        assert_eq!(
            disks[name].stored.borrow().records,
            std::slice::from_ref(&sent)
        );
    }
    assert!(net.nodes.values_mut().all(|n| n.take_alarms().is_empty()));
}
