//! Every lane blocked: the road is closed, and traffic has to leave it before (spec 037).

use std::collections::BTreeSet;
use std::ops::Bound;

use caudalis_proto::DeviceId;

use crate::lanes::Lanes;
use crate::{Corridor, Gantry, Incident, Warning};

/// Where traffic leaves a road that is closed further on.
pub(crate) struct Closure<'a> {
    corridor: &'a Corridor,
    position_m: u32,
    /// The exits to use, the last one first, with their names.
    pub exits: Vec<(u32, &'a str)>,
}

impl Corridor {
    /// Whether an incident leaves no lane open (A1).
    pub fn closed_by(&self, incident: &Incident) -> bool {
        let mut lanes = 1..=self.lanes_at(incident.position_m);
        lanes.all(|lane| incident.blocked_lanes.contains(&lane))
    }
}

impl<'a> Closure<'a> {
    /// `None` if the road is open. At most so many exits are used.
    pub fn of(corridor: &'a Corridor, incident: &Incident, most: usize) -> Option<Self> {
        let position_m = incident.position_m;
        let before = corridor.exits.range(..position_m).rev();
        corridor.closed_by(incident).then(|| Self {
            corridor,
            position_m,
            exits: before
                .take(most)
                .map(|(at, name)| (*at, name.as_str()))
                .collect(),
        })
    }

    /// The last exit before the closure.
    pub fn last_exit(&self) -> Option<(u32, &'a str)> {
        self.exits.first().copied()
    }

    /// The exit that traffic comes to next after a sign, if it is one of those to use.
    pub fn exit_after(&self, sign_m: u32) -> Option<u32> {
        let after = (Bound::Excluded(sign_m), Bound::Excluded(self.position_m));
        // On a corridor of no length there is nothing in between.
        if sign_m >= self.position_m {
            return None;
        }
        let (next, _) = self.corridor.exits.range(after).next()?;
        self.exits.iter().any(|(at, _)| at == next).then_some(*next)
    }

    /// Whether traffic that joins here can only go into the closure. On a road without known exits nobody can tell.
    pub fn traps(&self, joins_m: u32) -> bool {
        let known = !self.corridor.exits.is_empty();
        known && joins_m > self.last_exit().map_or(0, |(at, _)| at)
    }

    /// The gantries after the last exit, as far as the closure. Only those may have a cross over every lane (A5).
    pub fn closes_at(&self, gantry: &Gantry) -> bool {
        let last = self.last_exit();
        last.is_none_or(|(exit, _)| gantry.position_m >= exit)
    }

    /// What the signs over the lanes do: they close the road after the last exit, and move traffic to lane 1 before it (A6).
    pub fn lanes(&self, incident: &Incident, unavailable: &BTreeSet<DeviceId>) -> Lanes<'a> {
        let gantries = self.corridor.upstream_of(self.position_m);
        let after = gantries.into_iter().filter(|gantry| self.closes_at(gantry));
        let mut lanes = Lanes::new(
            self.corridor,
            incident,
            unavailable,
            &Vec::from_iter(after),
            0,
        );
        let open = |warning: &Warning| matches!(warning, Warning::LaneNotClosed { .. });
        if !lanes.warnings.is_empty() && lanes.warnings.iter().all(open) {
            let all = lanes.warnings.len() == incident.blocked_lanes.len();
            if all {
                let corridor = incident.corridor.clone();
                lanes.warnings = vec![Warning::RoadNotClosed { corridor }];
            }
        }
        // Where the lane that leaves is still there.
        let Some(gore_m) = self.last_exit().and_then(|(exit, _)| exit.checked_sub(1)) else {
            return lanes;
        };
        let to_the_exit = Incident {
            position_m: gore_m,
            blocked_lanes: (2..=self.corridor.lanes_at(gore_m)).collect(),
            ..incident.clone()
        };
        let before = self.corridor.upstream_of(gore_m);
        let beyond_m = self.position_m - gore_m;
        let before = Lanes::new(self.corridor, &to_the_exit, unavailable, &before, beyond_m);
        // The words still tell them, so nobody is warned of a lane that no sign moves.
        lanes.signs.extend(before.signs);
        let first = lanes.first_cross_m.into_iter().chain(before.first_cross_m);
        lanes.first_cross_m = first.min();
        lanes
    }
}
