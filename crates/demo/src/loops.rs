//! The simulated units for road loops (spec 045). The driver's reader and the agent's sums are the ones for real units, on a line
//! in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::RoadModel;
use caudalis_fp_agent::{Loops, StationConfig};
use caudalis_loop_controller::{Traffic, Unit};
use caudalis_proto::DeviceId;
use caudalis_proto::demo::SimulatedLoops;
use caudalis_proto::plugin::Measured;
use caudalis_road_loops::Reader;
use caudalis_sim::{Endpoint, World, busy_hour};

use crate::faults::NotDone;

/// The driver, as a service of its field processor.
pub(crate) const SERVICE: &str = "loops";
const CYCLE: Duration = Duration::from_secs(1);
/// How long a car and the loops are together, and so how much of the time it covers them.
const LENGTH_M: u32 = 6;
/// Vehicles in an hour in each lane, where nobody has published a number.
const PER_HOUR: u32 = 900;
const SLOW: Traffic = Traffic {
    per_hour: 1_100,
    speed_kmh: 20,
    occupancy_permille: 380,
};
const STANDING: Traffic = Traffic {
    per_hour: 0,
    speed_kmh: 0,
    occupancy_permille: 950,
};

/// What somebody can do to the loops of a station.
const FAULTS: [&str; 4] = ["off", "lane-off", "slow", "standing"];

struct Station {
    corridor: String,
    position_m: u32,
    field: Endpoint,
    unit: Unit,
    reader: Reader,
    usual: Traffic,
    faults: BTreeSet<&'static str>,
}

impl Station {
    /// Sets the unit as the faults say.
    fn apply(&mut self) {
        let has = |fault| self.faults.contains(fault);
        self.unit.set_traffic(match (has("standing"), has("slow")) {
            (true, _) => STANDING,
            (_, true) => SLOW,
            _ => self.usual,
        });
        self.unit.set_failed(1, has("lane-off"));
    }
}

/// All of them.
pub(crate) struct Units {
    stations: BTreeMap<DeviceId, Station>,
    loops: Loops,
    /// The time since the last cycle.
    waited: Duration,
}

impl Units {
    /// Connects every station of the road to a unit of its own.
    pub fn connect(world: &mut World, road: &RoadModel) -> Self {
        let mut stations = BTreeMap::new();
        for (id, corridor) in &road.corridors {
            for (station, at) in &corridor.stations {
                let lanes = u32::from(corridor.lanes_at(*at));
                let speed_kmh = corridor.normal_at(*at).saturating_sub(5).max(40);
                // Published where there is a count of a day, and then for a third of it in each lane.
                let published = busy_hour(station).map(|counted| counted.vehicles * 360 / lanes);
                let per_hour = published.unwrap_or(PER_HOUR);
                let usual = Traffic {
                    per_hour,
                    speed_kmh,
                    occupancy_permille: per_hour * LENGTH_M / speed_kmh,
                };
                let Some(field) = world.field_of_station(station) else {
                    continue;
                };
                let mut one = Station {
                    corridor: id.as_str().to_owned(),
                    position_m: *at,
                    field,
                    unit: Unit::new(lanes.try_into().unwrap_or(1)),
                    reader: Reader::new(station.as_str(), lanes),
                    usual,
                    faults: BTreeSet::new(),
                };
                one.apply();
                stations.insert(station.clone(), one);
            }
        }
        let configs = stations.iter().map(|(id, station)| {
            let config = StationConfig {
                driver: SERVICE.to_owned(),
                lanes: u32::try_from(station.unit.lanes()).unwrap_or(1),
            };
            (id.clone(), config)
        });
        let loops = Loops::new(&configs.collect());
        world.measure_through(|_, _| Box::new(loops.clone()));
        Self {
            stations,
            loops,
            waited: Duration::ZERO,
        }
    }

    /// The stations of a field processor.
    pub fn of(&self, field: &str) -> Vec<String> {
        let stations = self.stations.iter();
        let here = stations.filter(|(_, station)| station.field.as_str() == field);
        here.map(|(id, _)| id.to_string()).collect()
    }

    /// Time goes by.
    pub fn run_for(&mut self, world: &World, time: Duration) {
        self.waited += time;
        while self.waited >= CYCLE {
            self.waited -= CYCLE;
            for station in self.stations.values_mut() {
                let said = station.unit.cycle(CYCLE);
                if station.faults.contains("off") || !world.runs_service(&station.field, SERVICE) {
                    continue;
                }
                let lanes = station.reader.read(&said);
                self.loops.on_measured(SERVICE, &Measured { lanes });
            }
        }
    }

    pub fn set(&mut self, station: &str, fault: &str, broken: bool) -> Result<(), NotDone> {
        let station = self.stations.get_mut(station).ok_or(NotDone::Unknown)?;
        let fault = FAULTS.into_iter().find(|name| *name == fault);
        let fault = fault.ok_or(NotDone::Unknown)?;
        match broken {
            true => station.faults.insert(fault),
            false => station.faults.remove(fault),
        };
        station.apply();
        Ok(())
    }

    pub fn repair(&mut self) {
        for station in self.stations.values_mut() {
            station.faults.clear();
            station.apply();
        }
    }

    pub fn show(&self) -> Vec<SimulatedLoops> {
        let stations = self.stations.iter().map(|(id, station)| SimulatedLoops {
            name: id.to_string(),
            corridor: station.corridor.clone(),
            position_m: station.position_m,
            faults: station
                .faults
                .iter()
                .map(|&fault| fault.to_owned())
                .collect(),
        });
        stations.collect()
    }
}
