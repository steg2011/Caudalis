use std::collections::BTreeMap;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, FNV_OFFSET, fnv};

/// The roads and the signs on them. Never changed in place: a new version replaces it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoadModel {
    /// Which version this is. Every proposal is stamped with it.
    pub version: u64,
    /// The corridors.
    pub corridors: BTreeMap<CorridorId, Corridor>,
    /// A sign that stands on no road, to which probes go (spec 013).
    pub canary: Option<DeviceId>,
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
    /// The same number for the same corridor, in every release (spec 011, A10). A release that
    /// gives corridors something new must leave it out while it is not used.
    pub fn digest(&self) -> u64 {
        let mut hash = FNV_OFFSET;
        for number in [self.normal_kmh, self.max_step_kmh, self.lanes.into()] {
            hash = fnv(hash, &number.to_le_bytes());
        }
        let mut add = |place: u32, id: &str| {
            hash = fnv(hash, &place.to_le_bytes());
            hash = fnv(hash, &(id.len() as u64).to_le_bytes());
            hash = fnv(hash, id.as_bytes());
        };
        // The order in which somebody wrote them down means nothing.
        let mut gantries: Vec<_> = self.gantries.iter().collect();
        gantries.sort_by_key(|g| (g.position_m, &g.speed, &g.lanes, &g.message));
        for gantry in gantries {
            add(gantry.position_m, "gantry");
            if let Some(sign) = &gantry.speed {
                add(1_000, sign.as_str());
            }
            for (lane, sign) in &gantry.lanes {
                add((*lane).into(), sign.as_str());
            }
            if let Some(sign) = &gantry.message {
                add(1_001, sign.as_str());
            }
        }
        add(0, "stations");
        for (station, position) in &self.stations {
            add(*position, station.as_str());
        }
        hash
    }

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

impl RoadModel {
    /// Every sign on every corridor.
    pub fn signs(&self) -> impl Iterator<Item = &DeviceId> {
        let gantries = self.corridors.values().flat_map(|c| &c.gantries);
        gantries.flat_map(|g| g.speed.iter().chain(g.lanes.values()).chain(&g.message))
    }

    /// Whether a sign can show this at all. Of a device that is not on the road model, anything
    /// that some sign can show.
    ///
    /// A driver knows better what its sign can do, and may still refuse it.
    pub fn can_show(&self, device: &DeviceId, value: &OutputValue) -> bool {
        let mut gantries = self.corridors.values().flat_map(|c| &c.gantries);
        let known = gantries.find_map(|gantry| {
            let is = |sign: &Option<DeviceId>| sign.as_ref() == Some(device);
            let lane = gantry.lanes.values().any(|sign| sign == device);
            let kinds = (is(&gantry.speed), lane, is(&gantry.message));
            (kinds != (false, false, false)).then_some(kinds)
        });
        let (speed, lane, message) = known.unwrap_or((true, true, true));
        match &value.value {
            Some(Value::SpeedKmh(kmh)) => speed && (1..=MAX_KMH).contains(kmh),
            Some(Value::Lane(state)) => {
                let state = LaneState::try_from(*state);
                lane && state.is_ok_and(|state| state != LaneState::Unspecified)
            }
            Some(Value::Text(text)) => {
                let shown = |c: char| c == '\n' || !c.is_control();
                message && text.chars().count() <= MAX_TEXT && text.chars().all(shown)
            }
            // For the platform to ask for, and not for people (spec 019, A5).
            Some(Value::Blank(_)) | None => false,
        }
    }
}

/// No road has a higher limit.
const MAX_KMH: u32 = 200;
/// No message sign has room for more characters.
const MAX_TEXT: usize = 500;

/// The default for [`Corridor::max_step_kmh`] (INV-13).
pub const DEFAULT_MAX_STEP_KMH: u32 = 20;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::road;

    /// Spec 008, AC9.
    #[test]
    fn a_sign_shows_only_what_it_is_for() {
        let road = road();
        let gantries = || road.corridors.values().flat_map(|c| &c.gantries);
        let speed = gantries().find_map(|g| g.speed.clone());
        let lane = gantries().find_map(|g| g.lanes.values().next().cloned());
        let message = gantries().find_map(|g| g.message.clone());
        let signs = [speed, lane, message, Some("elsewhere".into())];
        let lane = |state: i32| OutputValue::from(Value::Lane(state));
        let kmh = |kmh| OutputValue::from(Value::SpeedKmh(kmh));
        let text = |text: &str| OutputValue::from(Value::Text(text.to_owned()));
        for (value, can) in [
            (kmh(80), [true, false, false, true]),
            (kmh(0), [false; 4]),
            (kmh(4_000_000_000), [false; 4]),
            (lane(LaneState::Closed.into()), [false, true, false, true]),
            (lane(0), [false; 4]),
            (lane(-1), [false; 4]),
            (lane(99), [false; 4]),
            (text("QUEUE\nAHEAD"), [false, false, true, true]),
            (text(""), [false, false, true, true]),
            (text("\u{7}"), [false; 4]),
            (text(&"X".repeat(501)), [false; 4]),
            (OutputValue::blank(), [false; 4]),
            (OutputValue::default(), [false; 4]),
        ] {
            let shows = signs.each_ref().map(|sign| {
                sign.as_ref()
                    .is_some_and(|sign| road.can_show(sign, &value))
            });
            assert_eq!(shows, can, "{value:?}");
        }
    }

    #[test]
    fn the_digest_tells_corridors_apart() {
        let corridor = || {
            let mut road = road();
            road.corridors.remove(crate::fixture::CORRIDOR).unwrap()
        };
        let digest = corridor().digest();
        // Nodes of different releases compare it, so it must never change.
        assert_eq!(digest, 5_298_701_172_082_611_878);
        let mut turned = corridor();
        turned.gantries.reverse();
        assert_eq!(turned.digest(), digest);
        let changes: [fn(&mut Corridor); 10] = [
            |c| c.normal_kmh += 1,
            |c| c.max_step_kmh += 1,
            |c| c.lanes += 1,
            |c| c.gantries.truncate(9),
            |c| c.gantries[0].position_m += 1,
            |c| c.gantries[0].message = c.gantries[1].message.take(),
            |c| c.gantries[0].speed = None,
            |c| drop(c.gantries[0].lanes.remove(&2)),
            |c| c.stations.values_mut().for_each(|at| *at += 1),
            |c| _ = c.stations.remove("d1"),
        ];
        let digests = changes.map(|change| {
            let mut corridor = corridor();
            change(&mut corridor);
            corridor.digest()
        });
        let different: std::collections::BTreeSet<_> =
            digests.into_iter().chain([digest]).collect();
        assert_eq!(different.len(), 11);
    }
}
