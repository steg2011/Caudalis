use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use caudalis_proto::plugin::{LaneMeasurement, Measured};
use caudalis_proto::{DeviceId, ROUND_MS};
use tracing::debug;

use crate::{Detectors, Reading};

/// A longer cycle than this is a mistake.
const LONGEST_CYCLE_MS: u32 = 60_000;
/// A lane must have been measured for so much of a round, or the round has too large a hole.
const ENOUGH_MS: u64 = ROUND_MS / 2;

/// The detectors of one station.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StationConfig {
    /// The driver that reads them.
    pub driver: String,
    /// How many lanes it measures, from 1 on the left.
    pub lanes: u32,
}

/// What one lane has measured since it was last read.
#[derive(Clone, Copy, Debug, Default)]
struct Lane {
    vehicles: u64,
    /// The speeds of all of them together.
    speeds: u64,
    /// The occupancy of each cycle, times its length.
    covered: u64,
    ms: u64,
    /// The detector has failed meanwhile.
    failed: bool,
}

impl Lane {
    fn add(&mut self, one: &LaneMeasurement) {
        let (vehicles, cycle) = (u64::from(one.vehicles), u64::from(one.cycle_ms));
        self.failed |= !one.healthy;
        self.vehicles = self.vehicles.saturating_add(vehicles);
        let speeds = vehicles.saturating_mul(one.speed_kmh.into());
        self.speeds = self.speeds.saturating_add(speeds);
        let covered = cycle.saturating_mul(one.occupancy_permille.min(1_000).into());
        self.covered = self.covered.saturating_add(covered);
        self.ms = self.ms.saturating_add(cycle);
    }

    fn whole(&self) -> bool {
        !self.failed && self.ms >= ENOUGH_MS
    }
}

#[derive(Debug, Default)]
struct Station {
    driver: String,
    /// The first is lane 1.
    lanes: Vec<Lane>,
}

/// Sums what drivers have counted in each lane until the agent reads the station (spec 045). Clones share it.
#[derive(Clone, Debug)]
pub struct Loops(Arc<Mutex<BTreeMap<DeviceId, Station>>>);

impl Loops {
    /// Nothing has been measured yet.
    pub fn new(stations: &BTreeMap<DeviceId, StationConfig>) -> Self {
        let stations = stations.iter().map(|(id, config)| {
            let lanes = usize::try_from(config.lanes).unwrap_or(0);
            let station = Station {
                driver: config.driver.clone(),
                lanes: vec![Lane::default(); lanes],
            };
            (id.clone(), station)
        });
        Self(Arc::new(Mutex::new(stations.collect())))
    }

    fn stations(&self) -> MutexGuard<'_, BTreeMap<DeviceId, Station>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes what a driver has counted. It speaks only for its own stations.
    pub fn on_measured(&self, driver: &str, measured: &Measured) {
        let mut stations = self.stations();
        for one in &measured.lanes {
            let station = stations.get_mut(one.station_id.as_str());
            let station = station.filter(|station| station.driver == driver);
            let at = usize::try_from(one.lane)
                .ok()
                .and_then(|lane| lane.checked_sub(1));
            let lane = station
                .zip(at)
                .and_then(|(station, at)| station.lanes.get_mut(at));
            match lane {
                Some(lane) if (1..=LONGEST_CYCLE_MS).contains(&one.cycle_ms) => lane.add(one),
                _ => debug!(driver, ?one, "a measurement of nothing that is here"),
            }
        }
    }
}

impl Detectors for Loops {
    fn read(&mut self, station: &DeviceId) -> Option<Reading> {
        let mut stations = self.stations();
        let lanes = &mut stations.get_mut(station)?.lanes;
        let all = lanes.iter().all(Lane::whole) && !lanes.is_empty();
        let count = u64::try_from(lanes.len()).ok()?;
        let mut sum = Lane::default();
        let mut covered = 0;
        for lane in lanes {
            sum.vehicles = sum.vehicles.saturating_add(lane.vehicles);
            sum.speeds = sum.speeds.saturating_add(lane.speeds);
            covered += lane.covered.checked_div(lane.ms).unwrap_or(0);
            *lane = Lane::default();
        }
        // The sum of some lanes would look like light traffic.
        let number = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
        all.then(|| Reading {
            vehicles: number(sum.vehicles),
            speed_kmh: number(sum.speeds.checked_div(sum.vehicles).unwrap_or(0)),
            occupancy_permille: number(covered / count),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn lane(
        station: &str,
        lane: u32,
        vehicles: u32,
        speed: u32,
        occupancy: u32,
    ) -> LaneMeasurement {
        LaneMeasurement {
            station_id: station.to_owned(),
            lane,
            cycle_ms: 5_000,
            vehicles,
            speed_kmh: speed,
            occupancy_permille: occupancy,
            healthy: true,
        }
    }

    fn loops() -> Loops {
        let config = StationConfig {
            driver: "loops".to_owned(),
            lanes: 2,
        };
        Loops::new(&[("d1".into(), config)].into())
    }

    fn say(loops: &Loops, driver: &str, lanes: Vec<LaneMeasurement>) {
        loops.on_measured(driver, &Measured { lanes });
    }

    #[test]
    fn sums_the_lanes_of_a_station() {
        let mut loops = loops();
        let d1 = "d1".into();
        assert_eq!(loops.read(&d1), None);
        say(
            &loops,
            "loops",
            vec![lane("d1", 1, 3, 100, 100), lane("d1", 2, 1, 60, 300)],
        );
        say(
            &loops,
            "loops",
            vec![lane("d1", 1, 0, 0, 0), lane("d1", 2, 0, 0, 100)],
        );
        // Of another driver, a lane that is not there, a station that is not there, and no cycle at all.
        say(&loops, "other", vec![lane("d1", 1, 9, 9, 9)]);
        let endless = LaneMeasurement {
            cycle_ms: u32::MAX,
            ..lane("d1", 1, 9, 9, 9)
        };
        let odd = vec![
            lane("d1", 0, 9, 9, 9),
            lane("d1", 3, 9, 9, 9),
            lane("d2", 1, 9, 9, 9),
            endless,
        ];
        say(&loops, "loops", odd);
        let expected = Reading {
            vehicles: 4,
            speed_kmh: 90,
            occupancy_permille: (50 + 200) / 2,
        };
        assert_eq!(loops.read(&d1), Some(expected));
        // Each vehicle counts once.
        assert_eq!(loops.read(&d1), None);
        assert_eq!(loops.read(&"d2".into()), None);
    }

    /// AC7.
    #[test]
    fn a_station_without_one_lane_measures_nothing() {
        let mut loops = loops();
        let d1 = "d1".into();
        say(&loops, "loops", vec![lane("d1", 1, 3, 100, 100)]);
        assert_eq!(loops.read(&d1), None);
        let failed = LaneMeasurement {
            healthy: false,
            ..lane("d1", 2, 0, 0, 0)
        };
        say(&loops, "loops", vec![lane("d1", 1, 3, 100, 100), failed]);
        say(
            &loops,
            "loops",
            vec![lane("d1", 1, 3, 100, 100), lane("d1", 2, 3, 100, 100)],
        );
        assert_eq!(loops.read(&d1), None);
        // The next round is whole again.
        say(
            &loops,
            "loops",
            vec![lane("d1", 1, 0, 0, 0), lane("d1", 2, 0, 0, 0)],
        );
        assert_eq!(loops.read(&d1), Some(Reading::default()));
    }
}
