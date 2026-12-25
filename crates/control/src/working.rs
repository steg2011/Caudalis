//! How the planner came to a proposal, and what the road has no signs for (spec 032).

use std::fmt;

use caudalis_proto::{CorridorId, DeviceId};

/// Something that the road has no sign for. The operator has to know it before the plan is put in
/// force, and may want it all the same.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Warning {
    /// No sign with a speed that works is near enough to the incident.
    NoSpeedSign {
        /// Where.
        corridor: CorridorId,
        /// The limit that should be shown.
        kmh: u32,
        /// The limit that traffic arrives with.
        normal_kmh: u32,
    },
    /// The signs run out before the limit is back to normal.
    SteepDrop {
        /// Where.
        corridor: CorridorId,
        /// The first sign that traffic meets.
        sign: DeviceId,
        /// What it shows.
        kmh: u32,
        /// The limit that traffic arrives with.
        normal_kmh: u32,
    },
    /// A ramp has no speed sign that works, and its traffic joins faster than the rest drives.
    FastRamp {
        /// The ramp.
        corridor: CorridorId,
        /// The limit for traffic where it joins.
        kmh: u32,
        /// The limit at the end of the ramp.
        normal_kmh: u32,
    },
    /// No lane-use sign that works is near enough to close a blocked lane.
    LaneNotClosed {
        /// Where.
        corridor: CorridorId,
        /// The lane.
        lane: u8,
    },
    /// A sign that an operator set, or the one after it, takes traffic down by more than the largest step
    /// (spec 034, A2).
    BigDrop {
        /// Where.
        corridor: CorridorId,
        /// The sign.
        sign: DeviceId,
        /// What it shows.
        kmh: u32,
        /// The limit that traffic arrives with.
        before_kmh: u32,
    },
    /// An operator took away what closed a blocked lane.
    LaneLeftOpen {
        /// Where.
        corridor: CorridorId,
        /// The lane.
        lane: u8,
    },
    /// A lane is closed, and no sign before that tells traffic to leave it.
    NoMergeArrow {
        /// Where.
        corridor: CorridorId,
        /// The lane.
        lane: u8,
    },
}

impl Warning {
    /// A name for programs.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoSpeedSign { .. } => "no_speed_sign",
            Self::SteepDrop { .. } => "steep_drop",
            Self::FastRamp { .. } => "fast_ramp",
            Self::LaneNotClosed { .. } => "lane_not_closed",
            Self::BigDrop { .. } => "big_drop",
            Self::LaneLeftOpen { .. } => "lane_left_open",
            Self::NoMergeArrow { .. } => "no_merge_arrow",
        }
    }

    /// The corridor it is about.
    pub fn corridor(&self) -> &CorridorId {
        match self {
            Self::NoSpeedSign { corridor, .. }
            | Self::SteepDrop { corridor, .. }
            | Self::FastRamp { corridor, .. }
            | Self::LaneNotClosed { corridor, .. }
            | Self::BigDrop { corridor, .. }
            | Self::LaneLeftOpen { corridor, .. }
            | Self::NoMergeArrow { corridor, .. } => corridor,
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSpeedSign {
                corridor,
                kmh,
                normal_kmh,
            } => write!(
                f,
                "no speed sign on {corridor} is near enough: traffic arrives at {normal_kmh} km/h where \
                 it should do {kmh}"
            ),
            Self::SteepDrop {
                corridor,
                sign,
                kmh,
                normal_kmh,
            } => write!(
                f,
                "not enough speed signs on {corridor}: the first one, {sign}, takes traffic from \
                 {normal_kmh} straight to {kmh} km/h"
            ),
            Self::FastRamp {
                corridor,
                kmh,
                normal_kmh,
            } => write!(
                f,
                "{corridor} has no speed sign: its traffic joins at {normal_kmh} km/h where the limit \
                 is {kmh}"
            ),
            Self::LaneNotClosed { corridor, lane } => write!(
                f,
                "no lane-use sign on {corridor} is near enough to close lane {lane}"
            ),
            Self::BigDrop {
                corridor,
                sign,
                kmh,
                before_kmh,
            } => write!(
                f,
                "{sign} on {corridor} takes traffic from {before_kmh} straight to {kmh} km/h"
            ),
            Self::LaneLeftOpen { corridor, lane } => write!(
                f,
                "lane {lane} of {corridor} is blocked, and no sign closes it any more"
            ),
            Self::NoMergeArrow { corridor, lane } => write!(
                f,
                "no sign on {corridor} tells traffic to leave lane {lane} before it is closed"
            ),
        }
    }
}

/// A sign that the planner looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Working {
    /// The sign.
    pub sign: DeviceId,
    /// The corridor it is on.
    pub corridor: CorridorId,
    /// Metres from the start of that corridor.
    pub position_m: u32,
    /// Metres to the incident.
    pub distance_m: u32,
    /// What came of it.
    pub reason: Reason,
}

/// Why a sign shows what it does in a proposal, or has no part in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The limit for the incident: the nearest gantry with a speed, and all as far as the first cross.
    AtIncident,
    /// One step above the next gantry of which every sign works, which has this limit.
    StepAbove(u32),
    /// Lower than that: a plan in force has a limit further on and none for this sign.
    HeldLow,
    /// It closes this lane.
    ClosesLane(u8),
    /// It tells traffic to leave this lane.
    LeavesLane(u8),
    /// It has words.
    Words,
    /// An operator set it.
    ByHand,
    /// An operator left it out.
    LeftOut,
    /// It would have been used if it worked.
    OutOfUse,
    /// It is further from the incident than the corridor allows.
    TooFar,
    /// Its normal limit is low enough, so this is where the limit is back to normal. It has a part in
    /// the plan only if it would be blank otherwise (spec 019, A13).
    Normal(u32),
}
