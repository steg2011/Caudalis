use std::collections::BTreeMap;

use caudalis_proto::control::SpeedState;
use caudalis_proto::field::Measurement;
use caudalis_proto::{FNV_OFFSET, fnv};

use crate::{Corridor, DEFAULT_MAX_STEP_KMH, Gantry, SpeedRules, speed_step};

/// The speeds and occupancies tried: everything that a threshold could be.
const SPEEDS: std::ops::RangeInclusive<u32> = 0..=160;
const OCCUPANCIES: std::ops::RangeInclusive<u32> = 0..=100;
/// How long each lasts, in rounds. Longer than any rule waits.
const ROUNDS: u64 = 15;

/// A number for what queue protection does, made from the limits it sets on a small road
/// that does not exist, for a fixed course of traffic. It depends on the rules and the code,
/// so two releases that would act differently on the road have different numbers, even while
/// the traffic is free (spec 006, A8).
///
/// Nodes of different releases compare it. So neither the road nor the course may ever
/// change. Add a second number if the algorithm gets inputs that these do not have.
pub fn behaviour(rules: &SpeedRules) -> u64 {
    let gantry = |n: u32| Gantry {
        position_m: n * 500,
        speed: vec![format!("s{n}").as_str().into()],
        ..Gantry::default()
    };
    let corridor = Corridor {
        normal_kmh: 120,
        max_step_kmh: DEFAULT_MAX_STEP_KMH,
        lanes: 2,
        limits: BTreeMap::new(),
        max_distance_m: None,
        joins: None,
        exits: BTreeMap::new(),
        lane_changes: BTreeMap::new(),
        static_signs: Vec::new(),
        gantries: (1..=5).map(gantry).collect(),
        stations: BTreeMap::from([("d1".into(), 1_250), ("d2".into(), 2_600)]),
    };
    let mut state = SpeedState::default();
    let mut hash = FNV_OFFSET;
    let mut round = 0;
    let mut spend = |rounds: u64, measured: Option<(u32, u32, u32)>, at: &str| {
        for _ in 0..rounds {
            round += 1;
            let measured = measured.map(|(vehicles, speed_kmh, occupancy_permille)| Measurement {
                station_id: at.to_owned(),
                round,
                vehicles,
                speed_kmh,
                occupancy_permille,
            });
            let (after, limits) = speed_step(rules, &corridor, &state, round, measured.as_slice());
            state = after;
            hash = fnv(hash, &round.to_le_bytes());
            for limit in limits {
                hash = fnv(hash, limit.device_id.as_bytes());
                hash = fnv(hash, &limit.kmh.to_le_bytes());
            }
        }
    };
    let free = Some((30, 120, 50));
    let standing = Some((0, 0, 1_000));
    let speeds = SPEEDS.map(|speed| (30, speed, 100));
    let occupancies = OCCUPANCIES.map(|tenth| (0, 0, tenth * 10));
    for tried in speeds.chain(occupancies) {
        // From free traffic, then from a queue.
        for first in [free, standing] {
            spend(ROUNDS, first, "d2");
            spend(ROUNDS, Some(tried), "d2");
        }
    }
    // Interrupted, and without measurements for longer and longer.
    for rounds in 1..=2 * ROUNDS {
        for (first, second) in [(free, standing), (standing, free)] {
            spend(ROUNDS, first, "d1");
            spend(1, second, "d1");
            spend(rounds, None, "");
            spend(rounds, second, "d1");
        }
    }
    hash
}
