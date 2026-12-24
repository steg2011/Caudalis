//! Plan computation: INV-13, INV-17, INV-20 and INV-30.
#![allow(clippy::unwrap_used)]
// The golden files are read and rewritten here. The crate itself does no I/O.
#![allow(clippy::disallowed_methods)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use caudalis_control::{
    Conflict, Incident, IncidentKind, PlanEvent, PlanState, PlanValues, Proposal, fixture, step,
};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use proptest::prelude::*;

fn incident(kind: IncidentKind, position_m: u32, blocked_lanes: &[u8]) -> Incident {
    Incident {
        id: "i1".into(),
        kind,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: blocked_lanes.iter().copied().collect(),
    }
}

/// Feeds events to a planner that knows only the fixture road. Returns every proposal.
fn replay(events: impl IntoIterator<Item = PlanEvent>) -> Vec<Proposal> {
    let mut state = PlanState {
        road: fixture::road(),
        ..PlanState::default()
    };
    let mut proposals = Vec::new();
    for event in events {
        let (next, more) = step(state, event);
        state = next;
        proposals.extend(more);
    }
    proposals
}

fn values(proposal: &Proposal) -> PlanValues {
    let devices = proposal.devices.iter();
    devices.map(|(d, p)| (d.clone(), p.value.clone())).collect()
}

fn unavailable(devices: &[&str]) -> PlanEvent {
    PlanEvent::Unavailable(devices.iter().map(DeviceId::new).collect())
}

/// The proposal for `second` while the plan for `first` is in force.
fn overlapping(first: Incident, second: Incident) -> Proposal {
    let first = replay([PlanEvent::Incident(first)]).remove(0);
    let active = BTreeMap::from([("p1".into(), values(&first))]);
    replay([PlanEvent::Active(active), PlanEvent::Incident(second)]).remove(0)
}

/// Compares with the file in `tests/golden`. Set UPDATE_GOLDEN=1 to rewrite the files, and
/// read the difference before committing it.
fn golden(name: &str, proposal: &Proposal) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.txt"));
    let actual = proposal.to_string();
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(actual, expected, "{} is out of date", path.display());
}

#[test]
fn inv_17_golden_right_lane_blocked() {
    use IncidentKind::Accident;
    let proposal = replay([PlanEvent::Incident(incident(Accident, 4_200, &[3]))]).remove(0);
    golden("right-lane-blocked", &proposal);
}

/// ADR 0007: the taper shifts around a sign that does not work, and so do the lane signs and
/// the message signs.
#[test]
fn inv_17_golden_dark_signs() {
    use IncidentKind::Accident;
    let events = [
        unavailable(&["s7", "l8-3", "m8", "s1"]),
        PlanEvent::Incident(incident(Accident, 4_200, &[3])),
    ];
    golden("dark-signs", &replay(events).remove(0));
}

#[test]
fn inv_17_golden_all_lanes_blocked_near_the_start() {
    use IncidentKind::Accident;
    let event = PlanEvent::Incident(incident(Accident, 1_000, &[1, 2, 3]));
    golden(
        "all-lanes-blocked-near-the-start",
        &replay([event]).remove(0),
    );
}

#[test]
fn inv_17_golden_middle_lane_blocked() {
    use IncidentKind::Breakdown;
    let event = PlanEvent::Incident(incident(Breakdown, 2_700, &[2]));
    golden("middle-lane-blocked", &replay([event]).remove(0));
}

/// Lane 1 merges right and lane 2 merges left at the same gantry.
#[test]
fn inv_20_golden_opposing_arrows() {
    use IncidentKind::{Accident, Breakdown};
    let first = incident(Accident, 4_200, &[1]);
    let proposal = overlapping(first, incident(Breakdown, 4_300, &[2]));
    assert!(matches!(
        proposal.conflicts.as_slice(),
        [Conflict::OpposingArrows(_)]
    ));
    golden("opposing-arrows", &proposal);
}

/// The new plan sends lane 3 into lane 2 at the gantry where lane 2 is closed already.
#[test]
fn inv_20_golden_arrow_into_closed_lane() {
    use IncidentKind::{Accident, Breakdown};
    let first = incident(Breakdown, 3_600, &[2]);
    let proposal = overlapping(first, incident(Accident, 4_200, &[3]));
    assert!(matches!(
        proposal.conflicts.as_slice(),
        [Conflict::ArrowIntoClosedLane(_)]
    ));
    golden("arrow-into-closed-lane", &proposal);
}

/// The same, with the closed lane in the new plan and the arrow in the old one.
#[test]
fn inv_20_the_older_plan_may_hold_the_arrow() {
    use IncidentKind::{Accident, Breakdown};
    let first = incident(Accident, 4_200, &[3]);
    let proposal = overlapping(first, incident(Breakdown, 3_600, &[2]));
    let conflict = proposal.conflicts.first().map(Conflict::to_string);
    let expected = "arrow into closed lane: l7-2 and l7-3 of plan p1";
    assert_eq!(conflict.as_deref(), Some(expected));
    // Far enough apart, nothing clashes.
    let first = incident(Accident, 4_900, &[3]);
    let proposal = overlapping(first, incident(Breakdown, 2_100, &[2]));
    assert_eq!(proposal.conflicts, []);
}

#[test]
fn an_unknown_corridor_gives_an_empty_proposal() {
    let mut elsewhere = incident(IncidentKind::Accident, 4_200, &[3]);
    elsewhere.corridor = "south".into();
    let proposal = replay([PlanEvent::Incident(elsewhere)]).remove(0);
    assert!(proposal.devices.is_empty());
}

fn any_incident() -> impl Strategy<Value = Incident> {
    let kind = prop_oneof![
        Just(IncidentKind::Accident),
        Just(IncidentKind::Breakdown),
        Just(IncidentKind::Roadworks),
        Just(IncidentKind::Queue),
    ];
    (
        kind,
        0..6_000u32,
        prop::collection::btree_set(1..=3u8, 0..=3),
    )
        .prop_map(|(kind, position, lanes)| {
            incident(kind, position, &lanes.into_iter().collect::<Vec<_>>())
        })
}

fn any_devices() -> impl Strategy<Value = BTreeSet<DeviceId>> {
    let all: Vec<DeviceId> = fixture::road().corridors[fixture::CORRIDOR]
        .gantries
        .iter()
        .flat_map(|g| g.speed.iter().chain(g.lanes.values()).chain(&g.message))
        .cloned()
        .collect();
    let most = all.len() / 2;
    prop::sample::subsequence(all, 0..most).prop_map(|d| d.into_iter().collect())
}

fn any_event() -> impl Strategy<Value = PlanEvent> {
    prop_oneof![
        3 => any_incident().prop_map(PlanEvent::Incident),
        1 => any_devices().prop_map(PlanEvent::Unavailable),
        1 => any_incident().prop_map(|incident| {
            let plan = replay([PlanEvent::Incident(incident)]).remove(0);
            PlanEvent::Active(BTreeMap::from([("p9".into(), values(&plan))]))
        }),
        1 => (1..9u64).prop_map(|version| {
            let mut road = fixture::road();
            road.version = version;
            road.corridors.get_mut(fixture::CORRIDOR).unwrap().max_step_kmh = 10 * version as u32;
            PlanEvent::Road(road)
        }),
    ]
}

proptest! {
    /// INV-17 and INV-30.
    #[test]
    fn inv_17_30_two_replays_are_identical(events in prop::collection::vec(any_event(), 0..12)) {
        let text = |events: Vec<PlanEvent>| {
            let proposals = replay(events);
            (proposals.iter().map(Proposal::to_string).collect::<String>(), format!("{proposals:?}"))
        };
        prop_assert_eq!(text(events.clone()), text(events));
    }

    /// INV-13: on the signs that work, any number of plans together never drop the limit by
    /// more than one step.
    #[test]
    fn inv_13_no_drop_beyond_the_maximum_step(
        incidents in prop::collection::vec(any_incident(), 0..5),
        broken in any_devices(),
    ) {
        let corridor = &fixture::road().corridors[fixture::CORRIDOR];
        let events = incidents.into_iter().map(PlanEvent::Incident);
        let plans = replay([PlanEvent::Unavailable(broken.clone())].into_iter().chain(events));
        for plan in &plans {
            prop_assert!(plan.devices.keys().all(|d| !broken.contains(d)));
        }
        let limits: Vec<u32> = corridor.gantries.iter()
            .filter_map(|g| g.speed.as_ref())
            .filter(|sign| !broken.contains(*sign))
            .map(|sign| {
                let claims = plans.iter().filter_map(|p| p.devices.get(sign));
                let speeds = claims.filter_map(|p| match p.value.value {
                    Some(Value::SpeedKmh(kmh)) => Some(kmh),
                    _ => None,
                });
                speeds.min().unwrap_or(corridor.normal_kmh)
            })
            .collect();
        for pair in limits.windows(2) {
            prop_assert!(pair[0] <= pair[1] + corridor.max_step_kmh, "{limits:?}");
        }
    }
}
