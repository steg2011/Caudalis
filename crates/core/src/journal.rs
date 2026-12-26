//! The operator's things as events, and back.

use caudalis_control::{Incident, IncidentKind, Proposal, RoadModel};
use caudalis_proto::field::{OutputValue, PlanClaim, PlanValue};
use caudalis_proto::log::{self, Plan, PlanSign};
use caudalis_proto::{CorridorId, DeviceId, PlanId};

/// An incident as the event log has it.
pub fn incident_event(incident: &Incident) -> log::Incident {
    let kind = match incident.kind {
        IncidentKind::Collision => log::IncidentKind::Accident,
        IncidentKind::Breakdown => log::IncidentKind::Breakdown,
        IncidentKind::Roadworks => log::IncidentKind::Roadworks,
        IncidentKind::Congestion => log::IncidentKind::Queue,
        IncidentKind::Hazard => log::IncidentKind::Hazard,
    };
    log::Incident {
        incident_id: incident.id.as_str().to_owned(),
        kind: kind.into(),
        position_m: incident.position_m,
        blocked_lanes: incident.blocked_lanes.iter().map(|l| (*l).into()).collect(),
    }
}

/// One sign's part in a plan.
pub(crate) fn sign(device: &DeviceId, claim: PlanClaim, value: OutputValue) -> PlanSign {
    PlanSign {
        device_id: device.as_str().to_owned(),
        claim: Some(PlanValue {
            claim: Some(claim),
            value: Some(value),
        }),
    }
}

pub(crate) fn plan_event(plan: &PlanId, proposal: &Proposal, signs: Vec<PlanSign>) -> Plan {
    let skipped = proposal.skipped.iter();
    Plan {
        plan_id: plan.as_str().to_owned(),
        incident_id: proposal.incident.id.as_str().to_owned(),
        road_version: proposal.road_version,
        signs,
        skipped: skipped.map(|d| d.as_str().to_owned()).collect(),
        recovered: false,
    }
}

/// The corridor that a device is on.
pub(crate) fn corridor_of<'a>(road: &'a RoadModel, device: &DeviceId) -> Option<&'a CorridorId> {
    let mut corridors = road.corridors.iter();
    let on = |(_, corridor): &(_, &caudalis_control::Corridor)| {
        corridor.gantries.iter().any(|g| {
            g.speed.contains(device)
                || g.message.as_ref() == Some(device)
                || g.lanes.values().any(|d| d == device)
        })
    };
    corridors.find(on).map(|(id, _)| id)
}
