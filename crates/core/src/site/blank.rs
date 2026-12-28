//! Keeps signs blank while nobody knows what they should show, and no longer (ADR 0013). Tells a sign again that a plan has
//! ended, if it was out of reach when it was told (spec 047).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::field::{OutputValue, PlanClaim};
use caudalis_proto::{DeviceId, Now, PlanId};
use tracing::info;

use super::SiteCore;
use crate::projection::plan_entity;
use crate::{CommandDesk, CommandId, CommandStatus, FORGET_AFTER, LogStore, Order, STALE_AFTER};

/// How long to wait for a report that shows that something was done, before asking again. Field
/// processors report everything that often.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// The same after a refusal. One of the previous release knows no blank, and its answer will not
/// change until it is upgraded.
const ASK_AGAIN_REFUSED: Duration = FORGET_AFTER;

/// What a device is to be told.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fix {
    /// This plan does not know the device: show blank, unless another plan knows it.
    Blank(PlanId),
    /// The plan is over, and the device still has its part of it.
    Forget(PlanId),
    /// Nothing is missing.
    ShowDefault,
}

impl Fix {
    fn order(&self) -> Order {
        let claim = |plan: &PlanId| PlanClaim {
            plan_id: plan.as_str().to_owned(),
            ..PlanClaim::default()
        };
        match self {
            Self::Blank(plan) => Order::plan(claim(plan), Some(OutputValue::blank())),
            Self::Forget(plan) => Order::plan(claim(plan), None),
            Self::ShowDefault => Order::show_default(),
        }
    }
}

impl<S: LogStore> SiteCore<S> {
    /// INV-33: tells the devices that need it, unless they were told a moment ago. The reports
    /// show who needs it, so a command that is lost is sent again.
    pub(super) fn keep_blank(&mut self, now: Now) {
        let needed = self.needed(now);
        let Some(tenure) = &mut self.tenure else {
            return;
        };
        let asked = &mut tenure.asked;
        asked.retain(|_, (at, _)| now.uptime.since(*at) < ASK_AGAIN_REFUSED);
        for (device, fix) in needed {
            let key = (device, fix);
            if let Some((at, command)) = asked.get(&key) {
                let status = self.commander.desk().map(CommandDesk::sent);
                let status = status.and_then(|sent| sent.get(command));
                let refused = matches!(status, Some(CommandStatus::Refused(_)));
                if refused || now.uptime.since(*at) < ASK_AGAIN {
                    continue;
                }
            }
            let (device, fix) = &key;
            let Ok(dispatch) = self.commander.issue(now, device, fix.order()) else {
                return;
            };
            info!(%device, ?fix, "device told what to show while nothing else is wanted");
            asked.insert(key, (now.uptime, CommandId::of(&dispatch.command)));
            self.dispatches.push(dispatch);
        }
    }

    fn needed(&self, now: Now) -> Vec<(DeviceId, Fix)> {
        let logged = self.projection();
        let (plans, overrides) = (logged.plans(), logged.overrides());
        // For each device, the plans in force that name it, and whether they skipped it.
        let mut named: BTreeMap<DeviceId, Vec<(&PlanId, bool)>> = BTreeMap::new();
        for (id, plan) in &plans {
            let signs = plan.signs.iter().map(|sign| (&sign.device_id, false));
            let skipped = plan.skipped.iter().map(|device| (device, true));
            for (device, skipped) in signs.chain(skipped) {
                let device = named.entry(DeviceId::new(device)).or_default();
                device.push((id, skipped));
            }
        }
        // Before that, the log and the road may not have been compared.
        let checked = self.tenure.as_ref().is_some_and(|tenure| tenure.checked);
        let mut needed = Vec::new();
        for (device, report) in self.live.devices() {
            if !self.live.heard(now.uptime, device) {
                continue;
            }
            let Some(slots) = &report.slots else {
                continue;
            };
            let mut claimed = BTreeSet::new();
            for plan in &slots.plans {
                let Some(claim) = &plan.claim else { continue };
                let id = PlanId::new(&claim.plan_id);
                let blank = plan.value.as_ref().is_some_and(OutputValue::is_blank);
                let ended = logged.is_deleted(&plan_entity(&id));
                let over = if blank {
                    ended || (checked && !plans.contains_key(&id) && !self.plans.contains_key(&id))
                } else {
                    // One that nobody ended is in force, even if the log does not know it (ADR 0005). And the
                    // first word that it has ended may still be on its way.
                    ended && self.is_settled(now, device, &id)
                };
                if over {
                    needed.push((device.clone(), Fix::Forget(id.clone())));
                }
                claimed.insert(id);
            }
            let named = named.get(device).into_iter().flatten();
            let lacking: Vec<_> = named.filter(|(plan, _)| !claimed.contains(*plan)).collect();
            for (plan, skipped) in &lacking {
                let lost = || checked && slots.unknown && self.is_settled(now, device, plan);
                if self.may_set(device) && (*skipped || lost()) {
                    needed.push((device.clone(), Fix::Blank((*plan).clone())));
                }
            }
            // The log is about to be corrected, and the operator told.
            let overridden = overrides.contains_key(device) && slots.operator.is_none();
            let settled = self.live.heard_since(now.uptime, device, self.settled_at());
            if slots.unknown && checked && settled && lacking.is_empty() && !overridden {
                needed.push((device.clone(), Fix::ShowDefault));
            }
        }
        needed
    }

    /// Whether what a device reports shows all that it was ever told about a plan.
    fn is_settled(&self, now: Now, device: &DeviceId, plan: &PlanId) -> bool {
        let sent_at = self.plans.get(plan).map(|sent| sent.sent_at);
        let recent = sent_at.is_some_and(|at| now.uptime.since(at) < STALE_AFTER);
        let since = sent_at.map_or(self.settled_at(), |at| self.carried_out(at));
        !recent && self.live.heard_since(now.uptime, device, since)
    }
}
