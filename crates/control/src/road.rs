use std::collections::BTreeMap;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::{CorridorId, DeviceId, FNV_OFFSET, fnv};

use crate::{LaneChange, Side};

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
    /// The speed limit at the start when nothing is wrong, which is also the signs' default
    /// display. `limits` says where it changes.
    pub normal_kmh: u32,
    /// The normal limit from each of these positions on, in metres from the start.
    pub limits: BTreeMap<u32, u32>,
    /// How far before an incident or a queue the nearest speed sign may be to respond to it.
    /// `None` for any distance.
    pub max_distance_m: Option<u32>,
    /// The most the limit may drop from one sign to the next (INV-13).
    pub max_step_kmh: u32,
    /// How many lanes there are at the start.
    pub lanes: u8,
    /// Where that changes (spec 036, A1).
    pub lane_changes: BTreeMap<u32, LaneChange>,
    /// The gantries, in any order.
    pub gantries: Vec<Gantry>,
    /// The detector stations, with their distance in metres from the start.
    pub stations: BTreeMap<DeviceId, u32>,
    /// Where its traffic goes on, if this is a ramp onto another corridor.
    pub joins: Option<Join>,
    /// Where traffic can leave it on the left, with the name of each exit (spec 037, A2).
    pub exits: BTreeMap<u32, String>,
    /// Signs that always show the same. For people to see: nothing is worked out from them.
    pub static_signs: Vec<StaticSign>,
}

/// Where a ramp enters another corridor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Join {
    /// How long the ramp is, in metres.
    pub length_m: u32,
    /// The corridor it enters.
    pub corridor: CorridorId,
    /// Metres from the start of that corridor.
    pub position_m: u32,
}

/// A sign that always shows the same.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StaticSign {
    /// Metres from the start of the corridor.
    pub position_m: u32,
    /// What is on it.
    pub plate: Plate,
}

/// What a static sign shows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Plate {
    /// A speed limit in km/h.
    Limit(u32),
    /// Words.
    Text(String),
}

/// Signs at one place on a corridor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gantry {
    /// Metres from the start of the corridor. Traffic moves towards higher positions.
    pub position_m: u32,
    /// The speed signs, each a device of its own, from left to right (spec 035). They are a group: a plan gives
    /// them all the same.
    pub speed: Vec<DeviceId>,
    /// Where a speed sign stands itself, if that is not here (spec 036, A7). For people to see.
    pub stands_m: BTreeMap<DeviceId, u32>,
    /// Whether an administrator has chosen which speed signs are together here. For people to see.
    pub by_hand: bool,
    /// Lane-use signs by lane: each shows a speed, an arrow or a cross. Lane 1 is the leftmost in the direction of travel.
    pub lanes: BTreeMap<u8, DeviceId>,
    /// The message sign, if there is one.
    pub message: Option<DeviceId>,
}

impl Gantry {
    /// The signs that can show a speed: the speed signs, and then those over the lanes (ADR 0018).
    pub(crate) fn with_speeds(&self) -> impl Iterator<Item = &DeviceId> {
        self.speed.iter().chain(self.lanes.values())
    }
}

impl Corridor {
    /// The speed limit at a place when nothing is wrong.
    pub fn normal_at(&self, position_m: u32) -> u32 {
        let before = self.limits.range(..=position_m).next_back();
        before.map_or(self.normal_kmh, |(_, kmh)| *kmh)
    }

    /// The speed signs at each position that has some, in the direction of travel.
    pub(crate) fn speed_signs(&self) -> BTreeMap<u32, Vec<&DeviceId>> {
        let mut signs: BTreeMap<u32, Vec<_>> = BTreeMap::new();
        for gantry in self.gantries.iter().filter(|g| !g.speed.is_empty()) {
            signs
                .entry(gantry.position_m)
                .or_default()
                .extend(&gantry.speed);
        }
        signs
    }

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
            for sign in &gantry.speed {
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
        // From here on, only what a release before spec 031 could not have (031 A11).
        for (position, kmh) in &self.limits {
            add(*position, "limit");
            add(*kmh, "");
        }
        if let Some(metres) = self.max_distance_m {
            add(metres, "max-distance");
        }
        if let Some(join) = &self.joins {
            add(join.length_m, "joins");
            add(join.position_m, join.corridor.as_str());
        }
        let mut plates: Vec<_> = self.static_signs.iter().collect();
        plates.sort();
        for sign in plates {
            add(sign.position_m, "static");
            match &sign.plate {
                Plate::Limit(kmh) => add(*kmh, "limit"),
                Plate::Text(text) => add(0, text),
            }
        }
        // And what a release before spec 036 could not have.
        for (position, change) in &self.lane_changes {
            add(*position, "lanes");
            add(
                change.lanes.into(),
                if change.side == Side::Left {
                    "left"
                } else {
                    "right"
                },
            );
        }
        // And before spec 037.
        for (position, name) in &self.exits {
            add(*position, "exit");
            add(0, name);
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
    /// Two signs that show the normal limit and that traffic passes one after the other, on whose way
    /// it drops by more than the largest step. INV-13 cannot hold on such a road.
    pub fn too_steep(&self) -> Option<(&DeviceId, &DeviceId)> {
        self.corridors.values().find_map(|corridor| {
            self.gantries_of(corridor).into_iter().find_map(|gantry| {
                let at = gantry.position_m;
                let ahead = self.gantries_from(corridor, at.checked_add(1)?);
                let (on, next) = ahead.into_iter().next()?;
                let kmh = on.normal_at(next.position_m);
                let most = kmh.saturating_add(corridor.max_step_kmh);
                let steep = corridor.normal_at(at) > most;
                let signs = gantry.with_speeds().next().zip(next.with_speeds().next());
                signs.filter(|_| steep)
            })
        })
    }

    /// The ramps onto the last of these corridors, up to a position and nearest to it first, with
    /// where they join. Not those among the corridors themselves, which would lead in a circle.
    pub(crate) fn ramps_onto<'a>(
        &'a self,
        seen: &[&CorridorId],
        end_m: u32,
    ) -> Vec<(&'a CorridorId, u32, &'a Corridor)> {
        let ramps = self.corridors.iter().filter(|(id, _)| !seen.contains(id));
        let mut ramps: Vec<_> = ramps
            .filter_map(|(id, ramp)| {
                let join = ramp.joins.as_ref()?;
                let here = Some(&&join.corridor) == seen.last() && join.position_m <= end_m;
                here.then_some((id, join.position_m, ramp))
            })
            .collect();
        ramps.sort_by_key(|(_, at, _)| std::cmp::Reverse(*at));
        ramps
    }

    /// The gantries of a corridor that can show a speed, in the direction of travel.
    fn gantries_of<'a>(&self, corridor: &'a Corridor) -> Vec<&'a Gantry> {
        let gantries = corridor.gantries.iter();
        let mut gantries: Vec<_> = gantries
            .filter(|g| g.with_speeds().next().is_some())
            .collect();
        gantries.sort_by_key(|g| g.position_m);
        gantries
    }

    /// The gantries with a speed that traffic meets from a position on, with the corridor of each.
    /// Ramps lead on.
    pub(crate) fn gantries_from<'a>(
        &'a self,
        mut corridor: &'a Corridor,
        mut from_m: u32,
    ) -> Vec<(&'a Corridor, &'a Gantry)> {
        let mut found = Vec::new();
        // Ramps that lead in a circle end the search.
        for _ in &self.corridors {
            let gantries = self.gantries_of(corridor).into_iter();
            let ahead = gantries.filter(|g| g.position_m >= from_m);
            found.extend(ahead.map(|g| (corridor, g)));
            let onto = corridor.joins.as_ref();
            let onto = onto.and_then(|j| Some((self.corridors.get(&j.corridor)?, j.position_m)));
            let Some(onto) = onto else { break };
            (corridor, from_m) = onto;
        }
        found
    }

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
            let speed = gantry.speed.contains(device);
            let kinds = (speed, lane, is(&gantry.message));
            (kinds != (false, false, false)).then_some(kinds)
        });
        let (speed, lane, message) = known.unwrap_or((true, true, true));
        match &value.value {
            Some(Value::SpeedKmh(kmh)) => (speed || lane) && (1..=MAX_KMH).contains(kmh),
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
        let speed = gantries().find_map(|g| g.speed.first().cloned());
        let lane = gantries().find_map(|g| g.lanes.values().next().cloned());
        let message = gantries().find_map(|g| g.message.clone());
        let signs = [speed, lane, message, Some("elsewhere".into())];
        let lane = |state: i32| OutputValue::from(Value::Lane(state));
        let kmh = |kmh| OutputValue::from(Value::SpeedKmh(kmh));
        let text = |text: &str| OutputValue::from(Value::Text(text.to_owned()));
        for (value, can) in [
            (kmh(80), [true, true, false, true]),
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
        let join = |position_m| Join {
            length_m: 5,
            corridor: "x".into(),
            position_m,
        };
        let two = |side| LaneChange { lanes: 2, side };
        type Change = Box<dyn Fn(&mut Corridor)>;
        let more: Vec<Change> = vec![
            Box::new(|c| _ = c.limits.insert(5, 80)),
            Box::new(|c| _ = c.limits.insert(5, 90)),
            Box::new(|c| _ = c.limits.insert(6, 80)),
            Box::new(|c| c.max_distance_m = Some(5)),
            Box::new(|c| c.max_distance_m = Some(6)),
            Box::new(move |c| c.joins = Some(join(5))),
            Box::new(move |c| c.joins = Some(join(6))),
            Box::new(|c| c.static_signs = vec![plate(5, Plate::Limit(80))]),
            Box::new(|c| c.static_signs = vec![plate(5, Plate::Limit(90))]),
            Box::new(|c| c.static_signs = vec![plate(5, Plate::Text("80".into()))]),
            Box::new(move |c| _ = c.lane_changes.insert(5, two(Side::Left))),
            Box::new(move |c| _ = c.lane_changes.insert(5, two(Side::Right))),
            Box::new(move |c| _ = c.lane_changes.insert(6, two(Side::Left))),
            Box::new(|c| _ = c.exits.insert(5, "a".into())),
            Box::new(|c| _ = c.exits.insert(5, "b".into())),
            Box::new(|c| _ = c.exits.insert(6, "a".into())),
        ];
        let more = more.iter().map(|change| {
            let mut corridor = corridor();
            change(&mut corridor);
            corridor.digest()
        });
        let changes: [fn(&mut Corridor); 10] = [
            |c| c.normal_kmh += 1,
            |c| c.max_step_kmh += 1,
            |c| c.lanes += 1,
            |c| c.gantries.truncate(9),
            |c| c.gantries[0].position_m += 1,
            |c| c.gantries[0].message = c.gantries[1].message.take(),
            |c| c.gantries[0].speed.clear(),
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
            digests.into_iter().chain(more).chain([digest]).collect();
        assert_eq!(different.len(), 27);
        // Nor does it matter in which order static signs were written down.
        let signs = [plate(5, Plate::Limit(80)), plate(4, Plate::Limit(80))];
        let of = |signs: Vec<StaticSign>| {
            let mut corridor = corridor();
            corridor.static_signs = signs;
            corridor.digest()
        };
        assert_eq!(of(signs.to_vec()), of(signs.into_iter().rev().collect()));
    }

    fn plate(position_m: u32, plate: Plate) -> StaticSign {
        StaticSign { position_m, plate }
    }

    #[test]
    fn the_normal_limit_is_that_of_the_place() {
        let mut road = road();
        let corridor = road.corridors.get_mut(crate::fixture::CORRIDOR).unwrap();
        corridor.limits = [(1_000, 80), (2_000, 110)].into();
        let limits = [0, 999, 1_000, 1_999, 2_000, 9_999].map(|at| corridor.normal_at(at));
        assert_eq!(limits, [100, 100, 80, 80, 110, 110]);
    }

    /// Spec 031, A2.
    #[test]
    fn a_road_that_is_too_steep_is_found() {
        let ids = |road: &RoadModel| {
            let pair = road.too_steep()?;
            Some((pair.0.as_str().to_owned(), pair.1.as_str().to_owned()))
        };
        let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        let mut road = road();
        let north = crate::fixture::CORRIDOR;
        assert_eq!(ids(&road), None);
        // Signs stand every 500 m.
        road.corridors.get_mut(north).unwrap().limits = [(1_100, 80), (2_100, 110)].into();
        assert_eq!(ids(&road), None);
        road.corridors.get_mut(north).unwrap().limits = [(1_100, 79)].into();
        assert_eq!(ids(&road), pair("s2", "s3"));

        // A ramp of 100 that enters where the next sign has 79.
        road.corridors.get_mut(north).unwrap().normal_kmh = 90;
        let mut ramp = road.corridors[north].clone();
        (ramp.normal_kmh, ramp.limits) = (100, [].into());
        ramp.gantries.truncate(1);
        ramp.gantries[0].speed = vec!["r".into()];
        ramp.joins = Some(Join {
            length_m: 600,
            corridor: north.into(),
            position_m: 1_500,
        });
        road.corridors.insert("ramp".into(), ramp);
        assert_eq!(ids(&road), pair("r", "s3"));
        let joins = |road: &mut RoadModel, corridor: &str| {
            let join = Join {
                length_m: 600,
                corridor: corridor.into(),
                position_m: 1_000,
            };
            road.corridors.get_mut("ramp").unwrap().joins = Some(join);
        };
        joins(&mut road, north);
        assert_eq!(ids(&road), None);
        // In a circle, with no sign on it.
        joins(&mut road, "ramp");
        assert_eq!(ids(&road), None);
    }
}
