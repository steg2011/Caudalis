//! The road and the working of a proposal, as the API shows them (spec 032).

use caudalis_control::{Corridor, Gantry, Plate, Proposal, Reason, RoadModel, Warning};
use caudalis_proto::DeviceId;
use caudalis_proto::api::{
    Road, RoadCorridor, RoadGantry, RoadJoin, RoadLaneSign, RoadLimit, RoadPlate, WorkedSign,
    Working, road_plate,
};
use caudalis_proto::{CorridorId, api};

pub(crate) fn road(road: &RoadModel) -> Road {
    let corridors = road.corridors.iter();
    Road {
        version: road.version,
        corridors: corridors.map(|(id, c)| corridor(id, c)).collect(),
    }
}

fn corridor(id: &CorridorId, corridor: &Corridor) -> RoadCorridor {
    let limits = corridor.limits.iter();
    let limits = limits.map(|(at, kmh)| RoadLimit {
        position_m: *at,
        kmh: *kmh,
    });
    let mut gantries: Vec<_> = corridor.gantries.iter().map(gantry).collect();
    gantries.sort_by_key(|g| g.position_m);
    let plates = corridor.static_signs.iter().map(|sign| RoadPlate {
        position_m: sign.position_m,
        shows: Some(match &sign.plate {
            Plate::Limit(kmh) => road_plate::Shows::Kmh(*kmh),
            Plate::Text(text) => road_plate::Shows::Text(text.clone()),
        }),
    });
    RoadCorridor {
        id: id.as_str().to_owned(),
        normal_kmh: corridor.normal_kmh,
        limits: limits.collect(),
        max_step_kmh: corridor.max_step_kmh,
        lanes: corridor.lanes.into(),
        max_distance_m: corridor.max_distance_m,
        gantries,
        joins: corridor.joins.as_ref().map(|join| RoadJoin {
            length_m: join.length_m,
            corridor: join.corridor.as_str().to_owned(),
            position_m: join.position_m,
        }),
        plates: plates.collect(),
    }
}

fn gantry(gantry: &Gantry) -> RoadGantry {
    let name = |sign: &Option<DeviceId>| {
        let name = sign.as_ref().map(|sign| sign.as_str().to_owned());
        name.unwrap_or_default()
    };
    let lanes = gantry.lanes.iter().map(|(lane, sign)| RoadLaneSign {
        lane: (*lane).into(),
        device_id: sign.as_str().to_owned(),
    });
    RoadGantry {
        position_m: gantry.position_m,
        speed: name(&gantry.speed),
        message: name(&gantry.message),
        lanes: lanes.collect(),
    }
}

pub(crate) fn working(proposal: &Proposal) -> Working {
    let signs = proposal.working.iter().map(|worked| {
        let (reason, kmh, lane) = match worked.reason {
            Reason::AtIncident => ("at_incident", 0, 0),
            Reason::StepAbove(kmh) => ("step_above", kmh, 0),
            Reason::HeldLow => ("held_low", 0, 0),
            Reason::ClosesLane(lane) => ("closes_lane", 0, lane),
            Reason::LeavesLane(lane) => ("leaves_lane", 0, lane),
            Reason::Words => ("words", 0, 0),
            Reason::OutOfUse => ("out_of_use", 0, 0),
            Reason::TooFar => ("too_far", 0, 0),
            Reason::Normal(kmh) => ("normal", kmh, 0),
        };
        WorkedSign {
            device_id: worked.sign.as_str().to_owned(),
            corridor: worked.corridor.as_str().to_owned(),
            position_m: worked.position_m,
            distance_m: worked.distance_m,
            reason: reason.to_owned(),
            kmh,
            lane: lane.into(),
        }
    });
    Working {
        warnings: proposal.warnings.iter().map(warning).collect(),
        signs: signs.collect(),
    }
}

fn warning(warning: &Warning) -> api::Warning {
    let mut shown = api::Warning {
        kind: warning.kind().to_owned(),
        corridor: warning.corridor().as_str().to_owned(),
        detail: warning.to_string(),
        ..api::Warning::default()
    };
    match warning {
        Warning::NoSpeedSign {
            kmh, normal_kmh, ..
        }
        | Warning::FastRamp {
            kmh, normal_kmh, ..
        } => (shown.kmh, shown.normal_kmh) = (*kmh, *normal_kmh),
        Warning::SteepDrop {
            sign,
            kmh,
            normal_kmh,
            ..
        } => {
            (shown.kmh, shown.normal_kmh) = (*kmh, *normal_kmh);
            sign.as_str().clone_into(&mut shown.sign);
        }
        Warning::LaneNotClosed { lane, .. } | Warning::NoMergeArrow { lane, .. } => {
            shown.lane = (*lane).into();
        }
    }
    shown
}
