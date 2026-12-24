use std::collections::BTreeMap;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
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

impl RoadModel {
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
            None => false,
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
            (OutputValue::default(), [false; 4]),
        ] {
            let shows = signs.each_ref().map(|sign| {
                sign.as_ref()
                    .is_some_and(|sign| road.can_show(sign, &value))
            });
            assert_eq!(shows, can, "{value:?}");
        }
    }
}
