//! Every lane blocked: traffic leaves at the exits before that. INV-13, INV-17, INV-20 and INV-30 (spec 037, AC1 and AC2).
#![allow(clippy::unwrap_used)]

use caudalis_control::{
    Changes, Corridor, Gantry, Incident, IncidentKind, Join, PlanEvent, PlanState, Proposal,
    Reason, RoadModel, Warning, fixture, step,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use proptest::prelude::*;

const X: Value = Value::Lane(LaneState::Closed as i32);
const LEFT: Value = Value::Lane(LaneState::MergeLeft as i32);

fn kmh(kmh: u32) -> Value {
    Value::SpeedKmh(kmh)
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

/// The road of the fixture, with a sign over each lane and a message sign every 500 m, and with these exits.
fn road(exits: &[(u32, &str)]) -> RoadModel {
    let mut road = fixture::road();
    let corridor = road.corridors.get_mut(fixture::CORRIDOR).unwrap();
    corridor.exits = exits.iter().map(|(at, n)| (*at, (*n).to_owned())).collect();
    for (n, gantry) in corridor.gantries.iter_mut().enumerate() {
        gantry.message = Some(format!("m{}", n + 1).as_str().into());
    }
    road
}

/// A ramp of 300 m, with one lane sign in the middle of it if `sign` says so.
fn ramp(road: &mut RoadModel, id: &str, position_m: u32, sign: bool) {
    let gantry = Gantry {
        position_m: 150,
        lanes: [(1, format!("{id}-1").as_str().into())].into(),
        ..Gantry::default()
    };
    let corridor = Corridor {
        normal_kmh: 60,
        lanes: 1,
        gantries: Vec::from_iter(sign.then_some(gantry)),
        stations: [].into(),
        exits: [].into(),
        joins: Some(Join {
            length_m: 300,
            corridor: fixture::CORRIDOR.into(),
            position_m,
        }),
        ..road.corridors[fixture::CORRIDOR].clone()
    };
    road.corridors.insert(id.into(), corridor);
}

fn incident(position_m: u32, blocked: &[u8]) -> Incident {
    Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    }
}

fn planned(state: PlanState, incident: Incident, changes: Changes) -> Proposal {
    step(state, PlanEvent::Changed(incident, changes))
        .1
        .remove(0)
}

fn closed(road: RoadModel, position_m: u32, dark: &[&str]) -> Proposal {
    let state = PlanState {
        road,
        unavailable: dark.iter().map(|id| (*id).into()).collect(),
        ..PlanState::default()
    };
    planned(state, incident(position_m, &[1, 2, 3]), Changes::default())
}

fn shows(plan: &Proposal, sign: &str) -> Option<Value> {
    plan.devices.get(sign).and_then(|p| p.value.value.clone())
}

fn lanes(plan: &Proposal, gantry: u32) -> Vec<Option<Value>> {
    let lanes = 1..=3;
    lanes
        .map(|lane| shows(plan, &format!("l{gantry}-{lane}")))
        .collect()
}

/// The message signs that show something, from the start of the road on.
fn words(plan: &Proposal) -> Vec<(String, String)> {
    let signs = plan.devices.iter();
    let texts = signs.filter_map(|(sign, p)| match &p.value.value {
        Some(Value::Text(text)) => Some((sign.as_str().to_owned(), text.clone())),
        _ => None,
    });
    texts.collect()
}

fn said(sign: &str, text: &str) -> (String, String) {
    (sign.to_owned(), text.to_owned())
}

const EXITS: [(u32, &str); 3] = [(1_100, "First"), (2_200, "Second"), (3_200, "Third")];

/// Exits after gantries 2, 4 and 6. The road is closed at 4,200, after gantry 8.
#[test]
fn inv_13_inv_17_traffic_leaves_before_a_closure() {
    let plan = closed(road(&EXITS), 4_200, &[]);
    // Before the last two exits. The first one would send people off too early.
    let expected = [
        said("m4", "COLLISION AHEAD EXIT NOW"),
        said("m6", "COLLISION AHEAD EXIT NOW"),
        said("m7", "COLLISION 700 M ROAD CLOSED"),
        said("m8", "COLLISION 200 M ROAD CLOSED"),
    ];
    assert_eq!(words(&plan), expected);
    // Every lane is closed after the last exit, and before it traffic goes to lane 1.
    assert_eq!(lanes(&plan, 8), [Some(X), Some(X), Some(X)]);
    assert_eq!(
        lanes(&plan, 7),
        [Some(kmh(40)), Some(kmh(40)), Some(kmh(40))]
    );
    assert_eq!(lanes(&plan, 6), [Some(kmh(40)), Some(X), Some(X)]);
    assert_eq!(lanes(&plan, 5), [Some(kmh(60)), Some(LEFT), Some(LEFT)]);
    assert_eq!(
        lanes(&plan, 4),
        [Some(kmh(80)), Some(kmh(80)), Some(kmh(80))]
    );
    assert_eq!(lanes(&plan, 3), [None, None, None]);
    assert_eq!(plan.warnings, []);
    let reason = |sign: &str| {
        let mut working = plan.working.iter();
        working.find(|w| w.sign == sign.into()).unwrap().reason
    };
    assert_eq!(reason("m6"), Reason::Diverts(3_200));
    assert_eq!(reason("m4"), Reason::Diverts(2_200));
    assert_eq!(reason("m8"), Reason::Words);
}

#[test]
fn a_lane_that_is_open_sends_nobody_off() {
    let state = PlanState {
        road: road(&EXITS),
        ..PlanState::default()
    };
    let plan = planned(state, incident(4_200, &[1, 2]), Changes::default());
    let expected = [said("m7", "COLLISION 700 M"), said("m8", "COLLISION 200 M")];
    assert_eq!(words(&plan), expected);
    assert_eq!(
        lanes(&plan, 6),
        [Some(kmh(80)), Some(kmh(80)), Some(kmh(80))]
    );
}

/// The sign before it says the same, unless there is another exit in between.
#[test]
fn inv_20_a_dark_message_sign_is_passed_over() {
    let plan = closed(road(&EXITS), 4_200, &["m6"]);
    assert_eq!(shows(&plan, "m5"), Some(text("COLLISION AHEAD EXIT NOW")));
    assert_eq!(plan.warnings, []);
    assert!(plan.skipped.contains("m6"));

    let plan = closed(road(&EXITS), 4_200, &["m5", "m6"]);
    let untold = Warning::ExitNotSigned {
        corridor: fixture::CORRIDOR.into(),
        exit: "Third".into(),
    };
    assert_eq!(plan.warnings, [untold]);
    assert_eq!(shows(&plan, "m4"), Some(text("COLLISION AHEAD EXIT NOW")));
}

#[test]
fn the_operator_is_told_what_the_signs_cannot_do() {
    let corridor = || fixture::CORRIDOR.into();
    let no_exit = Warning::NoExit {
        corridor: corridor(),
    };
    // No exit is known at all, or none before the closure.
    for road in [road(&[]), road(&[(4_300, "Later")])] {
        let plan = closed(road, 4_200, &[]);
        assert_eq!(plan.warnings, std::slice::from_ref(&no_exit));
        assert_eq!(lanes(&plan, 8), [Some(X), Some(X), Some(X)]);
        let expected = [
            said("m7", "COLLISION 700 M ROAD CLOSED"),
            said("m8", "COLLISION 200 M ROAD CLOSED"),
        ];
        assert_eq!(words(&plan), expected);
    }
    // The last gantry stands before the exit.
    let plan = closed(road(&[(4_100, "Late")]), 4_200, &[]);
    let open = Warning::RoadNotClosed {
        corridor: corridor(),
    };
    assert_eq!(plan.warnings, [open]);
    assert_eq!(lanes(&plan, 8), [Some(kmh(40)), Some(X), Some(X)]);
}

/// Traffic from a ramp after the last exit has no way out any more.
#[test]
fn a_ramp_into_the_closure_is_closed() {
    let mut road = road(&EXITS);
    ramp(&mut road, "before", 3_100, true);
    ramp(&mut road, "signed", 3_300, true);
    let plan = closed(road.clone(), 4_200, &[]);
    assert_eq!(shows(&plan, "signed-1"), Some(X));
    assert_eq!(shows(&plan, "before-1"), Some(kmh(40)));
    assert_eq!(plan.warnings, []);

    ramp(&mut road, "bare", 3_400, false);
    let warning = |id: &str| Warning::RampIntoClosure {
        corridor: id.into(),
    };
    let plan = closed(road.clone(), 4_200, &[]);
    assert_eq!(plan.warnings, [warning("bare")]);
    let plan = closed(road, 4_200, &["signed-1"]);
    assert_eq!(plan.warnings, [warning("bare"), warning("signed")]);
}

/// AC2: what an operator takes away is missed.
#[test]
fn a_changed_closure_is_looked_at_again() {
    let changed = |road, signs: &[(&str, Option<Value>)]| {
        let state = PlanState {
            road,
            ..PlanState::default()
        };
        let signs = signs.iter();
        let signs = signs.map(|(id, value)| ((*id).into(), value.clone().map(OutputValue::from)));
        let changes = Changes {
            signs: signs.collect(),
            ..Changes::default()
        };
        let plan = planned(state, incident(4_200, &[1, 2, 3]), changes);
        plan.warnings
    };
    let untold = Warning::ExitNotSigned {
        corridor: fixture::CORRIDOR.into(),
        exit: "Third".into(),
    };
    assert_eq!(
        changed(road(&EXITS), &[("m6", None)]),
        std::slice::from_ref(&untold)
    );
    // Leaving at an earlier exit was only a help.
    assert_eq!(changed(road(&EXITS), &[("m4", None)]), []);
    // In other words.
    let own = Some(text("USE THIRD EXIT"));
    assert_eq!(changed(road(&EXITS), &[("m6", own.clone())]), []);
    let mut bare = road(&EXITS);
    for gantry in &mut bare.corridors.get_mut(fixture::CORRIDOR).unwrap().gantries {
        gantry.message = gantry.message.take().filter(|sign| sign.as_str() == "m2");
    }
    assert_eq!(changed(bare.clone(), &[("m1", None)]), [untold]);
    let open = |lane| Warning::LaneLeftOpen {
        corridor: fixture::CORRIDOR.into(),
        lane,
    };
    // The crosses before the exit do not close what is after it.
    assert_eq!(changed(road(&EXITS), &[("l8-2", None)]), [open(2)]);
}

/// A hazard has words and a limit of its own.
#[test]
fn a_hazard_is_planned() {
    let state = || PlanState {
        road: road(&EXITS),
        ..PlanState::default()
    };
    let hazard = |blocked: &[u8]| Incident {
        kind: IncidentKind::Hazard,
        ..incident(4_200, blocked)
    };
    let plan = planned(state(), hazard(&[]), Changes::default());
    assert_eq!(shows(&plan, "m8"), Some(text("HAZARD 200 M")));
    assert_eq!(shows(&plan, "s8"), Some(kmh(60)));
    let plan = planned(state(), hazard(&[1, 2, 3]), Changes::default());
    assert_eq!(shows(&plan, "m6"), Some(text("HAZARD AHEAD EXIT NOW")));
    assert_eq!(shows(&plan, "s8"), Some(kmh(40)));
}

proptest! {
    /// Wherever it is, nobody is stopped before the way out, and only those before one of the last two exits are sent off.
    #[test]
    fn inv_13_inv_30_nobody_is_stopped_before_an_exit(
        exits in prop::collection::btree_set(1_u32..5_000, 0..4),
        at in 1_u32..5_500,
        dark in prop::collection::btree_set(1_u32..=10, 0..4),
    ) {
        let exits: Vec<_> = exits.into_iter().map(|at| (at, "E")).collect();
        let dark: Vec<_> = dark.into_iter().map(|n| format!("m{n}")).collect();
        let dark: Vec<_> = dark.iter().map(String::as_str).collect();
        let plan = closed(road(&exits), at, &dark);
        prop_assert_eq!(&plan, &closed(road(&exits), at, &dark));
        prop_assert_eq!(plan.to_string(), closed(road(&exits), at, &dark).to_string());
        let before: Vec<_> = exits.iter().map(|(at, _)| *at).filter(|exit| *exit < at).collect();
        let mut last = None;
        for n in 1..=10 {
            let place = n * 500;
            let lanes = lanes(&plan, n);
            if lanes.iter().all(|shown| *shown == Some(X)) {
                prop_assert!(before.iter().all(|exit| *exit <= place), "{} is before an exit", place);
            }
            if let Some(Value::Text(text)) = shows(&plan, &format!("m{n}")) && text.ends_with("EXIT NOW") {
                let next = before.iter().position(|exit| *exit > place);
                prop_assert!(next.is_some_and(|next| next + 2 >= before.len()), "{}", place);
            }
            // The limit of the speed signs falls by 20 at most.
            let shown = match shows(&plan, &format!("s{n}")) {
                Some(Value::SpeedKmh(kmh)) => kmh,
                _ => 100,
            };
            if let Some(last) = last.replace(shown) {
                prop_assert!(last <= shown + 20, "{} to {} at {}", last, shown, place);
            }
        }
    }
}
