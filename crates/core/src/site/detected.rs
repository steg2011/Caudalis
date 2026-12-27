//! What cameras and road loops tell operators (spec 045).

use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::alarm::{Alarm, Place, Priority};
use caudalis_proto::field::Telemetry;
use caudalis_proto::plugin::{Camera, Detection, Incident, Seen};
use caudalis_proto::{DeviceId, Now, Uptime};

use super::SiteCore;
use super::standing::wrong;
use crate::alarms::{Wrong, alarm};
use crate::detectors::Detectors;
use crate::{LogStore, STALE_AFTER};

/// More detectors than this that fail together are one alarm, because they have one cause.
const EACH: usize = 5;
/// An integration that has just started does not know its cameras yet.
const CAMERAS_AFTER: Duration = Duration::from_secs(5);

/// What operators call it, and how urgent it is. The priorities are provisional (spec 045, A5).
fn incident(kind: Incident) -> Option<(&'static str, &'static str, Priority)> {
    Some(match kind {
        Incident::Unspecified => return None,
        Incident::Collision => ("collision", "Collision", Priority::High),
        Incident::StoppedVehicle => ("stopped_vehicle", "Stopped vehicle", Priority::High),
        Incident::WrongWay => ("wrong_way", "Wrong-way driver", Priority::Critical),
        Incident::Pedestrian => ("pedestrian", "Person on the road", Priority::High),
        Incident::FallenObject => ("fallen_object", "Object on the road", Priority::High),
        Incident::Fire => ("fire", "Fire or smoke", Priority::High),
        Incident::Congestion => ("congestion", "Congestion", Priority::Medium),
        Incident::SlowTraffic => ("slow_traffic", "Slow traffic", Priority::Low),
    })
}

fn sees(camera: &Camera, found: &Detection) -> Option<Alarm> {
    let (name, called, priority) = incident(found.incident())?;
    let lanes = match found.lanes.as_slice() {
        [] => String::new(),
        [lane] => format!(" in lane {lane}"),
        lanes => {
            let lanes: Vec<_> = lanes.iter().map(u32::to_string).collect();
            format!(" in lanes {}", lanes.join(", "))
        }
    };
    let id = &camera.camera_id;
    let detail = format!("{called}{lanes}, seen by camera {id}");
    Some(Alarm {
        device_ids: vec![id.clone()],
        place: Some(Place {
            corridor: camera.corridor.clone(),
            position_m: camera.position_m,
            lanes: found.lanes.clone(),
        }),
        ..alarm("camera_sees", &format!("{id}/{name}"), priority, detail)
    })
}

/// One alarm for each, or one for all if there are many. Each has a name and a place.
fn failed(kind: &str, what: &str, whole: &str, devices: Vec<(String, Place)>) -> Vec<Wrong> {
    if devices.len() > EACH {
        let detail = format!("{} {whole}", devices.len());
        let one = Alarm {
            device_ids: devices.into_iter().map(|(id, _)| id).collect(),
            ..alarm(kind, "many", Priority::Medium, detail)
        };
        return vec![wrong(Duration::ZERO, one)];
    }
    let each = devices.into_iter().map(|(id, place)| {
        let one = Alarm {
            device_ids: vec![id.clone()],
            place: Some(place),
            ..alarm(kind, &id, Priority::Low, what)
        };
        wrong(Duration::ZERO, one)
    });
    each.collect()
}

impl<S: LogStore> SiteCore<S> {
    /// What cameras see and road loops measure.
    pub fn detectors(&self) -> &Detectors {
        &self.detectors
    }

    /// Takes what an integration says of its cameras.
    pub fn on_seen(&mut self, now: Uptime, plugin: &str, seen: &Seen) {
        self.detectors.on_seen(now, plugin, seen);
    }

    /// Takes measurements from a field processor.
    pub fn on_telemetry(&mut self, now: Now, telemetry: &Telemetry) {
        let road = &self.planner.road;
        self.shadow.on_telemetry(now.wall, road, telemetry);
        self.detectors.on_telemetry(now.uptime, road, telemetry);
    }

    pub(super) fn wrong_traffic(&self, now: Uptime, found: &mut Vec<Wrong>) {
        for (plugin, source) in self.detectors.sources() {
            if !source.knows(now) {
                let detail = source.problem(now);
                let one = alarm("cameras_silent", plugin, Priority::Medium, detail);
                found.push(wrong(CAMERAS_AFTER, one));
                continue;
            }
            // A camera that looks at no road of ours has nothing to say to these operators.
            let road = &self.planner.road.corridors;
            let here = source.cameras(now);
            let here = here.filter(|camera| road.contains_key(camera.corridor.as_str()));
            let mut off = Vec::new();
            for camera in here {
                let alarms = camera.detections.iter().filter_map(|one| sees(camera, one));
                found.extend(alarms.map(|one| wrong(Duration::ZERO, one)));
                if !camera.healthy {
                    let place = Place {
                        corridor: camera.corridor.clone(),
                        position_m: camera.position_m,
                        lanes: Vec::new(),
                    };
                    off.push((camera.camera_id.clone(), place));
                }
            }
            let what = "The camera gives no picture, so it sees no incidents";
            let whole = "cameras give no picture, so they see no incidents";
            found.extend(failed("camera_off", what, whole, off));
        }
        self.wrong_stations(now, found);
    }

    fn wrong_stations(&self, now: Uptime, found: &mut Vec<Wrong>) {
        let corridors = &self.planner.road.corridors;
        let places: BTreeMap<&DeviceId, Place> = corridors
            .iter()
            .flat_map(|(id, corridor)| {
                corridor.stations.iter().map(|(station, at)| {
                    let place = Place {
                        corridor: id.as_str().to_owned(),
                        position_m: *at,
                        lanes: Vec::new(),
                    };
                    (station, place)
                })
            })
            .collect();
        let (homes, cabinets) = (self.holders.homes(), self.live.cabinets());
        let mut silent = Vec::new();
        for (id, station) in self.detectors.stations() {
            let Some(place) = places.get(id) else {
                continue;
            };
            if station.silent(now) {
                // If its field processor is silent, that is the alarm.
                let cabinet = homes.get(id).and_then(|home| cabinets.get(home));
                if cabinet.is_some_and(|cabinet| now.since(cabinet.heard_at) < STALE_AFTER) {
                    silent.push((id.as_str().to_owned(), place.clone()));
                }
            } else if station.congested() {
                let last = &station.last;
                let detail = match last.vehicles {
                    0 => format!("Congestion: the traffic stands at {id}"),
                    _ => format!("Congestion: {} km/h at {id}", last.speed_kmh),
                };
                let one = Alarm {
                    device_ids: vec![id.as_str().to_owned()],
                    place: Some(place.clone()),
                    ..alarm("congestion", id.as_str(), Priority::Medium, detail)
                };
                found.push(wrong(Duration::ZERO, one));
            }
        }
        let what = "The road loops measure nothing, although their field processor answers";
        let whole =
            "stations of road loops measure nothing, although their field processors answer";
        found.extend(failed("loops_silent", what, whole, silent));
    }
}
