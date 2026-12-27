//! Proposals that an operator has changed: INV-13, INV-17, INV-20 and INV-30 (spec 034).
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use caudalis_control::{
    Changes, Conflict, Gantry, Incident, IncidentKind, Join, PlanEvent, PlanState, Proposal,
    Reason, RoadModel, Warning, fixture, step,
};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use proptest::prelude::*;

fn collision(position_m: u32, blocked: &[u8]) -> Incident {
    Incident {
        id: "i1".into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    }
}

fn on(state: &PlanState, incident: Incident, changes: Changes) -> Proposal {
    let event = PlanEvent::Changed(incident, changes);
    step(state.clone(), event).1.remove(0)
}

fn fixture_state() -> PlanState {
    PlanState {
        road: fixture::road(),
        ..PlanState::default()
    }
}

fn propose(incident: Incident, changes: Changes) -> Proposal {
    on(&fixture_state(), incident, changes)
}

fn kmh(kmh: u32) -> Option<OutputValue> {
    Some(Value::SpeedKmh(kmh).into())
}

fn lane(state: LaneState) -> Option<OutputValue> {
    Some(Value::Lane(state.into()).into())
}

fn by_hand(signs: &[(&str, Option<OutputValue>)]) -> Changes {
    let signs = signs.iter();
    Changes {
        signs: signs.map(|(id, v)| ((*id).into(), v.clone())).collect(),
        ..Changes::default()
    }
}

/// The speed signs of the plan, nearest to the incident first.
fn speeds(plan: &Proposal) -> Vec<(String, u32)> {
    let mut signs: Vec<_> = plan.devices.iter().collect();
    signs.sort_by_key(|(_, p)| p.distance_m);
    let speeds = signs.into_iter().filter_map(|(id, p)| match p.value.value {
        Some(Value::SpeedKmh(kmh)) if id.as_str().starts_with('s') => {
            Some((id.as_str().to_owned(), kmh))
        }
        _ => None,
    });
    speeds.collect()
}

fn list(signs: &[(&str, u32)]) -> Vec<(String, u32)> {
    let signs = signs.iter();
    signs.map(|(id, kmh)| ((*id).to_owned(), *kmh)).collect()
}

/// AC1. Gantries stand every 500 m, so the first before 4,200 m is 8.
#[test]
fn inv_13_the_limit_at_the_incident_and_where_it_begins() {
    let plain = propose(collision(4_200, &[]), Changes::default());
    assert_eq!(speeds(&plain), list(&[("s8", 40), ("s7", 60), ("s6", 80)]));

    let faster = Changes {
        incident_kmh: Some(60),
        ..Changes::default()
    };
    let faster = propose(collision(4_200, &[3]), faster);
    assert_eq!(speeds(&faster), list(&[("s8", 60), ("s7", 80)]));

    // From gantry 6 on, which is 1,200 m before.
    for hold_m in [701, 1_200] {
        let earlier = Changes {
            hold_m,
            ..Changes::default()
        };
        let earlier = propose(collision(4_200, &[]), earlier);
        let expected = [("s8", 40), ("s7", 40), ("s6", 40), ("s5", 60), ("s4", 80)];
        assert_eq!(speeds(&earlier), list(&expected), "{hold_m}");
        assert_eq!(earlier.warnings, []);
    }
}

/// A ramp that joins where the limit is held low has to come down to it.
#[test]
fn inv_13_a_ramp_follows_a_limit_that_begins_earlier() {
    let mut state = fixture_state();
    let mut ramp = state.road.corridors[fixture::CORRIDOR].clone();
    (ramp.lanes, ramp.stations) = (1, BTreeMap::new());
    ramp.gantries.truncate(3);
    for gantry in &mut ramp.gantries {
        let name = format!("r{}", gantry.position_m);
        gantry.speed = vec![name.as_str().into()];
        gantry.lanes.clear();
        gantry.message = None;
    }
    ramp.joins = Some(Join {
        length_m: 1_600,
        corridor: fixture::CORRIDOR.into(),
        position_m: 3_200,
    });
    state.road.corridors.insert("ramp".into(), ramp);
    let limits = |hold_m| {
        let changes = Changes {
            hold_m,
            ..Changes::default()
        };
        let plan = on(&state, collision(4_200, &[]), changes);
        ["r1500", "r1000", "r500"].map(|id| plan.devices.get(id).map(|p| p.value.clone()))
    };
    assert_eq!(limits(0), [kmh(80), None, None]);
    assert_eq!(limits(1_200), [kmh(40), kmh(60), kmh(80)]);
}

/// The first gantry that traffic from a ramp meets may have nothing but a message sign. The limit that it comes
/// down to is on the one after it.
#[test]
fn inv_13_a_drop_from_a_ramp_is_seen_past_a_message_sign() {
    let drops = |words: bool| {
        let mut state = fixture_state();
        let mut ramp = state.road.corridors[fixture::CORRIDOR].clone();
        (ramp.lanes, ramp.stations) = (1, BTreeMap::new());
        ramp.gantries.truncate(3);
        for gantry in &mut ramp.gantries {
            let name = format!("r{}", gantry.position_m);
            gantry.speed = vec![name.as_str().into()];
            gantry.lanes.clear();
            gantry.message = None;
        }
        ramp.joins = Some(Join {
            length_m: 1_600,
            corridor: fixture::CORRIDOR.into(),
            position_m: 3_200,
        });
        state.road.corridors.insert("ramp".into(), ramp);
        if words {
            // Between the end of the ramp and gantry 7, which is at 3,500 m.
            let main = state.road.corridors.get_mut(fixture::CORRIDOR).unwrap();
            let words = Gantry {
                position_m: 3_300,
                message: Some("words".into()),
                ..Gantry::default()
            };
            main.gantries.insert(6, words);
            assert!(main.gantries.is_sorted_by_key(|gantry| gantry.position_m));
        }
        // The plan has 80 on the ramp, before 60 at gantry 7. Somebody takes the 80 away.
        let plan = on(&state, collision(4_200, &[]), by_hand(&[("r1500", None)]));
        assert!(!plan.devices.contains_key("r1500"));
        let drops = plan.warnings.iter().filter_map(|warning| match warning {
            Warning::BigDrop {
                sign,
                kmh,
                before_kmh,
                ..
            } => Some((sign.as_str().to_owned(), *before_kmh, *kmh)),
            _ => None,
        });
        drops.collect::<Vec<_>>()
    };
    assert_eq!(drops(false), [("s7".to_owned(), 100, 60)]);
    assert_eq!(drops(true), drops(false));
}

/// AC2.
#[test]
fn inv_13_a_sign_set_by_hand_is_checked() {
    // Lane 3 is blocked: a cross at gantry 8, an arrow at 7.
    let incident = || collision(4_200, &[3]);
    let drops = |plan: &Proposal| {
        let drops = plan.warnings.iter().filter_map(|warning| match warning {
            Warning::BigDrop {
                sign,
                kmh,
                before_kmh,
                ..
            } => Some((sign.as_str().to_owned(), *before_kmh, *kmh)),
            _ => None,
        });
        drops.collect::<Vec<_>>()
    };

    // One sign that agrees with those beside it.
    let plan = propose(incident(), by_hand(&[("s5", kmh(90))]));
    assert_eq!(plan.devices["s5"].value, kmh(90).unwrap());
    let reason = |plan: &Proposal, sign: &str| {
        let worked = plan.working.iter().find(|w| w.sign.as_str() == sign);
        worked.unwrap().reason
    };
    assert_eq!(reason(&plan, "s5"), Reason::ByHand);
    assert_eq!(drops(&plan), []);

    // A restriction is taken away in the middle.
    let without = [("s7", None), ("l7-1", None), ("l7-2", None)];
    let plan = propose(incident(), by_hand(&without));
    assert!(!plan.devices.contains_key("s7"));
    assert_eq!(reason(&plan, "s7"), Reason::LeftOut);
    assert_eq!(drops(&plan), [("s8".to_owned(), 100, 40)]);

    // A sign that the planner did not use.
    let plan = propose(incident(), by_hand(&[("s4", kmh(80)), ("s2", kmh(40))]));
    assert_eq!(plan.devices["s4"].distance_m, 2_200);
    assert_eq!(drops(&plan), [("s2".to_owned(), 100, 40)]);

    // The cross is taken away, or the arrow before it.
    let left_open = Warning::LaneLeftOpen {
        corridor: fixture::CORRIDOR.into(),
        lane: 3,
    };
    let plan = propose(incident(), by_hand(&[("l8-3", kmh(40))]));
    assert_eq!(plan.warnings, [left_open]);
    let no_arrow = |lane| Warning::NoMergeArrow {
        corridor: fixture::CORRIDOR.into(),
        lane,
    };
    let plan = propose(incident(), by_hand(&[("l7-3", kmh(60))]));
    assert_eq!(plan.warnings, [no_arrow(3)]);
    // Another lane is closed by hand, without and with an arrow.
    let closed = ("l8-2", lane(LaneState::Closed));
    let plan = propose(incident(), by_hand(std::slice::from_ref(&closed)));
    assert_eq!(plan.warnings, [no_arrow(2)]);
    let arrow = ("l7-2", lane(LaneState::MergeLeft));
    let plan = propose(incident(), by_hand(&[closed, arrow]));
    assert_eq!(plan.warnings, []);
}

/// A3.
#[test]
fn a_sign_that_does_not_work_cannot_be_set_by_hand() {
    let mut state = fixture_state();
    state.unavailable = [DeviceId::new("s5"), DeviceId::new("s7")].into();
    let changes = by_hand(&[("s5", kmh(60)), ("s7", None), ("elsewhere", kmh(60))]);
    let plan = on(&state, collision(4_200, &[]), changes);
    assert!(!plan.devices.contains_key("s5") && !plan.devices.contains_key("elsewhere"));
    // The operator does not want 7, so it is not missed.
    assert_eq!(plan.skipped, [DeviceId::new("s5")].into());
}

fn in_force(state: &mut PlanState, plan: &Proposal) {
    let values = plan.devices.iter();
    let values = values.map(|(id, p)| (id.clone(), p.value.clone()));
    state.active = [("1-1".into(), values.collect())].into();
}

/// AC3. The plan that is to go counts for conflicts, and not for the limits.
#[test]
fn inv_20_the_plan_before_counts_while_it_is_there() {
    let mut state = fixture_state();
    state.unavailable = [DeviceId::new("l7-1")].into();
    let before = on(&state, collision(4_200, &[2]), Changes::default());
    in_force(&mut state, &before);
    state.unavailable.clear();
    state.blank = [DeviceId::new("l7-1")].into();
    let instead = |replaces: Option<&str>, blocked: &[u8]| {
        let changes = Changes {
            replaces: replaces.map(Into::into),
            incident_kmh: Some(80),
            ..Changes::default()
        };
        on(&state, collision(4_200, blocked), changes)
    };
    // The plan before skipped one sign of gantry 7, which is blank. Another plan beside it holds that
    // sign low, and one in its place gives it the usual limit.
    let blank = |plan: Proposal| plan.devices["l7-1"].value.clone();
    assert_eq!(blank(instead(None, &[])), kmh(60).unwrap());
    assert_eq!(blank(instead(Some("1-1"), &[])), kmh(100).unwrap());

    let conflicts = instead(Some("1-1"), &[1]).conflicts;
    let with_it = |c: &Conflict| {
        let (Conflict::OpposingArrows(signs) | Conflict::ArrowIntoClosedLane(signs)) = c;
        signs.plan.as_ref().map(|plan| plan.as_str()) == Some("1-1")
    };
    assert!(!conflicts.is_empty() && conflicts.iter().all(with_it));
}

fn any_changes() -> impl Strategy<Value = Changes> {
    let signs = (0..3_u8, 1..=10_u32, 1..=3_u32, 0..6_u32).prop_map(|(kind, n, over, what)| {
        let sign = match kind {
            0 => format!("s{n}"),
            _ => format!("l{n}-{over}"),
        };
        let value = match what {
            0 => None,
            1 if kind > 0 => lane(LaneState::Closed),
            what => kmh(20 * what),
        };
        (DeviceId::new(sign), value)
    });
    let signs = prop::collection::btree_map(signs.clone().prop_map(|s| s.0), signs, 0..4);
    let limit = prop::option::of((2..=10_u32).prop_map(|n| n * 10));
    (limit, 0..3_000_u32, signs).prop_map(|(incident_kmh, hold_m, signs)| Changes {
        incident_kmh,
        hold_m,
        signs: signs.into_values().collect(),
        replaces: None,
    })
}

/// What the traffic in a lane reads at each gantry. `None` is an arrow or a cross.
fn read(road: &RoadModel, plan: &Proposal, over: u8) -> Vec<Option<u32>> {
    let corridor = &road.corridors[fixture::CORRIDOR];
    let gantries = corridor.gantries.iter();
    let signs = gantries.flat_map(|g| g.speed.iter().chain(g.lanes.get(&over)));
    let shown = signs.map(
        |sign| match plan.devices.get(sign).map(|p| &p.value.value) {
            Some(Some(Value::SpeedKmh(kmh))) => Some(*kmh),
            Some(_) => None,
            None => Some(100),
        },
    );
    shown.collect()
}

proptest! {
    /// Whatever an operator changes, every drop that is too big has a warning.
    #[test]
    fn inv_13_17_30_no_big_drop_goes_unnoticed(
        position_m in 400..5_500_u32,
        blocked in prop::collection::btree_set(1..=3_u8, 0..=3),
        changes in any_changes(),
    ) {
        let blocked: Vec<_> = blocked.into_iter().collect();
        let plan = propose(collision(position_m, &blocked), changes.clone());
        let again = propose(collision(position_m, &blocked), changes);
        prop_assert_eq!(format!("{plan:?}"), format!("{again:?}"));
        let steep = (1..=3).any(|over| {
            let mut read = read(&fixture::road(), &plan, over);
            read.insert(0, Some(100));
            read.windows(2).any(|pair| matches!(pair, [Some(a), Some(b)] if *a > b + 20))
        });
        let warned = plan.warnings.iter().any(|warning| {
            matches!(warning, Warning::BigDrop { .. } | Warning::SteepDrop { .. })
        });
        prop_assert!(!steep || warned, "{plan}");
    }
}
