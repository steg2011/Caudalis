//! Queue protection: INV-13 and INV-30 (spec 006).
#![allow(clippy::unwrap_used)]
// The golden file is read and rewritten here. The crate itself does no I/O.
#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use caudalis_control::{Corridor, Gantry, SpeedRules, behaviour, fixture, speed_step};
use caudalis_proto::control::{SpeedLimit, SpeedState};
use caudalis_proto::field::Measurement;
use caudalis_proto::{DeviceId, Message};
use proptest::prelude::*;

fn corridor() -> Corridor {
    fixture::road().corridors.remove(fixture::CORRIDOR).unwrap()
}

fn measured(station: &str, round: u64, speed_kmh: u32) -> Measurement {
    Measurement {
        station_id: station.into(),
        round,
        vehicles: 40,
        speed_kmh,
        occupancy_permille: 100,
    }
}

/// Runs one station through these speeds, one per round, and returns whether it was a queue
/// after each. No speed is a round without a measurement.
fn queue_after(speeds: &[Option<u32>]) -> Vec<bool> {
    let mut state = SpeedState::default();
    let mut queue = Vec::new();
    for (round, speed) in (100..).zip(speeds) {
        let measurements = speed.map(|speed| measured("d5", round, speed));
        let measurements: Vec<_> = measurements.into_iter().collect();
        let rules = SpeedRules::default();
        (state, _) = speed_step(&rules, &corridor(), &state, round, &measurements);
        let station = state.stations.iter().find(|s| s.station_id == "d5");
        queue.push(station.unwrap().queue);
    }
    queue
}

#[test]
fn a_queue_takes_two_slow_rounds_and_ends_after_three_fast_ones() {
    let (slow, fast, between) = (Some(30), Some(95), Some(60));
    assert_eq!(queue_after(&[slow, slow]), [false, true]);
    assert_eq!(queue_after(&[slow, fast, slow]), [false; 3]);
    assert_eq!(queue_after(&[slow, between, slow]), [false; 3]);
    let ends = [slow, slow, fast, fast, slow, fast, fast, fast];
    let expected = [false, true, true, true, true, true, true, false];
    assert_eq!(queue_after(&ends), expected);
}

#[test]
fn a_lost_measurement_changes_nothing_at_once() {
    let (slow, fast) = (Some(30), Some(95));
    assert_eq!(queue_after(&[slow, None, slow]), [false, false, true]);
    let ends = [slow, slow, fast, fast, None, fast];
    assert_eq!(queue_after(&ends), [false, true, true, true, true, false]);
    // A detector that stays silent does not hold the limit for good.
    let mut silent = vec![slow, slow];
    silent.extend([None; 12]);
    let queue = queue_after(&silent);
    assert!(queue[1..13].iter().all(|queue| *queue));
    assert!(!queue[13]);
}

#[test]
fn rounds_that_were_skipped_count_as_lost() {
    let rules = SpeedRules::default();
    let run = |rounds: &[u64], last: u64| {
        let mut state = SpeedState::default();
        for round in rounds {
            let measurements = [measured("d5", *round, 30)];
            (state, _) = speed_step(&rules, &corridor(), &state, *round, &measurements);
        }
        speed_step(&rules, &corridor(), &state, last, &[]).1
    };
    assert_ne!(run(&[100, 101], 112), []);
    assert_eq!(run(&[100, 101], 113), []);
    assert_eq!(run(&[100, 101], u64::MAX), []);
}

#[test]
fn standing_traffic_is_a_queue_and_an_empty_road_is_not() {
    let rules = SpeedRules::default();
    let run = |occupancy_permille| {
        let mut state = SpeedState::default();
        for round in 1..=2 {
            let measurements = [Measurement {
                station_id: "d5".into(),
                round,
                occupancy_permille,
                ..Measurement::default()
            }];
            (state, _) = speed_step(&rules, &corridor(), &state, round, &measurements);
        }
        state.stations.iter().any(|s| s.queue)
    };
    assert!(run(1_000));
    assert!(!run(0));
}

#[test]
fn a_round_counts_once() {
    let rules = SpeedRules::default();
    let first = [measured("d5", 7, 30), measured("d5", 7, 90)];
    let (state, _) = speed_step(&rules, &corridor(), &SpeedState::default(), 7, &first);
    let again = speed_step(&rules, &corridor(), &state, 7, &first);
    assert_eq!(again, (state.clone(), vec![]));
    let late = speed_step(&rules, &corridor(), &state, 6, &[measured("d5", 6, 30)]);
    assert_eq!(late, (state.clone(), vec![]));
    // A measurement of another round is not taken for one of this.
    let wrong = [measured("d5", 7, 30)];
    let (_, limits) = speed_step(&rules, &corridor(), &state, 8, &wrong);
    assert_eq!(limits, []);
}

/// A queue grows against the direction of travel from station 8 to station 6, and dissolves.
#[test]
fn inv_30_golden_queue() {
    let slow = |round: u64, station: u32| match round {
        2..=4 => station == 8,
        5..=9 => (6..=8).contains(&station),
        _ => false,
    };
    let mut state = SpeedState::default();
    let mut text = String::new();
    for round in 0..16u64 {
        let speed = |n| if slow(round, n) { 25 } else { 98 };
        let measurements: Vec<_> = (1..=10)
            .map(|n| measured(&format!("d{n}"), 1_000 + round, speed(n)))
            .collect();
        let rules = SpeedRules::default();
        let limits;
        (state, limits) = speed_step(&rules, &corridor(), &state, 1_000 + round, &measurements);
        let limits: Vec<_> = limits
            .iter()
            .map(|l| format!("{}={}", l.device_id, l.kmh))
            .collect();
        writeln!(text, "{round:>2}: {}", limits.join(" ")).unwrap();
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/queue.txt");
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&path, &text).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(text, expected, "{} is out of date", path.display());
}

prop_compose! {
    /// Any corridor, sensible or not.
    fn any_corridor()(
        signs in prop::collection::vec((0..5_000u32, any::<bool>()), 0..12),
        stations in prop::collection::vec(0..5_000u32, 0..8),
        normal_kmh in 40..=130u32,
        max_step_kmh in 5..=40u32,
        limits in prop::collection::btree_map(0..5_000u32, 40..=130u32, 0..4),
        max_distance_m in prop::option::of(0..3_000u32),
    ) -> Corridor {
        let gantry = |(n, (position_m, sign)): (usize, (u32, bool))| Gantry {
            position_m,
            speed: sign.then(|| DeviceId::new(format!("s{n}"))).into_iter().collect(),
            ..Gantry::default()
        };
        let station = |(n, at)| (DeviceId::new(format!("d{n}")), at);
        Corridor {
            normal_kmh,
            limits,
            max_distance_m,
            max_step_kmh,
            lanes: 3,
            joins: None,
            lane_changes: BTreeMap::new(),
            exits: [].into(),
            static_signs: Vec::new(),
            gantries: signs.into_iter().enumerate().map(gantry).collect(),
            stations: stations.into_iter().enumerate().map(station).collect(),
        }
    }
}

prop_compose! {
    fn any_measurement()(
        station in 0..9u32,
        round in 0..40u64,
        vehicles in 0..3u32,
        speed_kmh in 0..140u32,
        occupancy_permille in 0..1_000u32,
    ) -> Measurement {
        let station_id = format!("d{station}");
        Measurement { station_id, round, vehicles, speed_kmh, occupancy_permille }
    }
}

type Step = (SpeedState, Vec<SpeedLimit>);

fn run(corridor: &Corridor, measurements: &[Measurement]) -> Vec<Step> {
    let mut state = SpeedState::default();
    let rounds: std::collections::BTreeSet<_> = measurements.iter().map(|m| m.round).collect();
    let step = |round| {
        let step = speed_step(
            &SpeedRules::default(),
            corridor,
            &state,
            round,
            measurements,
        );
        state = step.0.clone();
        step
    };
    rounds.into_iter().map(step).collect()
}

fn encode(steps: &[Step]) -> Vec<Vec<u8>> {
    let limits = |limits: &[SpeedLimit]| limits.iter().flat_map(Message::encode_to_vec).collect();
    let step = |(state, l): &Step| [state.encode_to_vec(), limits(l)].concat();
    steps.iter().map(step).collect()
}

proptest! {
    #[test]
    fn inv_30_same_rounds_same_bytes(
        corridor in any_corridor(),
        measurements in prop::collection::vec(any_measurement(), 0..200),
    ) {
        let first = run(&corridor, &measurements);
        prop_assert_eq!(encode(&first), encode(&run(&corridor, &measurements)));
        // Nor does it matter in which order the stations and signs are given.
        let mut shuffled = corridor.clone();
        shuffled.gantries.reverse();
        let mut others = measurements.clone();
        // Stable: the first of two for the same station stays the first.
        others.sort_by(|a, b| b.station_id.cmp(&a.station_id));
        prop_assert_eq!(encode(&first), encode(&run(&shuffled, &others)));
    }

    #[test]
    fn inv_13_limits_never_drop_by_more_than_the_step(
        corridor in any_corridor(),
        measurements in prop::collection::vec(any_measurement(), 0..200),
    ) {
        let mut signs: Vec<_> = corridor.gantries.iter()
            .filter_map(|g| Some((g.position_m, g.speed.first()?.clone())))
            .collect();
        signs.sort();
        for (state, limits) in run(&corridor, &measurements) {
            let limits: BTreeMap<_, _> = limits.iter()
                .map(|l| (l.device_id.as_str(), l.kmh))
                .collect();
            let shown = |(at, sign): &(u32, DeviceId)| {
                limits.get(sign.as_str()).copied().unwrap_or(corridor.normal_at(*at))
            };
            for sign in &signs {
                prop_assert!(shown(sign) <= corridor.normal_at(sign.0));
            }
            for pair in signs.windows(2) {
                let (before, after) = (shown(&pair[0]), shown(&pair[1]));
                // Too steep already, without any queue: that is not made worse (spec 031, A2).
                let normal = |sign: &(u32, DeviceId)| corridor.normal_at(sign.0);
                let idle = after == normal(&pair[1])
                    && normal(&pair[0]) > after + corridor.max_step_kmh;
                prop_assert!(idle || after + corridor.max_step_kmh >= before);
            }
            // And every queue is protected.
            for queue in state.stations.iter().filter(|s| s.queue) {
                let at = corridor.stations[queue.station_id.as_str()];
                let near = |sign: &&(u32, DeviceId)| corridor.max_distance_m.is_none_or(|m| at - sign.0 <= m);
                if let Some(sign) = signs.iter().rfind(|(p, _)| *p <= at).filter(near) {
                    prop_assert!(shown(sign) <= SpeedRules::default().limit_kmh);
                }
            }
        }
    }
}

/// Two releases that act differently must differ in this number, and it must stay the same
/// from release to release. If this fails because the algorithm was changed on purpose, the
/// new release cannot pass the gate of ADR 0011.
#[test]
fn inv_30_the_behaviour_is_that_of_the_last_release() {
    let rules = SpeedRules::default();
    assert_eq!(behaviour(&rules), 11_312_045_901_166_246_921);
    let changes: [fn(&mut SpeedRules); 14] = [
        |r| r.slow_kmh += 1,
        |r| r.slow_kmh -= 1,
        |r| r.clear_kmh += 1,
        |r| r.clear_kmh -= 1,
        |r| r.standing_permille += 10,
        |r| r.standing_permille -= 10,
        |r| r.rounds_to_set += 1,
        |r| r.rounds_to_set -= 1,
        |r| r.rounds_to_clear += 1,
        |r| r.rounds_to_clear -= 1,
        |r| r.rounds_to_forget += 1,
        |r| r.rounds_to_forget -= 1,
        |r| r.limit_kmh += 10,
        |r| r.limit_kmh -= 10,
    ];
    for (n, change) in changes.iter().enumerate() {
        let mut other = rules.clone();
        change(&mut other);
        assert_ne!(behaviour(&other), behaviour(&rules), "change {n}");
    }
}
