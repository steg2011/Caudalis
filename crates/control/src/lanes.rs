//! Which lanes there are at a place, where each one leads, and how signs close them (spec 036).

use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::DeviceId;
use caudalis_proto::field::LaneState;

use crate::{Corridor, Incident, Reason, Warning};

/// The side of the road on which lanes begin or end, as traffic sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Where lane 1 is.
    Left,
    /// Where the last lane is.
    Right,
}

/// A place from which on there are more lanes than before, or fewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneChange {
    /// How many there are from here on.
    pub lanes: u8,
    /// Where the lanes are that begin or end here.
    pub side: Side,
}

impl Corridor {
    /// How many lanes there are at a place.
    pub fn lanes_at(&self, position_m: u32) -> u8 {
        let before = self.lane_changes.range(..=position_m).next_back();
        before.map_or(self.lanes, |(_, change)| change.lanes)
    }

    /// The number that a lane at one place has at another, further on or further back. Where it is not there,
    /// that of the lane beside it, into which its traffic goes or from which it comes.
    pub fn lane_at(&self, lane: u8, from_m: u32, to_m: u32) -> u8 {
        let (first, last) = (from_m.min(to_m), from_m.max(to_m));
        let after = (
            std::ops::Bound::Excluded(first),
            std::ops::Bound::Included(last),
        );
        let mut before = self.lanes_at(first);
        let mut changes: Vec<_> = self
            .lane_changes
            .range(after)
            .map(|(_, change)| {
                let counts = (std::mem::replace(&mut before, change.lanes), change.lanes);
                (counts, change.side)
            })
            .collect();
        if to_m < from_m {
            changes.reverse();
            for ((before, after), _) in &mut changes {
                std::mem::swap(before, after);
            }
        }
        changes.into_iter().fold(lane, |lane, ((had, has), side)| {
            let lane = match side {
                // Counted from the right, nothing has changed.
                // A road file may give any number of lanes, and this must not stop a node.
                Side::Left => lane.saturating_add(has).saturating_sub(had),
                Side::Right => lane,
            };
            lane.clamp(1, has.max(1))
        })
    }

    /// The lanes at one place whose traffic comes to one of these lanes at a place further on.
    pub fn lanes_into(&self, from_m: u32, lanes: &BTreeSet<u8>, to_m: u32) -> BTreeSet<u8> {
        let all = 1..=self.lanes_at(from_m);
        all.filter(|lane| lanes.contains(&self.lane_at(*lane, from_m, to_m)))
            .collect()
    }

    /// Every way through this corridor that keeps to its lane: a place on it, and the lane there. A lane that begins
    /// somewhere is one, and comes from the lane beside it.
    pub fn ways(&self) -> BTreeSet<(u32, u8)> {
        let places = std::iter::once(0).chain(self.lane_changes.keys().copied());
        let ways = places.flat_map(|at| (1..=self.lanes_at(at)).map(move |lane| (at, lane)));
        ways.collect()
    }

    /// Whether signs over all lanes at a place that lead into the blocked ones would close the whole road, although
    /// a lane is open at the incident (spec 036, A2).
    pub(crate) fn would_close_the_road(&self, at_m: u32, incident: &Incident) -> bool {
        let open = usize::from(self.lanes_at(incident.position_m)) > incident.blocked_lanes.len();
        let into = self.lanes_into(at_m, &incident.blocked_lanes, incident.position_m);
        open && into.len() == usize::from(self.lanes_at(at_m))
    }
}

/// The arrow towards the nearest open lane, or the one on the left if two are as near.
/// `None` if there is no open lane.
pub(crate) fn way_out(lane: u8, lanes: u8, blocked: &BTreeSet<u8>) -> Option<LaneState> {
    let open = (1..=lanes).filter(|other| !blocked.contains(other));
    let nearest = open.min_by_key(|other| (other.abs_diff(lane), *other))?;
    Some(if nearest < lane {
        LaneState::MergeLeft
    } else {
        LaneState::MergeRight
    })
}

/// What the signs over the blocked lanes do. Each lane is closed at the nearest sign over it that
/// works, and traffic is told to leave it at the one before that. Neither may be too far away.
pub(crate) struct Lanes<'a> {
    /// The signs that this decides, with what they show. `None` if they are too far away. Those that
    /// do not work are among them.
    pub signs: BTreeMap<&'a DeviceId, Option<(LaneState, Reason)>>,
    /// Where traffic meets the first cross.
    pub first_cross_m: Option<u32>,
    pub warnings: Vec<Warning>,
}

/// What a blocked lane still needs, on the way back from the incident.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Needs {
    Cross,
    Arrow,
    Nothing,
}

impl<'a> Lanes<'a> {
    /// `upstream` are the gantries that may be used, the nearest first. The largest distance is counted from a place
    /// that is `beyond_m` after the incident.
    pub fn new(
        corridor: &'a Corridor,
        incident: &Incident,
        unavailable: &BTreeSet<DeviceId>,
        upstream: &[&'a crate::Gantry],
        beyond_m: u32,
    ) -> Self {
        let mut lanes = Self {
            signs: BTreeMap::new(),
            first_cross_m: None,
            warnings: Vec::new(),
        };
        for blocked in &incident.blocked_lanes {
            let left = lanes.close(
                corridor,
                incident,
                *blocked,
                upstream,
                unavailable,
                beyond_m,
            );
            let (corridor, lane) = (incident.corridor.clone(), *blocked);
            lanes.warnings.extend(match left {
                Needs::Cross => Some(Warning::LaneNotClosed { corridor, lane }),
                Needs::Arrow => Some(Warning::NoMergeArrow { corridor, lane }),
                Needs::Nothing => None,
            });
        }
        lanes
    }

    /// Closes one lane at the signs before the incident, the nearest first, and says what could not be done.
    fn close(
        &mut self,
        corridor: &'a Corridor,
        incident: &Incident,
        blocked: u8,
        upstream: &[&'a crate::Gantry],
        unavailable: &BTreeSet<DeviceId>,
        beyond_m: u32,
    ) -> Needs {
        // Further back, more than one lane may lead into it, and each has signs of its own.
        let mut at_m = incident.position_m;
        let mut needs = BTreeMap::from([(blocked, Needs::Cross)]);
        // Of the lanes that begin on the way.
        let mut left = Needs::Nothing;
        for gantry in upstream {
            let mut here = BTreeMap::new();
            for (lane, needed) in &needs {
                let into = corridor.lanes_into(gantry.position_m, &[*lane].into(), at_m);
                if into.is_empty() {
                    left = left.min(*needed);
                }
                here.extend(into.into_iter().map(|before| (before, *needed)));
            }
            (needs, at_m) = (here, gantry.position_m);
            if corridor.would_close_the_road(at_m, incident) {
                continue;
            }
            let count = corridor.lanes_at(at_m);
            let all = corridor.lanes_into(at_m, &incident.blocked_lanes, incident.position_m);
            let distance_m = (incident.position_m - at_m).saturating_add(beyond_m);
            let too_far = corridor
                .max_distance_m
                .is_some_and(|most| distance_m > most);
            for (lane, needed) in &mut needs {
                let (state, next) = match needed {
                    Needs::Cross => (LaneState::Closed, Needs::Arrow),
                    Needs::Arrow => match way_out(*lane, count, &all) {
                        Some(arrow) => (arrow, Needs::Nothing),
                        None => continue,
                    },
                    Needs::Nothing => continue,
                };
                let Some(sign) = gantry.lanes.get(lane) else {
                    continue;
                };
                if too_far {
                    // The next one is still further away.
                    left = left.min(*needed);
                    *needed = Needs::Nothing;
                    self.signs.insert(sign, None);
                    continue;
                }
                let reason = match state {
                    LaneState::Closed => Reason::ClosesLane(*lane),
                    _ => Reason::LeavesLane(*lane),
                };
                self.signs.insert(sign, Some((state, reason)));
                if unavailable.contains(sign) {
                    continue;
                }
                if state == LaneState::Closed {
                    let first = self.first_cross_m.unwrap_or(at_m);
                    self.first_cross_m = Some(first.min(at_m));
                }
                *needed = next;
            }
        }
        let left = needs.into_values().fold(left, Needs::min);
        // With no lane to go to, there is no arrow to miss.
        let count = corridor.lanes_at(incident.position_m);
        let nowhere = way_out(blocked, count, &incident.blocked_lanes).is_none();
        if left == Needs::Arrow && nowhere {
            return Needs::Nothing;
        }
        left
    }
}
