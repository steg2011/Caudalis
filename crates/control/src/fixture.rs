//! A small made-up road, for tests and the simulator.

use std::collections::BTreeMap;

use caudalis_proto::DeviceId;

use crate::{Corridor, DEFAULT_MAX_STEP_KMH, Gantry, RoadModel};

/// The only corridor of [`road`].
pub const CORRIDOR: &str = "north";

/// One corridor of three lanes with ten gantries, 500 m apart from position 500.
///
/// Gantry `n` has speed sign `sn` and lane signs `ln-1` to `ln-3`. Gantries 2, 5 and 8 also
/// have message sign `mn`. Detector station `dn` is 250 m after gantry `n`.
pub fn road() -> RoadModel {
    let gantry = |n: u32| Gantry {
        position_m: n * 500,
        speed: vec![DeviceId::new(format!("s{n}"))],
        lanes: (1..=3)
            .map(|lane| (lane, DeviceId::new(format!("l{n}-{lane}"))))
            .collect(),
        message: (n % 3 == 2).then(|| DeviceId::new(format!("m{n}"))),
        ..Gantry::default()
    };
    let corridor = Corridor {
        normal_kmh: 100,
        max_step_kmh: DEFAULT_MAX_STEP_KMH,
        lanes: 3,
        limits: BTreeMap::new(),
        max_distance_m: None,
        joins: None,
        lane_changes: BTreeMap::new(),
        exits: BTreeMap::new(),
        static_signs: Vec::new(),
        gantries: (1..=10).map(gantry).collect(),
        stations: (1..=10)
            .map(|n| (DeviceId::new(format!("d{n}")), n * 500 + 250))
            .collect(),
    };
    RoadModel {
        version: 1,
        corridors: BTreeMap::from([(CORRIDOR.into(), corridor)]),
        canary: None,
    }
}
