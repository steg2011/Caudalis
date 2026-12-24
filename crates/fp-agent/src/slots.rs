use std::cmp::Reverse;
use std::collections::BTreeMap;

use caudalis_proto::PlanId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{self, LaneState, OutputValue, PlanClaim, PlanValue};

/// One plan's claim on a device.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    /// What the plan wants shown.
    pub value: OutputValue,
    /// The plan's priority. Higher wins, for text.
    pub priority: u32,
    /// Distance from the device to the incident. Nearer wins a tie, for text.
    pub distance_m: u32,
}

/// Who wants what from one device (ADR 0006). An empty slot is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slots {
    /// Set at the cabinet.
    pub local_maintenance: Option<OutputValue>,
    /// Set by an operator.
    pub operator: Option<OutputValue>,
    /// One claim per active plan.
    pub plans: BTreeMap<PlanId, Claim>,
    /// Set by a control algorithm.
    pub algorithm: Option<OutputValue>,
    /// Set by the agent when both sites have been gone too long.
    pub local_fallback: Option<OutputValue>,
}

impl Slots {
    /// The value that drives the device: the highest occupied slot (INV-10). `None` if every
    /// slot is empty.
    pub fn resolve(&self) -> Option<OutputValue> {
        self.local_maintenance
            .clone()
            .or_else(|| self.operator.clone())
            .or_else(|| Some(strongest(&self.plans)?.1.value.clone()))
            .or_else(|| self.algorithm.clone())
            .or_else(|| self.local_fallback.clone())
    }

    /// The plan whose claim drives the device, if one does.
    pub fn deciding_plan(&self) -> Option<&PlanId> {
        let outranked = self.local_maintenance.is_some() || self.operator.is_some();
        strongest(&self.plans)
            .filter(|_| !outranked)
            .map(|(id, _)| id)
    }

    /// Converts for saving or reporting.
    pub fn to_proto(&self) -> field::Slots {
        let plans = self.plans.iter().map(|(id, claim)| PlanValue {
            claim: Some(PlanClaim {
                plan_id: id.as_str().to_owned(),
                priority: claim.priority,
                distance_m: claim.distance_m,
            }),
            value: Some(claim.value.clone()),
        });
        field::Slots {
            local_maintenance: self.local_maintenance.clone(),
            operator: self.operator.clone(),
            plans: plans.collect(),
            algorithm: self.algorithm.clone(),
            local_fallback: self.local_fallback.clone(),
        }
    }

    /// Converts back. A plan claim that is not complete is left out.
    pub fn from_proto(slots: field::Slots) -> Self {
        let plans = slots.plans.into_iter().filter_map(|plan| {
            let (claim, value) = (plan.claim?, plan.value?);
            let (priority, distance_m) = (claim.priority, claim.distance_m);
            Some((
                PlanId::new(&claim.plan_id),
                Claim {
                    value,
                    priority,
                    distance_m,
                },
            ))
        });
        Self {
            local_maintenance: slots.local_maintenance,
            operator: slots.operator,
            plans: plans.collect(),
            algorithm: slots.algorithm,
            local_fallback: slots.local_fallback,
        }
    }
}

/// The claim that counts in the response plan slot. The result does not depend on the order
/// in which they arrived (INV-11, INV-31).
fn strongest(claims: &BTreeMap<PlanId, Claim>) -> Option<(&PlanId, &Claim)> {
    claims.iter().max_by_key(|(id, claim)| {
        let restriction = match &claim.value.value {
            // The lowest speed.
            Some(Value::SpeedKmh(kmh)) => u32::MAX - kmh,
            // Closed beats an arrow, and an arrow beats open. Opposite arrows fall through
            // to the plan's priority, like text.
            Some(Value::Lane(lane)) => match LaneState::try_from(*lane) {
                Ok(LaneState::Closed) => 3,
                Ok(LaneState::MergeLeft | LaneState::MergeRight) => 2,
                Ok(LaneState::Open) => 1,
                Ok(LaneState::Unspecified) | Err(_) => 0,
            },
            Some(Value::Text(_)) | None => 0,
        };
        // Ends with the ID so that there is never a tie.
        (
            restriction,
            claim.priority,
            Reverse(claim.distance_m),
            Reverse(*id),
        )
    })
}
