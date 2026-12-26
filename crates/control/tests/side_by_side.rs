//! Speed signs that stand side by side, each a device of its own: INV-13, INV-20 and INV-30 (spec 035).
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use caudalis_control::{
    Incident, IncidentKind, PlanEvent, PlanState, Proposal, Reason, RoadModel, SpeedRules, fixture,
    speed_step, step,
};
use caudalis_proto::DeviceId;
use caudalis_proto::control::SpeedState;
use caudalis_proto::field::Measurement;
use caudalis_proto::field::output_value::Value;

/// Gantry `n` of the fixture has `sn` on the left and `sn-right`, and nothing else.
fn road() -> RoadModel {
    let mut road = fixture::road();
    for gantry in &mut road.corridors.get_mut(fixture::CORRIDOR).unwrap().gantries {
        let right = DeviceId::new(format!("{}-right", gantry.speed[0]));
        gantry.speed.push(right);
        gantry.lanes.clear();
        gantry.message = None;
    }
    road
}

/// The answer to a collision just after gantry 8.
fn propose(unavailable: &[&str]) -> Proposal {
    let state = PlanState {
        road: road(),
        unavailable: unavailable.iter().map(|id| (*id).into()).collect(),
        ..PlanState::default()
    };
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m: 4_200,
        blocked_lanes: [].into(),
    };
    step(state, PlanEvent::Incident(incident)).1.remove(0)
}

fn limits(plan: &Proposal) -> BTreeMap<&str, u32> {
    let signs = plan.devices.iter();
    let limits = signs.map(|(id, proposed)| match proposed.value.value {
        Some(Value::SpeedKmh(kmh)) => (id.as_str(), kmh),
        _ => panic!("{id}"),
    });
    limits.collect()
}

/// AC1.
#[test]
fn inv_13_two_signs_at_one_place_are_one_step() {
    let plan = propose(&[]);
    let both = [
        ("s8", 40),
        ("s8-right", 40),
        ("s7", 60),
        ("s7-right", 60),
        ("s6", 80),
        ("s6-right", 80),
    ];
    assert_eq!(limits(&plan), both.into());
    assert_eq!(plan.warnings, []);
}

/// AC1.
#[test]
fn inv_13_20_the_one_beside_a_dark_sign_is_still_used() {
    for (dark, other) in [("s7", "s7-right"), ("s7-right", "s7")] {
        let plan = propose(&[dark]);
        assert_eq!(plan.skipped, [dark.into()].into());
        let mut expected = BTreeMap::from([("s8", 40), ("s8-right", 40), (other, 60)]);
        // No step where a sign is dark, so 60 comes once more.
        expected.extend([("s6", 60), ("s6-right", 60), ("s5", 80), ("s5-right", 80)]);
        assert_eq!(limits(&plan), expected);
        let of_dark = plan.working.iter().find(|w| w.sign.as_str() == dark);
        assert_eq!(of_dark.unwrap().reason, Reason::OutOfUse);
    }
}

/// AC2: slow traffic at the detector after gantry 8.
#[test]
fn inv_13_30_queue_protection_gives_both_the_same() {
    let corridor = &road().corridors[fixture::CORRIDOR];
    let run = || {
        let mut state = SpeedState::default();
        let mut all = Vec::new();
        for round in 1..=3 {
            let slow = Measurement {
                station_id: "d8".into(),
                round,
                vehicles: 10,
                speed_kmh: 20,
                ..Measurement::default()
            };
            let (after, limits) =
                speed_step(&SpeedRules::default(), corridor, &state, round, &[slow]);
            state = after;
            all.push(limits);
        }
        all
    };
    let rounds = run();
    let last = rounds.last().unwrap().iter();
    let last: Vec<_> = last.map(|l| (l.device_id.as_str(), l.kmh)).collect();
    let expected = [("s7", 80), ("s7-right", 80), ("s8", 60), ("s8-right", 60)];
    assert_eq!(last, expected);
    assert_eq!(format!("{rounds:?}"), format!("{:?}", run()));
}

/// AC1.
#[test]
fn inv_30_the_same_events_give_the_same_bytes() {
    for dark in [&[][..], &["s8"], &["s7-right", "s6"]] {
        let (one, two) = (propose(dark), propose(dark));
        assert_eq!(one.to_string(), two.to_string());
        assert_eq!(format!("{one:?}"), format!("{two:?}"));
    }
}

/// A3: the order in which two signs stand matters, and one sign alone counts as before.
#[test]
fn the_digest_knows_each_sign() {
    let digest = |change: fn(&mut Vec<DeviceId>)| {
        let mut corridor = road().corridors.remove(fixture::CORRIDOR).unwrap();
        change(&mut corridor.gantries[0].speed);
        corridor.digest()
    };
    let digests = [
        digest(|_| ()),
        digest(|s| s.reverse()),
        digest(|s| s.truncate(1)),
    ];
    assert!(digests[0] != digests[1] && digests[1] != digests[2] && digests[0] != digests[2]);
}
