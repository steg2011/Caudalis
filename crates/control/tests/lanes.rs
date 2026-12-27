//! Speeds, arrows and crosses over lanes: INV-13, INV-17 and INV-30 (spec 033).
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use caudalis_control::{
    Conflict, Corridor, Gantry, Incident, IncidentKind, PlanEvent, PlanState, Proposal, Reason,
    RoadModel, Warning, step,
};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use proptest::prelude::*;

/// One corridor. A gantry has a speed sign `s<position>` or signs `l<position>-<lane>`, or both.
fn road(normal_kmh: u32, lanes: u8, gantries: &[(u32, bool, bool)]) -> RoadModel {
    let gantry = |(at, speed, over): &(u32, bool, bool)| Gantry {
        position_m: *at,
        speed: speed
            .then(|| format!("s{at}").as_str().into())
            .into_iter()
            .collect(),
        lanes: (1..=lanes)
            .filter(|_| *over)
            .map(|lane| (lane, format!("l{at}-{lane}").as_str().into()))
            .collect(),
        ..Gantry::default()
    };
    let corridor = Corridor {
        normal_kmh,
        limits: BTreeMap::new(),
        max_distance_m: None,
        max_step_kmh: 20,
        lanes,
        gantries: gantries.iter().map(gantry).collect(),
        stations: BTreeMap::new(),
        joins: None,
        lane_changes: BTreeMap::new(),
        exits: [].into(),
        static_signs: Vec::new(),
    };
    RoadModel {
        version: 1,
        corridors: [("a".into(), corridor)].into(),
        canary: None,
    }
}

fn collision(position_m: u32, blocked: &[u8]) -> Incident {
    Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: "a".into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    }
}

fn propose(road: &RoadModel, broken: &[&str], incident: Incident) -> Proposal {
    let state = PlanState {
        road: road.clone(),
        unavailable: broken.iter().map(DeviceId::new).collect(),
        ..PlanState::default()
    };
    step(state, PlanEvent::Incident(incident)).1.remove(0)
}

fn face(value: Option<&OutputValue>) -> String {
    match value.and_then(|value| value.value.as_ref()) {
        Some(Value::SpeedKmh(kmh)) => kmh.to_string(),
        Some(Value::Lane(lane)) => match LaneState::try_from(*lane).unwrap() {
            LaneState::Closed => "x".into(),
            LaneState::MergeLeft => "<".into(),
            LaneState::MergeRight => ">".into(),
            other => format!("{other:?}"),
        },
        None => "-".into(),
        other => format!("{other:?}"),
    }
}

/// What the plan has over the lanes of each gantry, nearest to the incident first. A dash is a sign
/// that has no part in it.
fn rows(road: &RoadModel, plan: &Proposal) -> Vec<String> {
    let corridor = &road.corridors["a"];
    let gantries = corridor.gantries.iter().rev();
    let row = |gantry: &Gantry| {
        let signs = gantry.speed.iter().chain(gantry.lanes.values());
        let faces = signs.map(|sign| face(plan.devices.get(sign).map(|p| &p.value)));
        faces.collect::<Vec<_>>().join(" ")
    };
    gantries.map(row).collect()
}

const FIVE: [(u32, bool, bool); 5] = [
    (1_000, false, true),
    (2_000, false, true),
    (3_000, false, true),
    (4_000, false, true),
    (5_000, false, true),
];

/// AC1: the owner's example.
#[test]
fn a_blocked_lane_has_a_cross_and_the_others_a_speed() {
    let road = road(100, 3, &FIVE);
    let at = |blocked: &[u8]| rows(&road, &propose(&road, &[], collision(5_100, blocked)));
    let (third, usual) = ("80 80 80", "- - -");
    assert_eq!(at(&[1]), ["x 40 40", "> 60 60", third, usual, usual]);
    assert_eq!(at(&[2]), ["40 x 40", "60 < 60", third, usual, usual]);
    assert_eq!(at(&[3]), ["40 40 x", "60 60 <", third, usual, usual]);
    assert_eq!(at(&[1, 2]), ["x x 40", "> > 60", third, usual, usual]);
    assert_eq!(at(&[1, 3]), ["x 40 x", "> 60 <", third, usual, usual]);
    // No lane is left to show a speed at the crosses, and there is nowhere to go (A5).
    let all = at(&[1, 2, 3]);
    assert_eq!(all, ["x x x", "40 40 40", "60 60 60", third, usual]);
    // With no lane blocked, all of them slow down.
    assert_eq!(at(&[])[..3], ["40 40 40", "60 60 60", "80 80 80"]);
}

/// A1: signs beside the road and over the lanes are one taper.
#[test]
fn both_kinds_of_sign_are_one_taper() {
    let road = road(
        110,
        2,
        &[
            (1_000, true, false),
            (2_000, true, true),
            (3_000, false, true),
            (4_000, true, false),
        ],
    );
    let plan = |at| rows(&road, &propose(&road, &[], collision(at, &[1])));
    // From the cross on it is 40, also at the sign between the cross and the collision (A3).
    assert_eq!(plan(4_100), ["40", "x 40", "60 > 60", "80"]);
    assert_eq!(plan(3_100), ["-", "x 40", "60 > 60", "80"]);
    let plan = propose(&road, &[], collision(4_100, &[1]));
    let why = |sign: &str| plan.working.iter().find(|w| w.sign == sign.into());
    assert_eq!(why("s4000").unwrap().reason, Reason::AtIncident);
    assert_eq!(why("l3000-2").unwrap().reason, Reason::AtIncident);
    assert_eq!(why("l3000-1").unwrap().reason, Reason::ClosesLane(1));
    assert_eq!(why("l2000-1").unwrap().reason, Reason::LeavesLane(1));
    assert_eq!(why("l2000-2").unwrap().reason, Reason::StepAbove(40));
    assert_eq!(why("s1000").unwrap().reason, Reason::StepAbove(60));
}

/// A2 and A4.
#[test]
fn a_dark_sign_shifts_the_closure_or_the_step() {
    let road = road(100, 3, &FIVE);
    let at = |broken: &[&str]| rows(&road, &propose(&road, broken, collision(5_100, &[1])));
    // The cross cannot be shown at the nearest gantry. The limit is that of the incident up to it.
    let shifted = ["- 40 40", "x 40 40", "> 60 60", "80 80 80", "- - -"];
    assert_eq!(at(&["l5000-1"]), shifted);
    // Nor the arrow. Traffic in lane 1 has seen nothing there, so the limit waits with it (A4).
    let arrow = ["x 40 40", "- 60 60", "> 60 60", "80 80 80", "- - -"];
    assert_eq!(at(&["l4000-1"]), arrow);
    // Traffic in lane 3 does not see the 60, so the next gantry has it again.
    let speed = ["x 40 40", "> 60 -", "60 60 60", "80 80 80", "- - -"];
    assert_eq!(at(&["l4000-3"]), speed);
    let plan = propose(&road, &["l4000-3"], collision(5_100, &[1]));
    assert_eq!(plan.skipped, [DeviceId::new("l4000-3")].into());
    assert_eq!(plan.warnings, []);
}

#[test]
fn a_road_with_too_few_gantries_is_a_warning() {
    let road = road(100, 2, &FIVE[..2]);
    let plan = propose(&road, &[], collision(2_100, &[1]));
    assert_eq!(rows(&road, &plan), ["x 40", "> 60"]);
    let steep = Warning::SteepDrop {
        corridor: "a".into(),
        sign: "l1000-2".into(),
        kmh: 60,
        normal_kmh: 100,
    };
    assert_eq!(plan.warnings, [steep]);
    let shown = plan.to_string();
    assert!(shown.contains("l2000-2 at 100 m: 40 km/h"), "{shown}");
}

/// A sign that is too far away to close its lane is still part of a taper that has begun.
#[test]
fn a_sign_too_far_away_for_a_cross_has_the_speed() {
    let mut road = road(100, 2, &[(1_000, false, true), (2_000, true, false)]);
    road.corridors.get_mut("a").unwrap().max_distance_m = Some(500);
    let plan = propose(&road, &[], collision(2_100, &[1]));
    assert_eq!(rows(&road, &plan), ["40", "60 60"]);
    assert!(
        plan.warnings
            .iter()
            .any(|w| matches!(w, Warning::LaneNotClosed { .. }))
    );
}

/// Spec 019, A11: an earlier plan passed a sign over that works again. The gantry has one limit.
#[test]
fn a_gantry_has_one_limit() {
    let road = road(100, 2, &FIVE);
    let first = propose(&road, &["l4000-2"], collision(5_100, &[]));
    assert_eq!(rows(&road, &first)[..3], ["40 40", "60 -", "60 60"]);
    let values = first.devices.iter();
    let values = values.map(|(d, p)| (d.clone(), p.value.clone())).collect();
    let state = PlanState {
        road: road.clone(),
        active: [("p1".into(), values)].into(),
        blank: ["l4000-2".into()].into(),
        ..PlanState::default()
    };
    let queue = Incident {
        kind: IncidentKind::Congestion,
        ..collision(4_100, &[])
    };
    let second = step(state, PlanEvent::Incident(queue)).1.remove(0);
    assert_eq!(rows(&road, &second)[..3], ["- -", "60 60", "80 80"]);
}

/// A speed on a sign that another plan has an arrow on is no contradiction: the arrow stays.
#[test]
fn a_speed_over_an_arrow_is_no_conflict() {
    let road = road(100, 3, &FIVE);
    let first = propose(&road, &[], collision(5_100, &[1]));
    let values = first.devices.iter();
    let values = values.map(|(d, p)| (d.clone(), p.value.clone())).collect();
    let active = [("p1".into(), values)].into();
    let state = PlanState {
        road,
        active,
        ..PlanState::default()
    };
    let conflicts = |blocked: &[u8]| -> Vec<Conflict> {
        let event = PlanEvent::Incident(collision(5_100, blocked));
        step(state.clone(), event).1.remove(0).conflicts
    };
    assert_eq!(conflicts(&[]), []);
    assert_ne!(conflicts(&[2, 3]), []);
}

/// Two plans for one place on the road, one for each blocked lane, on a road where lane 1 has no sign at 3,000 m. Both
/// signs there show an arrow, so lane 1 sees no limit, and the sign before has to slow it down.
#[test]
fn inv_13_a_lane_without_a_sign_is_slowed_down_before_two_arrows() {
    let mut road = road(
        70,
        3,
        &[
            (1_000, true, false),
            (2_000, true, false),
            (3_000, false, true),
            (4_000, true, true),
        ],
    );
    let gantries = &mut road.corridors.get_mut("a").unwrap().gantries;
    gantries[2].lanes.remove(&1);
    let made = || {
        let mut state = PlanState {
            road: road.clone(),
            ..PlanState::default()
        };
        let first = step(state.clone(), PlanEvent::Incident(collision(4_500, &[3])))
            .1
            .remove(0);
        let values = first
            .devices
            .iter()
            .map(|(d, p)| (d.clone(), p.value.clone()));
        state.active = [("p1".into(), values.collect())].into();
        let second = step(state, PlanEvent::Incident(collision(4_500, &[2])))
            .1
            .remove(0);
        [first, second]
    };
    let [first, second] = made();
    let shown = |plan: &Proposal, sign: &str| face(plan.devices.get(sign).map(|p| &p.value));
    let faces = |plan| ["s2000", "l3000-2", "l3000-3", "s4000"].map(|sign| shown(plan, sign));
    // By itself, the first one has a limit at 3,000 m for lane 1 to read, over lane 2.
    assert_eq!(faces(&first), ["-", "60", "<", "40"]);
    assert_eq!(faces(&second), ["60", "<", "60", "40"]);
    assert_eq!(shown(&second, "s1000"), "-");
    assert_eq!(
        made().map(|p| p.to_string()),
        [first, second].map(|p| p.to_string())
    );
}

/// A cross of the second plan hides the limit of the first at 3,000 m, where only lane 1 has a sign. The sign before it is
/// too far away for the second plan by itself, but it has to do what the first one counts on.
#[test]
fn inv_13_a_plan_that_hides_a_limit_slows_traffic_down_instead() {
    let mut road = road(
        90,
        3,
        &[
            (1_000, true, false),
            (3_000, false, true),
            (3_500, false, true),
            (4_000, true, true),
        ],
    );
    let corridor = road.corridors.get_mut("a").unwrap();
    corridor.max_distance_m = Some(500);
    corridor.gantries[1].lanes.retain(|lane, _| *lane == 1);
    let state = PlanState {
        road,
        ..PlanState::default()
    };
    let first = step(state.clone(), PlanEvent::Incident(collision(4_000, &[])))
        .1
        .remove(0);
    let shown = |plan: &Proposal, sign: &str| face(plan.devices.get(sign).map(|p| &p.value));
    let faces = |plan| ["s1000", "l3000-1", "l3500-2", "s4000"].map(|sign| shown(plan, sign));
    assert_eq!(faces(&first), ["-", "80", "60", "40"]);
    let values = first
        .devices
        .iter()
        .map(|(d, p)| (d.clone(), p.value.clone()));
    let active = [("p1".into(), values.collect())].into();
    let second = PlanEvent::Incident(collision(3_100, &[1]));
    let second = step(
        PlanState {
            active,
            ..state.clone()
        },
        second,
    )
    .1
    .remove(0);
    assert_eq!(faces(&second), ["80", "x", "-", "-"]);
    // By itself it is as before.
    let alone = PlanEvent::Incident(collision(3_100, &[1]));
    assert_eq!(faces(&step(state, alone).1.remove(0)), ["-", "x", "-", "-"]);
}

/// A gantry with nothing but a message sign has no limit that a plan could hide. Passing one must not send
/// the plan up the whole road for the limits of other plans.
#[test]
fn inv_13_a_message_sign_alone_hides_no_limit() {
    let speed_only = |at| (at, true, false);
    let places = [1_000, 2_000, 3_000, 4_000, 5_000, 6_000, 7_000, 8_000];
    let mut road = road(110, 3, &places.map(speed_only));
    let corridor = road.corridors.get_mut("a").unwrap();
    // The limit is 90 from here on, so a plan further on is back at it sooner, and ends there.
    corridor.limits.insert(4_500, 90);
    // Before the place where a plan for 4,100 m is back at the normal limit.
    let words = Gantry {
        position_m: 1_500,
        message: Some("m1500".into()),
        ..Gantry::default()
    };
    corridor.gantries.insert(1, words);
    assert!(
        corridor
            .gantries
            .is_sorted_by_key(|gantry| gantry.position_m)
    );
    let state = PlanState {
        road,
        ..PlanState::default()
    };
    let shown = |plan: &Proposal, sign: &str| face(plan.devices.get(sign).map(|p| &p.value));
    let faces = |plan| places.map(|at| shown(plan, &format!("s{at}")));

    let first = PlanEvent::Incident(collision(8_100, &[]));
    let first = step(state.clone(), first).1.remove(0);
    assert_eq!(faces(&first), ["-", "-", "-", "-", "-", "80", "60", "40"]);
    let values = first.devices.iter();
    let values = values.map(|(d, p)| (d.clone(), p.value.clone()));
    let active: BTreeMap<_, _> = [("p1".into(), values.collect())].into();

    let congestion = Incident {
        kind: IncidentKind::Congestion,
        ..collision(4_100, &[])
    };
    let alone = step(state.clone(), PlanEvent::Incident(congestion.clone()));
    let alone = alone.1.into_iter().next().unwrap();
    assert_eq!(faces(&alone), ["-", "-", "100", "80", "-", "-", "-", "-"]);
    // It is back at the normal limit at 2,000 m, and says nothing of the sign before that.
    let far = |plan: &Proposal| {
        let noted = plan.working.iter().map(|w| w.sign.as_str().to_owned());
        noted
            .filter(|sign| ["s1000", "s2000"].contains(&sign.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(far(&alone), ["s2000"]);
    // Beside the other plan it is the same: the message sign is between its signs and theirs, no more.
    let both = PlanState { active, ..state };
    let second = step(both, PlanEvent::Incident(congestion)).1.remove(0);
    assert_eq!(faces(&second), faces(&alone));
    assert_eq!(far(&second), ["s2000"]);
}

/// What a sign shows of several plans (ADR 0018), in the order in which the best one wins.
fn strength(value: &OutputValue) -> (u8, u32) {
    match value.value {
        Some(Value::Lane(lane)) if lane == i32::from(LaneState::Closed) => (3, 0),
        Some(Value::Lane(_)) => (2, 0),
        Some(Value::SpeedKmh(kmh)) => (1, u32::MAX - kmh),
        _ => (0, 0),
    }
}

prop_compose! {
    fn any_road()(
        lanes in 1..=4u8,
        normal in 4..=13u32,
        limits in prop::collection::btree_map(0..5_000u32, (4..=13u32).prop_map(|l| l * 10), 0..3),
        max_distance_m in prop::option::of(500..4_000u32),
        gantries in prop::collection::btree_map(0..5_000u32, (any::<bool>(), any::<bool>()), 0..9),
        gaps in prop::collection::btree_set((0..9usize, 1..=4u8), 0..4),
    ) -> RoadModel {
        let gantries: Vec<_> = gantries.into_iter().map(|(at, (s, l))| (at, s, l)).collect();
        let mut road = road(normal * 10, lanes, &gantries);
        let corridor = road.corridors.get_mut("a").unwrap();
        (corridor.limits, corridor.max_distance_m) = (limits, max_distance_m);
        // A gantry may lack the sign of a lane.
        for (gantry, lane) in gaps {
            if let Some(gantry) = corridor.gantries.get_mut(gantry) {
                gantry.lanes.remove(&lane);
            }
        }
        road
    }
}

fn any_incident() -> impl Strategy<Value = Incident> {
    let kinds = [
        IncidentKind::Collision,
        IncidentKind::Breakdown,
        IncidentKind::Roadworks,
        IncidentKind::Congestion,
    ];
    let kind = prop::sample::select(kinds.to_vec());
    let blocked = prop::collection::btree_set(1..=4u8, 0..4);
    (kind, 0..6_000u32, blocked).prop_map(|(kind, at, blocked)| Incident {
        kind,
        ..collision(at, &blocked.into_iter().collect::<Vec<_>>())
    })
}

fn broken_signs(road: &RoadModel, broken: &[prop::sample::Index]) -> BTreeSet<DeviceId> {
    let signs: Vec<_> = road.signs().cloned().collect();
    let broken = broken.iter().filter(|_| !signs.is_empty());
    broken
        .map(|n| signs[n.index(signs.len())].clone())
        .collect()
}

proptest! {
    /// AC2: with any plans together, and any signs dark, no lane has a step that is too large and that
    /// the road did not have before.
    #[test]
    fn inv_13_no_lane_has_a_steep_drop(
        road in any_road(),
        incidents in prop::collection::vec(any_incident(), 0..4),
        broken in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let broken = broken_signs(&road, &broken);
        let mut state = PlanState {
            road: road.clone(),
            unavailable: broken.clone(),
            ..PlanState::default()
        };
        for (n, incident) in incidents.into_iter().enumerate() {
            let plan = step(state.clone(), PlanEvent::Incident(incident)).1.remove(0);
            for proposed in plan.devices.keys() {
                prop_assert!(!broken.contains(proposed));
            }
            let values = plan.devices.into_iter().map(|(d, p)| (d, p.value)).collect();
            state.active.insert(format!("p{n}").as_str().into(), values);
        }
        let corridor = &road.corridors["a"];
        for lane in 1..=corridor.lanes {
            // The last limit that traffic in this lane has seen, and what is normal there.
            let mut last: Option<(u32, u32)> = None;
            for gantry in &corridor.gantries {
                let normal = corridor.normal_at(gantry.position_m);
                // In a lane without a sign, traffic reads those beside it (A1).
                let own = gantry.lanes.get(&lane);
                let beside = gantry.lanes.values().filter(|_| own.is_none());
                let over = gantry.speed.iter().chain(own).chain(beside);
                for sign in over.filter(|s| !broken.contains(*s)) {
                    let claims = state.active.values().filter_map(|v| v.get(sign));
                    let value = claims.max_by_key(|v| strength(v));
                    let kmh = match value.map(|v| v.value.as_ref().unwrap()) {
                        None => normal,
                        Some(Value::SpeedKmh(kmh)) => *kmh,
                        // The lane is to be empty from here on (A6).
                        Some(_) => {
                            last = last.filter(|_| own != Some(sign));
                            continue;
                        }
                    };
                    prop_assert!(kmh <= normal);
                    if let Some((before, normal_before)) = last {
                        let idle = kmh == normal && normal_before > normal + 20;
                        prop_assert!(idle || before <= kmh + 20, "lane {lane}: {before}, then {kmh} at {sign}: {:?}", state.active);
                    }
                    last = Some((kmh, normal));
                }
            }
        }
    }

    /// Wherever a cross is, the lanes beside it have the limit of the incident, and so has every sign
    /// between the two (A3). No lane is closed that is not blocked.
    #[test]
    fn beside_a_cross_is_the_limit_of_the_incident(
        road in any_road(),
        incident in any_incident(),
        broken in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let state = PlanState {
            road: road.clone(),
            unavailable: broken_signs(&road, &broken),
            ..PlanState::default()
        };
        let plan = step(state, PlanEvent::Incident(incident.clone())).1.remove(0);
        let corridor = &road.corridors["a"];
        let closed: OutputValue = Value::Lane(LaneState::Closed.into()).into();
        let mut crossed = false;
        for gantry in corridor.gantries.iter().filter(|g| g.position_m <= incident.position_m) {
            for (lane, sign) in &gantry.lanes {
                if plan.devices.get(sign).is_some_and(|p| p.value == closed) {
                    prop_assert!(incident.blocked_lanes.contains(lane));
                    crossed = true;
                }
            }
            if crossed {
                let speeds = gantry.speed.iter().chain(gantry.lanes.values());
                for sign in speeds.filter(|sign| !plan.skipped.contains(*sign)) {
                    let normal = corridor.normal_at(gantry.position_m);
                    let shown = plan.devices.get(sign).map(|p| &p.value.value);
                    let slow = match shown {
                        Some(Some(Value::SpeedKmh(kmh))) => *kmh <= 40,
                        Some(_) => true,
                        None => normal <= 40,
                    };
                    prop_assert!(slow, "{sign} {shown:?}");
                }
            }
        }
    }

    /// CLAUDE.md, control-determinism: two runs give the same bytes.
    #[test]
    fn inv_17_30_two_replays_over_lanes(
        road in any_road(),
        incidents in prop::collection::vec(any_incident(), 0..4),
        broken in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let run = || {
            let unavailable = broken_signs(&road, &broken);
            let mut state = PlanState { road: road.clone(), unavailable, ..PlanState::default() };
            let mut text = String::new();
            for (n, incident) in incidents.iter().enumerate() {
                let plan = step(state.clone(), PlanEvent::Incident(incident.clone())).1.remove(0);
                let values = plan.devices.iter().map(|(d, p)| (d.clone(), p.value.clone()));
                state.active.insert(format!("p{n}").as_str().into(), values.collect());
                text += &format!("{plan}{plan:?}");
            }
            text
        };
        prop_assert_eq!(run(), run());
    }
}
