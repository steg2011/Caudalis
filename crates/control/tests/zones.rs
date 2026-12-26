//! Limits by place, a largest distance and ramps: INV-13, INV-17 and INV-30 (spec 031).
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use caudalis_control::{
    Corridor, Gantry, Incident, IncidentKind, Join, PlanEvent, PlanState, PlanValues, Proposal,
    Reason, RoadModel, SpeedRules, Warning, speed_step, step,
};
use caudalis_proto::control::SpeedState;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, Measurement};
use caudalis_proto::{CorridorId, DeviceId};
use proptest::prelude::*;

/// A corridor whose speed signs are named after it and their positions.
fn corridor(id: &str, normal_kmh: u32, speed_signs: &[u32]) -> Corridor {
    let gantry = |at: &u32| Gantry {
        position_m: *at,
        speed: vec![format!("{id}{at}").as_str().into()],
        ..Gantry::default()
    };
    Corridor {
        normal_kmh,
        limits: BTreeMap::new(),
        max_distance_m: None,
        max_step_kmh: 20,
        lanes: 2,
        gantries: speed_signs.iter().map(gantry).collect(),
        stations: BTreeMap::new(),
        joins: None,
        lane_changes: BTreeMap::new(),
        exits: [].into(),
        static_signs: Vec::new(),
    }
}

fn road(corridors: impl IntoIterator<Item = (&'static str, Corridor)>) -> RoadModel {
    let corridors = corridors.into_iter().map(|(id, c)| (id.into(), c));
    RoadModel {
        version: 1,
        corridors: corridors.collect(),
        canary: None,
    }
}

fn incident(kind: IncidentKind, corridor: &str, position_m: u32) -> Incident {
    Incident {
        id: "i1".into(),
        kind,
        corridor: corridor.into(),
        position_m,
        blocked_lanes: [1].into(),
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

fn speeds(proposal: &Proposal) -> BTreeMap<&str, u32> {
    let devices = proposal.devices.iter();
    let speed = |(d, p): (&'_ DeviceId, &caudalis_control::Proposed)| match p.value.value {
        Some(Value::SpeedKmh(kmh)) => Some((d.as_str().to_owned(), kmh)),
        _ => None,
    };
    let speeds: Vec<_> = devices.filter_map(speed).collect();
    let find = |id: &str| proposal.devices.keys().find(|d| d.as_str() == id);
    speeds
        .into_iter()
        .filter_map(|(id, kmh)| Some((find(&id)?.as_str(), kmh)))
        .collect()
}

#[test]
fn a_taper_ends_at_the_limit_of_the_place() {
    let mut a = corridor("a", 110, &[1_000, 2_000, 3_000, 4_000, 5_000]);
    a.limits = [(3_500, 90), (4_500, 80)].into();
    let road = road([("a", a)]);
    // 80 is less than a collision calls for further up, and is shown until then.
    let collision = propose(&road, &[], incident(IncidentKind::Collision, "a", 5_100));
    let all = [("a2000", 100), ("a3000", 80), ("a4000", 60), ("a5000", 40)];
    assert_eq!(speeds(&collision), all.into());
    // At 80, the limit of the last sign is right as it is.
    let mut queue = incident(IncidentKind::Congestion, "a", 5_100);
    queue.blocked_lanes.clear();
    assert_eq!(speeds(&propose(&road, &[], queue.clone())), [].into());
    // If that one does not work, the one before it is the first, and has a higher limit.
    let queue = propose(&road, &["a5000"], queue);
    assert_eq!(speeds(&queue), [("a3000", 100), ("a4000", 80)].into());
}

/// AC2.
#[test]
fn the_nearest_speed_sign_has_to_be_near_enough() {
    let mut a = corridor("a", 100, &[1_000, 2_000, 6_000]);
    a.gantries[2].message = Some("message".into());
    a.max_distance_m = Some(3_000);
    let road = road([("a", a)]);
    let at = |position, broken: &[&str]| {
        let proposal = propose(
            &road,
            broken,
            incident(IncidentKind::Collision, "a", position),
        );
        let speeds = speeds(&proposal);
        speeds
            .into_iter()
            .map(|(id, kmh)| (id.to_owned(), kmh))
            .collect::<Vec<_>>()
    };
    let signs = |signs: &[(&str, u32)]| -> Vec<(String, u32)> {
        signs
            .iter()
            .map(|(id, kmh)| ((*id).to_owned(), *kmh))
            .collect()
    };
    assert_eq!(at(5_001, &[]), []);
    assert_eq!(at(5_000, &[]), signs(&[("a1000", 60), ("a2000", 40)]));
    // Once it has begun, it is finished, however far that is (INV-13).
    assert_eq!(
        at(9_000, &[]),
        signs(&[("a1000", 80), ("a2000", 60), ("a6000", 40)])
    );
    // One that does not work is no reason to use the next, which is too far away.
    assert_eq!(at(9_000, &["a6000"]), []);
    // The distance is not for message signs.
    let far = propose(&road, &[], incident(IncidentKind::Collision, "a", 60_000));
    let devices: Vec<_> = far.devices.keys().map(|d| d.as_str()).collect();
    assert_eq!(devices, ["message"]);
}

/// AC3.
#[test]
fn a_plan_goes_on_up_a_ramp() {
    let mut ramp = corridor("r", 80, &[100, 300]);
    ramp.gantries[1].message = Some("words".into());
    ramp.gantries[1].lanes = [(1, "lane".into())].into();
    ramp.joins = Some(Join {
        length_m: 400,
        corridor: "a".into(),
        position_m: 2_500,
    });
    let mut a = corridor("a", 100, &[1_000, 2_000, 3_000]);
    a.gantries[2].lanes = [(1, "closed".into())].into();
    let road = road([("a", a), ("r", ramp)]);
    let after = propose(&road, &[], incident(IncidentKind::Collision, "a", 3_200));
    // Both ways to the sign at 3,000 rise by one step for each sign.
    let all = [("a1000", 80), ("a2000", 60), ("a3000", 40), ("r300", 60)];
    let lane = ("lane", 60);
    assert_eq!(speeds(&after), all.into_iter().chain([lane]).collect());
    assert_eq!(after.devices["r300"].distance_m, 700 + 100);
    let text = Value::Text("COLLISION 800 M".into());
    assert_eq!(after.devices["words"].value, text.into());
    // Lane 1 of the ramp is another one, and is not closed.
    let closed = Value::Lane(LaneState::Closed.into());
    assert_eq!(after.devices["closed"].value, closed.into());
    // Where the ramp has joined, but no sign follows it.
    let between = propose(&road, &[], incident(IncidentKind::Collision, "a", 2_500));
    assert_eq!(between.devices["r300"].value, Value::SpeedKmh(40).into());
    assert_eq!(between.devices["r100"].value, Value::SpeedKmh(60).into());
    // Before the ramp.
    let before = propose(&road, &[], incident(IncidentKind::Collision, "a", 2_499));
    assert_eq!(speeds(&before), [("a1000", 60), ("a2000", 40)].into());
    // On it.
    let on_it = propose(&road, &[], incident(IncidentKind::Collision, "r", 350));
    assert_eq!(speeds(&on_it), [("r100", 60), ("r300", 40)].into());
    assert_eq!(
        on_it.devices["lane"].value.value,
        Some(Value::Lane(LaneState::Closed.into()))
    );
}

/// Spec 032, AC1.
#[test]
fn lane_signs_keep_to_the_largest_distance() {
    let mut a = corridor("a", 100, &[1_000, 2_000, 6_000]);
    for (gantry, sign) in a.gantries.iter_mut().zip(["l1", "l2", "l3"]) {
        gantry.lanes = [(1, sign.into())].into();
    }
    a.gantries[0].message = Some("words".into());
    a.max_distance_m = Some(3_000);
    let road = road([("a", a)]);
    let at = |position| {
        let plan = propose(&road, &[], incident(IncidentKind::Collision, "a", position));
        let action = |value: &Value| matches!(value, Value::Lane(_));
        let value = |sign| plan.devices.get(sign)?.value.value.as_ref();
        let lanes = ["l1", "l2", "l3"].map(|sign| value(sign).is_some_and(action));
        assert!(plan.devices.contains_key("words"));
        let kinds: Vec<_> = plan.warnings.iter().map(Warning::kind).collect();
        (lanes, kinds)
    };
    assert_eq!(at(4_000), ([true, true, false], vec!["steep_drop"]));
    // The arrow would be too far away. The sign has the speed of its gantry (spec 033).
    let arrow = vec!["steep_drop", "no_merge_arrow"];
    assert_eq!(at(4_001), ([false, true, false], arrow));
    let none = vec!["no_speed_sign", "lane_not_closed"];
    assert_eq!(at(5_001), ([false; 3], none));
}

/// Spec 032, AC2.
#[test]
fn a_blocked_lane_means_40() {
    let road = road([("a", corridor("a", 100, &[1_000, 2_000, 3_000, 4_000]))]);
    use IncidentKind::{Breakdown, Collision, Congestion, Roadworks};
    for (kind, otherwise) in [
        (Collision, 40),
        (Breakdown, 60),
        (Roadworks, 60),
        (Congestion, 80),
    ] {
        let mut incident = incident(kind, "a", 4_100);
        let all = [("a2000", 80), ("a3000", 60), ("a4000", 40)];
        assert_eq!(speeds(&propose(&road, &[], incident.clone())), all.into());
        incident.blocked_lanes.clear();
        assert_eq!(speeds(&propose(&road, &[], incident))["a4000"], otherwise);
    }
}

/// Spec 032, AC4 and A6.
#[test]
fn each_warning_has_its_cause() {
    let mut a = corridor("a", 100, &[1_000, 2_000, 3_000, 4_000]);
    for gantry in &mut a.gantries {
        let sign = format!("lane{}", gantry.position_m);
        gantry.lanes = [(1, sign.as_str().into())].into();
    }
    let mut ramp = corridor("r", 80, &[]);
    ramp.joins = Some(Join {
        length_m: 400,
        corridor: "a".into(),
        position_m: 3_500,
    });
    let road = road([("a", a), ("r", ramp)]);
    let of = |broken: &[&str], at| {
        let plan = propose(&road, broken, incident(IncidentKind::Collision, "a", at));
        plan.warnings
    };
    // Before the ramp joins there are enough signs for everything.
    assert_eq!(of(&[], 3_400), []);
    // Its traffic would join at 80, where the next sign has 40.
    let fast = |kmh| Warning::FastRamp {
        corridor: "r".into(),
        kmh,
        normal_kmh: 80,
    };
    assert_eq!(of(&[], 4_100), [fast(60)]);
    assert_eq!(of(&["a4000"], 4_100), [fast(40)]);
    let steep = |sign: &str, kmh| Warning::SteepDrop {
        corridor: "a".into(),
        sign: sign.into(),
        kmh,
        normal_kmh: 100,
    };
    assert_eq!(of(&["a1000"], 3_400), [steep("a2000", 60)]);
    // One step more, and all is well again.
    assert_eq!(of(&["a1000"], 3_499), [steep("a2000", 60)]);
    let none = Warning::NoSpeedSign {
        corridor: "a".into(),
        kmh: 40,
        normal_kmh: 100,
    };
    let lane = Warning::LaneNotClosed {
        corridor: "a".into(),
        lane: 1,
    };
    assert_eq!(of(&[], 900), [none, lane]);
    let arrow = Warning::NoMergeArrow {
        corridor: "a".into(),
        lane: 1,
    };
    assert_eq!(of(&[], 1_100), [steep("a1000", 40), arrow]);

    // With all lanes blocked there is nowhere to go, and no arrow is missing.
    let mut all = incident(IncidentKind::Collision, "a", 1_100);
    all.blocked_lanes = [1, 2].into();
    let kinds = propose(&road, &[], all).warnings;
    let kinds: Vec<_> = kinds.iter().map(Warning::kind).collect();
    // This road names no exit.
    assert_eq!(kinds, ["steep_drop", "lane_not_closed", "no_exit"]);

    // How it came about.
    let plan = propose(
        &road,
        &["a3000"],
        incident(IncidentKind::Collision, "a", 4_100),
    );
    let speeds = plan
        .working
        .iter()
        .filter(|w| !w.sign.as_str().starts_with("lane"));
    let speeds: Vec<_> = speeds.map(|w| (w.sign.as_str(), w.reason)).collect();
    let expected = [
        ("a4000", Reason::AtIncident),
        ("a3000", Reason::OutOfUse),
        ("a2000", Reason::StepAbove(40)),
        ("a1000", Reason::StepAbove(60)),
    ];
    assert_eq!(speeds, expected);
}

/// Spec 019, A13: a sign that is blank for a plan in force does not show its normal limit.
#[test]
fn inv_13_33_a_blank_sign_does_not_end_a_taper() {
    let mut a = corridor("a", 90, &[1_000, 2_000, 3_000]);
    a.limits = [(1_500, 60)].into();
    let road = road([("a", a)]);
    let blank = |blank: &[&str]| {
        let state = PlanState {
            road: road.clone(),
            blank: blank.iter().map(DeviceId::new).collect(),
            ..PlanState::default()
        };
        let collision = incident(IncidentKind::Collision, "a", 3_100);
        step(state, PlanEvent::Incident(collision)).1.remove(0)
    };
    assert_eq!(speeds(&blank(&[])), [("a3000", 40)].into());
    let lit = [("a1000", 80), ("a2000", 60), ("a3000", 40)];
    assert_eq!(speeds(&blank(&["a2000"])), lit.into());
}

/// A road file cannot say this, but a test or a later reader might.
#[test]
fn ramps_in_a_circle_end() {
    let onto = |corridor: &str| Join {
        length_m: 5_000,
        corridor: corridor.into(),
        position_m: 100,
    };
    let (mut a, mut b) = (corridor("a", 100, &[50]), corridor("b", 100, &[60]));
    (a.joins, b.joins) = (Some(onto("b")), Some(onto("a")));
    let road = road([("a", a), ("b", b)]);
    let proposal = propose(&road, &[], incident(IncidentKind::Collision, "a", 200));
    assert_eq!(proposal.devices["a50"].distance_m, 150);
}

/// AC4.
#[test]
fn a_queue_far_from_any_sign_sets_none() {
    let mut a = corridor("a", 100, &[1_000, 2_000]);
    a.limits = [(1_500, 90)].into();
    a.max_distance_m = Some(500);
    a.stations = [("near".into(), 2_500), ("far".into(), 2_501)].into();
    let queue = |station: &str| {
        let mut state = SpeedState::default();
        let mut limits = Vec::new();
        for round in 1..=2 {
            let slow = [Measurement {
                station_id: station.into(),
                round,
                occupancy_permille: 1_000,
                ..Measurement::default()
            }];
            (state, limits) = speed_step(&SpeedRules::default(), &a, &state, round, &slow);
        }
        assert!(state.stations.iter().any(|s| s.queue));
        limits
            .into_iter()
            .map(|l| (l.device_id, l.kmh))
            .collect::<Vec<_>>()
    };
    assert_eq!(queue("far"), []);
    let both = [("a1000".to_owned(), 80), ("a2000".to_owned(), 60)];
    assert_eq!(queue("near"), both);
}

const CORRIDORS: [&str; 4] = ["a", "b", "c", "d"];

prop_compose! {
    /// Any corridor, with a ramp's end that leads onto one of those before it.
    fn any_corridor(n: usize)(
        signs in prop::collection::btree_set(0..5_000u32, 0..8),
        normal in 4..=13u32,
        limits in prop::collection::btree_map(0..5_000u32, (4..=13u32).prop_map(|l| l * 10), 0..4),
        max_distance_m in prop::option::of(0..4_000u32),
        onto in prop::option::of((any::<prop::sample::Index>(), 0..=5_000u32)),
    ) -> Corridor {
        let signs: Vec<_> = signs.into_iter().collect();
        let joins = onto.filter(|_| n > 0).map(|(onto, position_m)| Join {
            length_m: 5_000,
            corridor: CORRIDORS[onto.index(n)].into(),
            position_m,
        });
        Corridor { limits, max_distance_m, joins, ..corridor(CORRIDORS[n], normal * 10, &signs) }
    }
}

fn any_road() -> impl Strategy<Value = RoadModel> {
    let four = (
        any_corridor(0),
        any_corridor(1),
        any_corridor(2),
        any_corridor(3),
    );
    four.prop_map(|(a, b, c, d)| road(CORRIDORS.into_iter().zip([a, b, c, d])))
}

fn any_incident() -> impl Strategy<Value = Incident> {
    let kinds = [
        IncidentKind::Collision,
        IncidentKind::Breakdown,
        IncidentKind::Roadworks,
        IncidentKind::Congestion,
    ];
    let kind = prop::sample::select(kinds.to_vec());
    let corridor = prop::sample::select(CORRIDORS.to_vec());
    (kind, corridor, 0..6_000u32).prop_map(|(kind, corridor, at)| incident(kind, corridor, at))
}

/// The working sign that traffic meets next, from a position on.
fn next<'a>(
    road: &'a RoadModel,
    works: &dyn Fn(&DeviceId) -> bool,
    from: (&'a CorridorId, u32),
) -> Option<(&'a Corridor, &'a Gantry)> {
    let (id, after) = from;
    let corridor = &road.corridors[id];
    let ahead = corridor.gantries.iter().filter(|g| g.position_m >= after);
    let working = ahead.filter(|g| g.speed.first().is_some_and(works));
    if let Some(gantry) = working.min_by_key(|g| g.position_m) {
        return Some((corridor, gantry));
    }
    let join = corridor.joins.as_ref()?;
    next(road, works, (&join.corridor, join.position_m))
}

proptest! {
    /// AC1.
    #[test]
    fn inv_13_no_drop_on_a_road_with_zones_and_ramps(
        road in any_road(),
        incidents in prop::collection::vec(any_incident(), 0..4),
        broken in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let signs: Vec<DeviceId> = road.signs().cloned().collect();
        let broken: BTreeSet<&str> = broken.iter()
            .filter(|_| !signs.is_empty())
            .map(|n| signs[n.index(signs.len())].as_str())
            .collect();
        let broken: Vec<_> = broken.into_iter().collect();
        let plans: Vec<_> = incidents.into_iter().map(|i| propose(&road, &broken, i)).collect();
        let plans: Vec<_> = plans.iter().map(speeds).collect();
        let works = |sign: &DeviceId| !broken.contains(&sign.as_str());
        let shown = |corridor: &Corridor, gantry: &Gantry| {
            let sign = gantry.speed.first().unwrap().as_str();
            let normal = corridor.normal_at(gantry.position_m);
            let planned = plans.iter().filter_map(|p| p.get(sign)).min().copied();
            (planned.unwrap_or(normal), normal)
        };
        for (id, corridor) in &road.corridors {
            for gantry in &corridor.gantries {
                if !works(gantry.speed.first().unwrap()) {
                    continue;
                }
                let (kmh, normal) = shown(corridor, gantry);
                prop_assert!(kmh <= normal);
                if let Some((there, ahead)) = next(&road, &works, (id, gantry.position_m + 1)) {
                    let (then, normal_then) = shown(there, ahead);
                    // Too steep already, without any plan: that is not made worse.
                    let idle = then == normal_then && normal > normal_then + 20;
                    prop_assert!(idle || kmh <= then + 20, "{gantry:?} {kmh}, {ahead:?} {then}");
                }
            }
        }
    }

    /// Spec 032, AC3: wherever traffic comes from, it meets no drop of more than one step on its way
    /// to the incident, or there is a warning about that way.
    #[test]
    fn inv_13_a_steep_drop_is_never_without_a_warning(
        road in any_road(),
        incident in any_incident(),
        broken in prop::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let signs: Vec<DeviceId> = road.signs().cloned().collect();
        let broken = broken.iter().filter(|_| !signs.is_empty());
        let broken: Vec<_> = broken.map(|n| signs[n.index(signs.len())].as_str()).collect();
        let works = |sign: &DeviceId| !broken.contains(&sign.as_str());
        let plan = propose(&road, &broken, incident.clone());
        let limits = speeds(&plan);
        for start in road.corridors.keys() {
            // The corridors that traffic from here goes through, up to the incident.
            let (mut way, mut from) = (vec![(start, 0)], (start, 0));
            while *from.0 != incident.corridor {
                let Some(join) = &road.corridors[from.0].joins else { break };
                from = (&join.corridor, join.position_m);
                way.push(from);
            }
            if *from.0 != incident.corridor || from.1 > incident.position_m {
                continue;
            }
            // How far it is from the end of the ramp to the incident.
            let ends = way.windows(2).map(|pair| {
                let next = &road.corridors[pair[1].0];
                let end = if pair[1].0 == &incident.corridor { incident.position_m }
                    else { next.joins.as_ref().unwrap().length_m };
                end.saturating_sub(pair[1].1)
            });
            let beyond: u32 = ends.sum();
            let most = road.corridors[&incident.corridor].max_distance_m;
            let too_far = way.len() > 1 && most.is_some_and(|most| beyond > most);
            // The limit it arrives with, at the first sign or at the end of the corridor.
            let corridor = &road.corridors[start];
            let end = if way.len() == 1 { incident.position_m } else { corridor.joins.as_ref().unwrap().length_m };
            let first = next(&road, &works, (start, 0));
            let (at, sign) = match first {
                Some((there, gantry)) if std::ptr::eq(there, corridor) && gantry.position_m <= end =>
                    (gantry.position_m, gantry.speed.first()),
                // Somewhere further on, if it is before the incident.
                Some((there, gantry)) if !std::ptr::eq(there, corridor)
                    && (!std::ptr::eq(there, &road.corridors[&incident.corridor])
                        || gantry.position_m <= incident.position_m) =>
                    (end, gantry.speed.first()),
                _ => (end, None),
            };
            let arrives = corridor.normal_at(at);
            let drop = match sign {
                // One without a part in the plan is no worse than on any other day.
                Some(sign) => limits.get(sign.as_str()).is_some_and(|kmh| arrives > kmh + 20),
                None => arrives > 40 && !too_far,
            };
            let warned = |w: &Warning| way.iter().any(|(id, _)| *id == w.corridor());
            let speed = |w: &&Warning| !w.kind().contains("lane") && !w.kind().contains("arrow");
            prop_assert!(!drop || plan.warnings.iter().filter(speed).any(warned),
                "{start} {arrives} {sign:?} {limits:?} {:?}", plan.warnings);
        }
    }

    /// The same if signs fail and come back between the plans, as spec 019 has it: one that every
    /// plan skipped is blank and does not count, and one that only the latest skipped is a known
    /// gap (019 A11).
    #[test]
    fn inv_13_33_no_drop_with_zones_and_ramps_when_signs_come_back(
        road in any_road(),
        steps in prop::collection::vec(
            (any_incident(), prop::collection::vec(any::<prop::sample::Index>(), 0..5)), 0..4),
    ) {
        let signs: Vec<DeviceId> = road.signs().cloned().collect();
        let mut state = PlanState { road: road.clone(), ..PlanState::default() };
        let mut plans: Vec<Proposal> = Vec::new();
        for (incident, broken) in steps {
            let broken = broken.iter().filter(|_| !signs.is_empty());
            state.unavailable = broken.map(|n| signs[n.index(signs.len())].clone()).collect();
            let skipped = plans.iter().flat_map(|p| &p.skipped);
            let set = |sign: &&DeviceId| plans.iter().any(|p| p.devices.contains_key(*sign));
            state.blank = skipped.filter(|sign| !set(sign)).cloned().collect();
            let plan = step(state.clone(), PlanEvent::Incident(incident)).1.remove(0);
            let values = plan.devices.iter().map(|(d, p)| (d.clone(), p.value.clone()));
            state.active.insert(format!("p{}", plans.len()).as_str().into(), values.collect());
            plans.push(plan);
        }
        let excused = |sign: &DeviceId| {
            let knows = |p: &&Proposal| p.devices.contains_key(sign) || p.skipped.contains(sign);
            plans.iter().rfind(knows).is_some_and(|p| p.skipped.contains(sign))
        };
        let limits: Vec<_> = plans.iter().map(speeds).collect();
        let planned = |sign: &DeviceId| limits.iter().filter_map(|p| p.get(sign.as_str())).min().copied();
        let lit = |sign: &DeviceId| planned(sign).is_some() || !excused(sign);
        let shown = |corridor: &Corridor, gantry: &Gantry| {
            let normal = corridor.normal_at(gantry.position_m);
            (planned(gantry.speed.first().unwrap()).unwrap_or(normal), normal)
        };
        for (id, corridor) in &road.corridors {
            for gantry in &corridor.gantries {
                let sign = gantry.speed.first().unwrap();
                if !lit(sign) || excused(sign) {
                    continue;
                }
                let (kmh, normal) = shown(corridor, gantry);
                if let Some((there, ahead)) = next(&road, &lit, (id, gantry.position_m + 1)) {
                    let (then, normal_then) = shown(there, ahead);
                    let idle = then == normal_then && normal > normal_then + 20;
                    // A dark sign between the two that failed only after the plan for the second
                    // had been made (019 A14).
                    let sign = ahead.speed.first().unwrap();
                    let made = limits.iter().position(|p| p.get(sign.as_str()) == Some(&then));
                    let mut passed = Vec::new();
                    let mut at = (id, gantry.position_m + 1);
                    while let Some((on, dark)) = next(&road, &|_| true, at) {
                        if dark.speed == ahead.speed {
                            break;
                        }
                        let on = road.corridors.iter().find(|(_, c)| std::ptr::eq(*c, on));
                        passed.push(dark.speed.first().unwrap());
                        at = (on.unwrap().0, dark.position_m + 1);
                    }
                    let failed = |s: &&DeviceId| plans.iter().rposition(|p| p.skipped.contains(*s));
                    let since = made.is_some() && passed.iter().any(|s| failed(s) > made);
                    prop_assert!(idle || since || kmh <= then + 20, "{gantry:?} {kmh}, {ahead:?} {then}");
                }
            }
        }
    }

    /// A road that is not too steep has no step that is, even while nothing happens.
    #[test]
    fn inv_13_a_road_that_is_not_too_steep_has_no_steep_step(road in any_road()) {
        let steep = road.corridors.iter().any(|(id, corridor)| {
            corridor.gantries.iter().any(|gantry| {
                let ahead = next(&road, &|_| true, (id, gantry.position_m + 1));
                ahead.is_some_and(|(there, ahead)| {
                    corridor.normal_at(gantry.position_m) > there.normal_at(ahead.position_m) + 20
                })
            })
        });
        prop_assert_eq!(steep, road.too_steep().is_some());
    }

    /// AC5.
    #[test]
    fn inv_17_30_two_replays_on_a_road_with_ramps(
        road in any_road(),
        incidents in prop::collection::vec(any_incident(), 0..5),
    ) {
        let run = || {
            let mut state = PlanState { road: road.clone(), ..PlanState::default() };
            let mut text = String::new();
            for (n, incident) in incidents.iter().enumerate() {
                let proposals;
                (state, proposals) = step(state, PlanEvent::Incident(incident.clone()));
                let devices = proposals[0].devices.iter();
                let values: PlanValues = devices.map(|(d, p)| (d.clone(), p.value.clone())).collect();
                state.active.insert(format!("p{n}").as_str().into(), values);
                text += &format!("{}{:?}", proposals[0], proposals[0]);
            }
            text
        };
        prop_assert_eq!(run(), run());
    }
}
