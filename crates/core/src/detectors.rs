use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::RoadModel;
use caudalis_proto::field::{Measurement, Telemetry};
use caudalis_proto::plugin::{Camera, Seen};
use caudalis_proto::{DeviceId, Uptime};

/// How long an integration may say nothing of its cameras. It tells of them once a second.
pub const CAMERAS_WITHIN: Duration = Duration::from_secs(5);
/// How long a station may be silent: two rounds were lost, and the third is late.
pub const STATION_WITHIN: Duration = Duration::from_secs(35);
/// The most that a node takes from one integration.
const CAMERAS: usize = 1_000;
/// More lanes than any road has.
const LANES: usize = 16;
/// The longest name, and the longest reason why nothing is known.
const NAME: usize = 100;
const REASON: usize = 200;
/// Traffic is congested at this speed or below, and free again at that one or above (spec 045, A9).
/// Where the usual limit is low, two thirds and five sixths of it are less.
const SLOW_KMH: u32 = 40;
const FREE_KMH: u32 = 60;
/// Nothing passes and the detector is covered for as much of the time: the traffic stands.
const STANDS_PERMILLE: u32 = 500;
/// For so many rounds.
const SLOW_ROUNDS: u32 = 2;

/// What one integration has said of its cameras.
#[derive(Clone, Debug, Default)]
pub struct CameraSource {
    /// When it last knew them, which is not so at the start.
    known_at: Option<Uptime>,
    heard_at: Uptime,
    cameras: BTreeMap<String, Camera>,
    failure: String,
}

impl CameraSource {
    /// Its cameras, if it still knows them.
    pub fn cameras(&self, now: Uptime) -> impl Iterator<Item = &Camera> {
        let known = self.knows(now);
        self.cameras.values().filter(move |_| known)
    }

    /// Its cameras as it last knew them.
    pub fn last_known(&self) -> impl Iterator<Item = &Camera> {
        self.cameras.values()
    }

    /// Whether it still knows them.
    pub fn knows(&self, now: Uptime) -> bool {
        self.known_at
            .is_some_and(|at| now.since(at) < CAMERAS_WITHIN)
    }

    /// Why it does not, for an operator to read.
    pub fn problem(&self, now: Uptime) -> String {
        if self.failure.is_empty() || now.since(self.heard_at) >= CAMERAS_WITHIN {
            return "The program that reads the cameras says nothing".to_owned();
        }
        self.failure.clone()
    }
}

/// A station of road loops, as it was last measured.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StationState {
    /// The last round.
    pub last: Measurement,
    /// When it came.
    pub heard_at: Uptime,
    /// For how many rounds the traffic has been slow.
    slow: u32,
    congested: bool,
}

impl StationState {
    /// The traffic is congested here.
    pub fn congested(&self) -> bool {
        self.congested
    }

    /// Nothing has come for too long.
    pub fn silent(&self, now: Uptime) -> bool {
        now.since(self.heard_at) >= STATION_WITHIN
    }

    fn take(&mut self, now: Uptime, measured: &Measurement, normal_kmh: u32) {
        // Both gateways may pass on the same one.
        if self.heard_at != Uptime::default() && measured.round <= self.last.round {
            return;
        }
        let passing = measured.vehicles > 0;
        let slow = match passing {
            true => measured.speed_kmh <= SLOW_KMH.min(normal_kmh * 2 / 3),
            false => measured.occupancy_permille >= STANDS_PERMILLE,
        };
        let free = !slow && (!passing || measured.speed_kmh >= FREE_KMH.min(normal_kmh * 5 / 6));
        self.slow = if slow { self.slow.saturating_add(1) } else { 0 };
        self.congested = !free && (self.congested || self.slow >= SLOW_ROUNDS);
        self.last = measured.clone();
        self.heard_at = now;
    }
}

/// What cameras see and road loops measure (spec 045). For operators only: nothing on the road follows from it.
#[derive(Clone, Debug, Default)]
pub struct Detectors {
    sources: BTreeMap<String, CameraSource>,
    stations: BTreeMap<DeviceId, StationState>,
}

fn short(text: &str, most: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}

impl Detectors {
    /// The integrations that read cameras.
    pub fn sources(&self) -> &BTreeMap<String, CameraSource> {
        &self.sources
    }

    /// The stations that have measured since this node started.
    pub fn stations(&self) -> &BTreeMap<DeviceId, StationState> {
        &self.stations
    }

    /// Takes what an integration says of all its cameras. Two copies of it may run, and one of them may be cut off:
    /// what the other says counts.
    pub(crate) fn on_seen(&mut self, now: Uptime, plugin: &str, seen: &Seen) {
        let source = self.sources.entry(plugin.to_owned()).or_default();
        if !seen.failure.is_empty() {
            source.failure = short(&seen.failure, REASON);
            source.heard_at = now;
            return;
        }
        let fits = |camera: &&Camera| {
            let names = [&camera.camera_id, &camera.corridor];
            let good = |name: &&String| (1..=NAME).contains(&name.len());
            names.iter().all(good) && camera.detections.iter().all(|d| d.lanes.len() <= LANES)
        };
        let cameras = seen.cameras.iter().filter(fits).take(CAMERAS);
        let cameras = cameras.map(|camera| (camera.camera_id.clone(), camera.clone()));
        source.cameras = cameras.collect();
        source.failure.clear();
        source.heard_at = now;
        source.known_at = Some(now);
    }

    /// Takes the measurements of a round. A station that is not on the road is left out.
    pub(crate) fn on_telemetry(&mut self, now: Uptime, road: &RoadModel, telemetry: &Telemetry) {
        for measured in &telemetry.measurements {
            let id = measured.station_id.as_str();
            let mut corridors = road.corridors.values();
            let normal = corridors.find_map(|c| c.stations.get(id).map(|at| c.normal_at(*at)));
            if let Some(normal_kmh) = normal {
                let station = self.stations.entry(DeviceId::new(id)).or_default();
                station.take(now, measured, normal_kmh);
            }
        }
    }

    /// Forgets the stations that are on no road any more.
    pub(crate) fn keep(&mut self, road: &RoadModel) {
        let there: BTreeSet<_> = road
            .corridors
            .values()
            .flat_map(|c| c.stations.keys())
            .collect();
        self.stations.retain(|station, _| there.contains(station));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_control::fixture;

    use super::*;

    fn at(seconds: u64) -> Uptime {
        Uptime::default() + Duration::from_secs(seconds)
    }

    /// AC8: what each round measures, and whether the station is congested after it.
    #[test]
    fn congestion_begins_and_ends_apart() {
        let mut detectors = Detectors::default();
        let road = fixture::road();
        let rounds = [
            ((9, 40, 0), false),
            ((9, 41, 0), false),
            ((9, 40, 0), false),
            ((9, 20, 0), true),
            // Better, but not free yet.
            ((9, 59, 0), true),
            ((9, 60, 0), false),
            // Nothing passes, because it stands, and then because nobody is there.
            ((0, 0, 1_000), false),
            ((0, 0, 500), true),
            ((0, 0, 499), false),
        ];
        for (round, ((vehicles, speed_kmh, occupancy_permille), congested)) in (1..).zip(rounds) {
            let measured = Measurement {
                station_id: "d5".to_owned(),
                round,
                vehicles,
                speed_kmh,
                occupancy_permille,
            };
            let telemetry = Telemetry {
                measurements: vec![measured],
                ..Telemetry::default()
            };
            // The second gateway tells the same.
            for _ in 0..2 {
                detectors.on_telemetry(at(round * 10), &road, &telemetry);
            }
            let station = &detectors.stations()["d5"];
            assert_eq!(station.congested(), congested, "round {round}");
        }
        assert!(!detectors.stations()["d5"].silent(at(90 + 34)));
        assert!(detectors.stations()["d5"].silent(at(90 + 35)));
        let stranger = Telemetry {
            measurements: vec![Measurement {
                station_id: "d99".to_owned(),
                ..Measurement::default()
            }],
            ..Telemetry::default()
        };
        detectors.on_telemetry(at(100), &road, &stranger);
        assert_eq!(detectors.stations().len(), 1);
    }

    /// AC8: where 60 is the limit, traffic that flows is slower than what is free elsewhere.
    #[test]
    fn congestion_ends_where_the_limit_is_low() {
        let mut road = fixture::road();
        for corridor in road.corridors.values_mut() {
            (corridor.normal_kmh, corridor.limits) = (60, BTreeMap::new());
        }
        let mut detectors = Detectors::default();
        let mut after = |round, speed_kmh| {
            let measured = Measurement {
                station_id: "d5".to_owned(),
                round,
                vehicles: 9,
                speed_kmh,
                occupancy_permille: 100,
            };
            let telemetry = Telemetry {
                measurements: vec![measured],
                ..Telemetry::default()
            };
            detectors.on_telemetry(at(round * 10), &road, &telemetry);
            detectors.stations()["d5"].congested()
        };
        let speeds = [40, 40, 49, 50].into_iter();
        let congested: Vec<_> = (1..).zip(speeds).map(|(i, kmh)| after(i, kmh)).collect();
        assert_eq!(congested, [false, true, true, false]);
    }

    /// AC5: one of two copies that is cut off does not hide what the other one sees.
    #[test]
    fn one_copy_that_knows_is_enough() {
        let mut detectors = Detectors::default();
        let camera = |name: &str| Camera {
            camera_id: name.to_owned(),
            corridor: "north".to_owned(),
            ..Camera::default()
        };
        let good = Seen {
            cameras: vec![camera("c1"), camera(""), camera(&"x".repeat(101))],
            ..Seen::default()
        };
        let bad = Seen {
            failure: "no way\nthere".to_owned(),
            ..Seen::default()
        };
        detectors.on_seen(at(1), "cascade", &bad);
        let knows = |detectors: &Detectors, s| {
            let source = &detectors.sources()["cascade"];
            let cameras = source.cameras(at(s)).count();
            source
                .knows(at(s))
                .then_some(cameras)
                .ok_or_else(|| source.problem(at(s)))
        };
        assert_eq!(knows(&detectors, 1), Err("no waythere".to_owned()));
        for s in 2..10 {
            detectors.on_seen(at(s), "cascade", &good);
            detectors.on_seen(at(s), "cascade", &bad);
            assert_eq!(knows(&detectors, s), Ok(1));
        }
        assert_eq!(knows(&detectors, 13), Ok(1));
        let silent = "The program that reads the cameras says nothing";
        assert_eq!(knows(&detectors, 14), Err(silent.to_owned()));
        detectors.on_seen(at(14), "cascade", &bad);
        assert_eq!(knows(&detectors, 14), Err("no waythere".to_owned()));
    }
}
