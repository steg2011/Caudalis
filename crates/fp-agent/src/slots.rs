use std::cmp::Reverse;
use std::collections::BTreeMap;

use caudalis_proto::PlanId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{self, LaneState, OutputValue, PlanClaim, PlanValue, Slot};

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
    /// Nobody knows what the device should show if every slot is empty: blank then, and not its
    /// default (ADR 0013). Only a site can say that nothing is missing.
    pub unknown: bool,
}

impl Slots {
    /// The value that drives the device: the highest occupied slot (INV-10). If every slot is
    /// empty, blank if nobody knows better (INV-33), or `None` for the default.
    pub fn resolve(&self) -> Option<OutputValue> {
        let highest = self.highest().map(|(_, value)| value.clone());
        highest.or_else(|| self.unknown.then(OutputValue::blank))
    }

    /// The highest occupied slot, and what it wants.
    pub fn highest(&self) -> Option<(Slot, &OutputValue)> {
        let plan = strongest(&self.plans).map(|(_, claim)| &claim.value);
        let slots = [
            (Slot::LocalMaintenance, self.local_maintenance.as_ref()),
            (Slot::Operator, self.operator.as_ref()),
            (Slot::ResponsePlan, plan),
            (Slot::Algorithm, self.algorithm.as_ref()),
            (Slot::LocalFallback, self.local_fallback.as_ref()),
        ];
        let mut occupied = slots
            .into_iter()
            .filter_map(|(slot, value)| Some((slot, value?)));
        occupied.next()
    }

    /// The plan whose claim drives the device, if one does.
    pub fn deciding_plan(&self) -> Option<&PlanId> {
        let decides = matches!(self.highest(), Some((Slot::ResponsePlan, _)));
        strongest(&self.plans).filter(|_| decides).map(|(id, _)| id)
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
            unknown: self.unknown,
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
            unknown: slots.unknown,
        }
    }
}

/// The claim that counts in the response plan slot. The result does not depend on the order
/// in which they arrived (INV-11, INV-31). Blank says that a plan knows nothing of this sign, so
/// it gives way to every plan that does (spec 019, A3).
fn strongest(claims: &BTreeMap<PlanId, Claim>) -> Option<(&PlanId, &Claim)> {
    claims.iter().max_by_key(|(id, claim)| {
        // Closed beats an arrow, an arrow beats the lowest speed, and a speed beats open (ADR 0018).
        // Opposite arrows fall through to the plan's priority, like text.
        let restriction = match &claim.value.value {
            Some(Value::Lane(lane)) => match LaneState::try_from(*lane) {
                Ok(LaneState::Closed) => (4, 0),
                Ok(LaneState::MergeLeft | LaneState::MergeRight) => (3, 0),
                Ok(LaneState::Open) => (1, 0),
                Ok(LaneState::Unspecified) | Err(_) => (0, 0),
            },
            Some(Value::SpeedKmh(kmh)) => (2, u32::MAX - kmh),
            Some(Value::Text(_) | Value::Blank(_)) | None => (0, 0),
        };
        // Ends with the ID so that there is never a tie.
        (
            !claim.value.is_blank(),
            restriction,
            claim.priority,
            Reverse(claim.distance_m),
            Reverse(*id),
        )
    })
}
