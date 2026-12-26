//! Lanes that begin and end on the way: INV-13 and INV-30 (spec 036, AC1).
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use caudalis_control::{
    Changes, Gantry, Incident, IncidentKind, LaneChange, PlanEvent, PlanState, Proposal, RoadModel,
    Side, Warning, fixture, step,
};
use caudalis_proto::DeviceId;
use caudalis_proto::field::LaneState;
use caudalis_proto::field::output_value::Value;
use proptest::prelude::*;

const X: Value = Value::Lane(LaneState::Closed as i32);
const LEFT: Value = Value::Lane(LaneState::MergeLeft as i32);
const RIGHT: Value = Value::Lane(LaneState::MergeRight as i32);

const fn kmh(kmh: u32) -> Value {
    Value::SpeedKmh(kmh)
}

/// So many lanes at the start, and then these changes. Every 500 m from 500 to 5,000 there is a sign over each lane
/// that is there, such as `1500-2`.
fn road(lanes: u8, changes: &[(u32, u8, Side)]) -> RoadModel {
    let mut road = fixture::road();
    let corridor = road.corridors.get_mut(fixture::CORRIDOR).unwrap();
    corridor.lanes = lanes;
    let changes = changes.iter().copied();
    corridor.lane_changes = changes
        .map(|(at, lanes, side)| (at, LaneChange { lanes, side }))
        .collect();
    let gantries = (1..=10).map(|n| {
        let position_m = n * 500;
        let sign = |lane| (lane, DeviceId::new(format!("{position_m}-{lane}")));
        Gantry {
            position_m,
            lanes: (1..=corridor.lanes_at(position_m)).map(sign).collect(),
            ..Gantry::default()
        }
    });
    corridor.gantries = gantries.collect();
    road
}

fn propose(road: RoadModel, position_m: u32, blocked: &[u8], changes: Changes) -> Proposal {
    let state = PlanState {
        road,
        ..PlanState::default()
    };
    let incident = Incident {
        id: "i1".into(),
        kind: IncidentKind::Breakdown,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: blocked.iter().copied().collect(),
    };
    step(state, PlanEvent::Changed(incident, changes))
        .1
        .remove(0)
}

fn shows(plan: &Proposal, at: u32) -> Vec<Value> {
    let signs = (1..=9).map_while(|lane| plan.devices.get(format!("{at}-{lane}").as_str()));
    signs
        .map(|sign| sign.value.value.clone().unwrap())
        .collect()
}

/// Two lanes on from 2,000: lane 1 has ended there, and its traffic is in what was lane 2.
#[test]
fn a_lane_that_ended_is_closed_with_the_one_beside_it() {
    let road = road(3, &[(2_000, 2, Side::Left)]);
    let plan = propose(road.clone(), 2_100, &[1], Changes::default());
    // At 2,000 there are two lanes already.
    assert_eq!(shows(&plan, 2_000), [X, kmh(40)]);
    assert_eq!(shows(&plan, 1_500), [RIGHT, RIGHT, kmh(60)]);
    assert_eq!(shows(&plan, 1_000), [kmh(80), kmh(80), kmh(80)]);
    assert_eq!(plan.warnings, []);

    let plan = propose(road, 2_100, &[2], Changes::default());
    assert_eq!(shows(&plan, 2_000), [kmh(40), X]);
    assert_eq!(shows(&plan, 1_500), [kmh(60), kmh(60), LEFT]);
}

/// Three lanes on from 2,000: the new one is on the left, so what was lane 1 is lane 2.
#[test]
fn a_lane_keeps_its_place_when_one_begins_beside_it() {
    let road = road(2, &[(1_900, 3, Side::Left)]);
    let plan = propose(road.clone(), 2_100, &[3], Changes::default());
    assert_eq!(shows(&plan, 2_000), [kmh(40), kmh(40), X]);
    assert_eq!(shows(&plan, 1_500), [kmh(60), LEFT]);

    // Nobody can be in lane 1 before it begins, except from a ramp, which has no sign.
    let plan = propose(road.clone(), 2_100, &[1], Changes::default());
    assert_eq!(shows(&plan, 2_000), [X, kmh(40), kmh(40)]);
    assert_eq!(shows(&plan, 1_500), [kmh(60), kmh(60)]);
    let corridor = fixture::CORRIDOR.into();
    assert_eq!(plan.warnings, [Warning::NoMergeArrow { corridor, lane: 1 }]);
}

/// Lane 1 is open, but before it begins nobody can get there. Crosses over both lanes would close the road.
#[test]
fn no_cross_closes_a_road_that_has_an_open_lane() {
    let road = road(2, &[(2_050, 3, Side::Left)]);
    let plan = propose(road.clone(), 2_100, &[2, 3], Changes::default());
    assert_eq!(shows(&plan, 2_000), [kmh(40), kmh(40)]);
    assert_eq!(shows(&plan, 1_500), [kmh(60), kmh(60)]);
    let open = |lane| Warning::LaneNotClosed {
        corridor: fixture::CORRIDOR.into(),
        lane,
    };
    assert_eq!(plan.warnings, [open(2), open(3)]);
    // If all are blocked, it is closed.
    let plan = propose(road, 2_100, &[1, 2, 3], Changes::default());
    assert_eq!(shows(&plan, 2_000), [X, X]);
}

/// What an operator changes is looked at in the same way.
#[test]
fn a_cross_by_hand_needs_an_arrow_in_the_lane_that_leads_there() {
    let road = road(2, &[(1_900, 3, Side::Left)]);
    let by_hand = |signs: &[(&str, Value)]| Changes {
        signs: signs
            .iter()
            .map(|(id, value)| ((*id).into(), Some(value.clone().into())))
            .collect(),
        ..Changes::default()
    };
    let changes = by_hand(&[("2000-2", X), ("1500-1", RIGHT)]);
    let plan = propose(road.clone(), 2_100, &[], changes);
    assert_eq!(plan.warnings, []);
    let plan = propose(road, 2_100, &[], by_hand(&[("2000-2", X)]));
    let corridor = fixture::CORRIDOR.into();
    assert_eq!(plan.warnings, [Warning::NoMergeArrow { corridor, lane: 2 }]);
}

fn side() -> impl Strategy<Value = Side> {
    prop_oneof![Just(Side::Left), Just(Side::Right)]
}

proptest! {
    /// Whatever the lanes do: no driver who keeps to a lane meets a drop of more than one step, a road with an open lane
    /// is not closed, and the same events give the same bytes.
    #[test]
    fn inv_13_inv_30_steps_follow_the_lanes(
        lanes in 1..=4_u8,
        changes in prop::collection::btree_map(0..5_000_u32, (1..=4_u8, side()), 0..4),
        position_m in 500..5_500_u32,
        blocked in prop::collection::btree_set(1..=4_u8, 0..4),
    ) {
        let changes: Vec<_> = changes.into_iter().map(|(at, (lanes, side))| (at, lanes, side)).collect();
        let road = road(lanes, &changes);
        let corridor = &road.corridors[fixture::CORRIDOR];
        let there = corridor.lanes_at(position_m);
        let blocked: Vec<_> = blocked.into_iter().filter(|lane| *lane <= there).collect();
        let plan = propose(road.clone(), position_m, &blocked, Changes::default());
        let again = propose(road.clone(), position_m, &blocked, Changes::default());
        prop_assert_eq!(plan.to_string().into_bytes(), again.to_string().into_bytes());

        for (from_m, lane) in corridor.ways() {
            let mut before = None;
            for gantry in &corridor.gantries {
                let lane = corridor.lane_at(lane, from_m, gantry.position_m);
                prop_assert!((1..=corridor.lanes_at(gantry.position_m)).contains(&lane));
                let shown = plan.devices.get(&gantry.lanes[&lane]).and_then(|p| p.value.value.clone());
                let shown = match shown {
                    Some(Value::SpeedKmh(kmh)) => Some(kmh),
                    Some(_) => None,
                    None => Some(100),
                };
                if let (Some(before), Some(shown)) = (before, shown) {
                    prop_assert!(before <= shown + 20, "{before} then {shown} at {}", gantry.position_m);
                }
                before = shown;
            }
        }
        let all_blocked = blocked.len() == usize::from(there);
        for gantry in corridor.gantries.iter().filter(|_| !all_blocked) {
            let crosses = shows(&plan, gantry.position_m).into_iter().filter(|value| *value == X).count();
            prop_assert!(crosses < gantry.lanes.len());
        }
        // Every sign that closes a lane or empties it is over one that leads to a blocked lane.
        let lead = |at| corridor.lanes_into(at, &blocked.iter().copied().collect(), position_m);
        let signs: BTreeMap<_, _> = corridor.gantries.iter().flat_map(|g| {
            g.lanes.iter().map(|(lane, sign)| (sign.clone(), (g.position_m, *lane)))
        }).collect();
        for (sign, proposed) in &plan.devices {
            if let Some((at, lane)) = signs.get(sign)
                && matches!(proposed.value.value, Some(Value::Lane(_)))
            {
                prop_assert!(lead(*at).contains(lane), "{sign}");
            }
        }
    }
}
