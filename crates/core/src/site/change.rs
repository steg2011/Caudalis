//! One plan in the place of another (spec 034).

use std::collections::BTreeMap;

use caudalis_control::{Changes, Incident, Proposal};
use caudalis_proto::{Now, PlanId};
use tracing::{info, warn};

use super::{Alarm, PlanStatus, ProposalId, ProposeError, SiteCore};
use crate::LogStore;

/// What this node knows of plans that operators changed, in this tenure.
#[derive(Clone, Debug, Default)]
pub(super) struct ChangedPlans {
    /// How each plan came about, for the next change.
    made: BTreeMap<PlanId, (Incident, Changes)>,
    /// Plans in force whose predecessor is still there, with that and the operator's name.
    replacing: BTreeMap<PlanId, (PlanId, String)>,
}

impl ChangedPlans {
    pub(super) fn confirmed(&mut self, plan: &PlanId, proposal: &Proposal, operator: &str) {
        let made = (proposal.incident.clone(), proposal.changes.clone());
        self.made.insert(plan.clone(), made);
        if let Some(before) = &proposal.changes.replaces {
            let before = (before.clone(), operator.to_owned());
            self.replacing.insert(plan.clone(), before);
        }
    }

    /// An operator took a plan off the road. Whatever it was to replace stays until they end that too.
    pub(super) fn cleared(&mut self, plan: &PlanId) {
        self.made.remove(plan);
        let of_it = |new: &PlanId, (before, _): &(PlanId, String)| new == plan || before == plan;
        self.replacing.retain(|new, before| !of_it(new, before));
    }

    /// Forgets everything. Returns the changes that were not finished.
    pub(super) fn forget(&mut self) -> Vec<Alarm> {
        let unfinished = std::mem::take(self).replacing.into_iter();
        let alarm = |(plan, (before, _))| Alarm::ChangeIncomplete { plan, before };
        unfinished.map(alarm).collect()
    }
}

impl<S: LogStore> SiteCore<S> {
    /// Works out a response again as an operator wants it changed, perhaps to take the place of a
    /// plan in force. As with [`propose`](Self::propose), nothing is sent, and the answer has to be
    /// confirmed.
    ///
    /// The incident is recorded only when a plan that replaces another is confirmed (spec 034, A7).
    pub fn propose_changed(
        &mut self,
        now: Now,
        incident: Incident,
        changes: Changes,
    ) -> Result<(ProposalId, &Proposal), ProposeError> {
        if let Some(before) = &changes.replaces
            && !self.active_plans(now.uptime).contains_key(before)
        {
            return Err(ProposeError::NoSuchPlan);
        }
        self.work_out(now, incident, changes)
    }

    /// How a plan came about that this node confirmed in this tenure.
    pub fn changes_of(&self, plan: &PlanId) -> Option<&(Incident, Changes)> {
        self.changed.made.get(plan)
    }

    /// Ends each plan that has a successor which every sign has confirmed. If one has not in time,
    /// the plan before stays as well: the stricter of the two shows (spec 034, A4 and A5).
    pub(super) fn finish_changes(&mut self, now: Now) {
        let mut finished = Vec::new();
        for (plan, (before, operator)) in &self.changed.replacing {
            let late = self.plans.get(plan).is_none_or(|sent| sent.timed_out);
            match self.plan_status(plan) {
                Some(PlanStatus::Applied) => {
                    finished.push((plan.clone(), before.clone(), Some(operator.clone())));
                }
                _ if late => finished.push((plan.clone(), before.clone(), None)),
                _ => {}
            }
        }
        for (plan, before, operator) in finished {
            self.changed.replacing.remove(&plan);
            let Some(operator) = operator else {
                warn!(%plan, %before, "a changed plan did not reach every sign");
                self.alarms.push(Alarm::ChangeIncomplete { plan, before });
                continue;
            };
            // If it is not known any more, there is nothing left of it.
            if let Ok(sent) = self.on_behalf_of(&operator, |core| core.clear(now, &before)) {
                info!(%plan, %before, "a plan took the place of another");
                self.dispatches.extend(sent);
                self.alarms.push(Alarm::PlanReplaced { plan, before });
            }
        }
    }
}
