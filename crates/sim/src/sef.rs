//! The South Eastern Freeway as the simulator's road (spec 030), and all motorways of Adelaide (spec 038).

use std::collections::BTreeMap;

use caudalis_fp_agent::{DeviceConfig, DeviceKind, Reading};
use caudalis_noded::read_road;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, ROUND_MS};

use crate::world::devices_of;
use crate::{LinkProfile, WorldConfig};

/// The road version of the freeway, as a file.
pub const SEF_ROAD: &str = include_str!("../../../data/sef/road.conf");
/// The road version of all motorways of Adelaide, the freeway among them, as a file.
pub const ADELAIDE_ROAD: &str = include_str!("../../../data/adelaide/road.conf");
const PLACES: &str = include_str!("../../../data/sef/places.csv");

impl WorldConfig {
    /// The South Eastern Freeway, with the cabinets that its road version names.
    ///
    /// # Panics
    ///
    /// If the road version in `data/sef` cannot be read, which its own tests rule out.
    pub fn sef(field_links: LinkProfile) -> Self {
        Self::on_file(SEF_ROAD, field_links)
    }

    /// The motorways of Adelaide, with the cabinets that their road version names.
    ///
    /// # Panics
    ///
    /// If the road version in `data/adelaide` cannot be read, which its own tests rule out.
    pub fn adelaide(field_links: LinkProfile) -> Self {
        Self::on_file(ADELAIDE_ROAD, field_links)
    }

    #[allow(clippy::expect_used)]
    fn on_file(text: &str, field_links: LinkProfile) -> Self {
        let (road, routes) = read_road(text).expect("the road versions in data/ are tested");
        let mut devices: BTreeMap<DeviceId, DeviceConfig> = devices_of(&road)
            .map(|(_, id, device)| (id, device))
            .collect();
        if let Some(canary) = road.canary.clone() {
            let config = DeviceConfig {
                kind: DeviceKind::Message,
                default: Value::Text(String::new()).into(),
                fallback: None,
            };
            devices.insert(canary, config);
        }
        let mut config = Self::on_road(road, u32::MAX, field_links);
        config.fields.clear();
        config.stations.clear();
        for (device, field) in routes {
            // What is wired and no sign is a station.
            if let Some(sign) = devices.remove(&device) {
                config.fields.entry(field).or_default().insert(device, sign);
            } else {
                config.stations.entry(field).or_default().insert(device);
            }
        }
        config
    }
}

/// What a station of the corridor counts in one round of a busy hour (spec 030, A13): a tenth of the
/// published volume of a day, half of it in each direction.
pub fn busy_hour(station: &DeviceId) -> Option<Reading> {
    const SPEED_KMH: u32 = 85;
    const LANES: u32 = 3;
    /// A car, and the length of the detector.
    const LENGTH_M: u32 = 6;
    let mut places = PLACES
        .lines()
        .map(|line| line.split(',').collect::<Vec<_>>());
    let aadt: u32 = places.find_map(|place| {
        let [_, _, _, _, aadt, devices] = place.as_slice() else {
            return None;
        };
        let here = devices.split(' ').any(|device| device == station.as_str());
        here.then(|| aadt.parse().ok())?
    })?;
    let round_ms = u32::try_from(ROUND_MS).ok()?;
    let vehicles = (aadt / 20 * (round_ms / 1_000)).div_ceil(3_600);
    // The time that each vehicle stands over the detector, in milliseconds.
    let over_ms = LENGTH_M * 3_600 / SPEED_KMH;
    Some(Reading {
        vehicles,
        speed_kmh: SPEED_KMH,
        occupancy_permille: vehicles * over_ms * 1_000 / (LANES * round_ms),
    })
}
