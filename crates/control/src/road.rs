use std::collections::BTreeMap;

use caudalis_proto::{CorridorId, DeviceId};

/// The roads and the signs on them. Never changed in place: a new version replaces it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoadModel {
    /// Which version this is. Every proposal is stamped with it.
    pub version: u64,
    /// The corridors.
    pub corridors: BTreeMap<CorridorId, Corridor>,
}

/// One direction of travel on one road.
#[derive(Clone, Debug, PartialEq)]
pub struct Corridor {
    /// The speed limit when nothing is wrong, which is also the signs' default display.
    pub normal_kmh: u32,
    /// The most the limit may drop from one sign to the next (INV-13).
    pub max_step_kmh: u32,
    /// How many lanes there are.
    pub lanes: u8,
    /// The gantries, in any order.
    pub gantries: Vec<Gantry>,
    /// The detector stations, with their distance in metres from the start.
    pub stations: BTreeMap<DeviceId, u32>,
}

/// Signs at one place on a corridor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gantry {
    /// Metres from the start of the corridor. Traffic moves towards higher positions.
    pub position_m: u32,
    /// The speed sign, if there is one.
    pub speed: Option<DeviceId>,
    /// Lane-use signs by lane. Lane 1 is the leftmost in the direction of travel.
    pub lanes: BTreeMap<u8, DeviceId>,
    /// The message sign, if there is one.
    pub message: Option<DeviceId>,
}

impl Corridor {
    /// The gantries that traffic passes before it reaches a position, nearest first.
    pub(crate) fn upstream_of(&self, position_m: u32) -> Vec<&Gantry> {
        let mut upstream: Vec<_> = self
            .gantries
            .iter()
            .filter(|g| g.position_m <= position_m)
            .collect();
        upstream.sort_by_key(|g| std::cmp::Reverse(g.position_m));
        upstream
    }
}

/// The default for [`Corridor::max_step_kmh`] (INV-13).
pub const DEFAULT_MAX_STEP_KMH: u32 = 20;
