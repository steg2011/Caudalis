use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Conflict, Incident, PlanEvent, PlanState, PlanValues, Proposal, step};
use caudalis_lease::{StoreReply, StoreRequest};
use caudalis_proto::field::{CommandAck, OutputValue, PlanClaim, StateReport};
use caudalis_proto::{DeviceId, Now, PlanId, Uptime};
use tracing::{info, warn};

use crate::{
    CommandDesk, CommandId, CommandStatus, Commander, Dispatch, LiveState, NotInControl, Order,
    STALE_AFTER,
};

/// Settings of the core.
#[derive(Clone, Copy, Debug)]
pub struct SiteConfig {
    /// How long the signs of a plan have to acknowledge before the operator is told
    /// (INV-19).
    pub plan_timeout: Duration,
}

/// Names one proposal on one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProposalId(u64);

/// A proposal was not confirmed. Nothing was sent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfirmError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// There is no such proposal, or it has been confirmed already.
    #[error("no such proposal")]
    Unknown,
    /// It would not change any sign, so there is nothing to put in force.
    #[error("the proposal uses no signs")]
    Empty,
    /// The road, the plans in force or the signs it uses or avoids have changed since.
    #[error("the proposal is out of date")]
    Outdated,
    /// It contradicts itself or another plan, and the operator has not accepted that.
    #[error("the proposal has conflicts that were not accepted")]
    Conflicts(Vec<Conflict>),
}

/// A plan was not cleared. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClearError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// No device is known to have a claim of this plan.
    #[error("no such plan")]
    Unknown,
}

/// How far a plan, or its removal, has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanStatus {
    /// Some signs have not answered yet.
    Sending,
    /// Every sign has done it.
    Applied,
    /// These signs have refused, or had not answered when the command expired.
    PartiallyApplied(BTreeSet<DeviceId>),
}

/// Something an operator must be told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Alarm {
    /// These signs have not confirmed the plan in time (INV-19).
    NotAcknowledged {
        /// The plan.
        plan: PlanId,
        /// The signs.
        devices: BTreeSet<DeviceId>,
    },
    /// A sign refused its part of a plan, when it was told or later (INV-14).
    Rejected {
        /// The plan.
        plan: PlanId,
        /// The sign.
        device: DeviceId,
        /// Why.
        reason: String,
    },
    /// A sign had confirmed the plan and no longer shows it. It is dark or silent, in the
    /// hands of somebody at the cabinet, or has dropped the plan. The operator should ask
    /// for a new proposal (ADR 0007).
    SignLost {
        /// The plan.
        plan: PlanId,
        /// The sign.
        device: DeviceId,
    },
    /// A sign the plan was computed around works again. It may show a higher limit than its
    /// neighbours, so the operator should ask for a new proposal.
    SkippedSignReturned {
        /// The plan.
        plan: PlanId,
        /// The sign.
        device: DeviceId,
    },
}

/// What this node last sent for one plan.
#[derive(Clone, Debug)]
struct SentPlan {
    /// True once the operator has cleared it. The commands are then releases.
    clearing: bool,
    values: PlanValues,
    /// Signs it was computed around that have not come back.
    skipped: BTreeSet<DeviceId>,
    sent_at: Uptime,
    commands: Vec<CommandId>,
    /// Signs that do not do as they confirmed, or that nobody told. The operator knows.
    astray: BTreeSet<DeviceId>,
    /// The timeout has passed, and the operator was told if need be.
    timed_out: bool,
}

/// One node's core: what it may command, what it knows, and what it proposes.
#[derive(Clone, Debug)]
pub struct SiteCore {
    config: SiteConfig,
    commander: Commander,
    live: LiveState,
    planner: PlanState,
    proposals: BTreeMap<ProposalId, Proposal>,
    last_proposal: u64,
    last_plan: u64,
    /// Plans sent in this tenure.
    plans: BTreeMap<PlanId, SentPlan>,
    /// Refusals now on the road that the operator knows of.
    refusals: BTreeSet<(PlanId, DeviceId)>,
    alarms: Vec<Alarm>,
}

impl SiteCore {
    /// Starts knowing the road and nothing else.
    pub fn new(config: SiteConfig, commander: Commander, planner: PlanState) -> Self {
        Self {
            config,
            commander,
            live: LiveState::default(),
            planner,
            proposals: BTreeMap::new(),
            last_proposal: 0,
            last_plan: 0,
            plans: BTreeMap::new(),
            refusals: BTreeSet::new(),
            alarms: Vec::new(),
        }
    }

    /// The right to command and the commands sent.
    pub fn commander(&self) -> &Commander {
        &self.commander
    }

    /// What the field processors have reported.
    pub fn live(&self) -> &LiveState {
        &self.live
    }

    /// Takes a report from a field processor.
    pub fn on_report(&mut self, now: Uptime, report: &StateReport) {
        self.live.on_report(now, report);
    }

    /// Passes on an operator's command for one device. No value empties the operator slot.
    pub fn command(
        &mut self,
        now: Now,
        device: &DeviceId,
        value: Option<OutputValue>,
    ) -> Result<Dispatch, NotInControl> {
        self.commander.issue(now, device, Order::operator(value))
    }

    /// Passes on a control algorithm's command. No value empties the algorithm slot.
    pub fn algorithm_command(
        &mut self,
        now: Now,
        device: &DeviceId,
        value: Option<OutputValue>,
    ) -> Result<Dispatch, NotInControl> {
        self.commander.issue(now, device, Order::algorithm(value))
    }

    /// Replaces the road model. Plans already confirmed are not touched (INV-18).
    pub fn load_road(&mut self, road: caudalis_control::RoadModel) {
        self.plan_event(PlanEvent::Road(road));
    }

    /// Works out a response to an incident, whether a person or a detector reported it.
    ///
    /// Nothing is sent. Only [`SiteCore::confirm`] does that, and only an operator may call
    /// it (INV-32). An earlier proposal for the same incident is withdrawn.
    pub fn propose(&mut self, now: Now, incident: Incident) -> Option<(ProposalId, &Proposal)> {
        self.proposals
            .retain(|_, old| old.incident.id != incident.id);
        self.plan_event(PlanEvent::Active(self.active_plans(now.uptime)));
        self.plan_event(PlanEvent::Unavailable(self.unavailable(now.uptime)));
        let proposal = self.plan_event(PlanEvent::Incident(incident)).pop()?;
        self.last_proposal += 1;
        let id = ProposalId(self.last_proposal);
        Some((id, self.proposals.entry(id).or_insert(proposal)))
    }

    /// Puts a proposal in force: gives it a plan ID and returns all of its commands, to be
    /// sent together (INV-19). They carry exactly the values the operator saw (INV-18).
    pub fn confirm(
        &mut self,
        now: Now,
        id: ProposalId,
        accept_conflicts: bool,
    ) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        let epoch = self.commander.authority(now.uptime).ok_or(NotInControl)?;
        let proposal = self.proposals.get(&id).ok_or(ConfirmError::Unknown)?;
        let usable = |device| self.live.available(now.uptime, device);
        if proposal.active != self.active_plans(now.uptime)
            || proposal.road_version != self.planner.road.version
            || !proposal.devices.keys().all(usable)
            || proposal.skipped.iter().any(usable)
        {
            return Err(ConfirmError::Outdated);
        }
        if proposal.devices.is_empty() {
            return Err(ConfirmError::Empty);
        }
        if !proposal.conflicts.is_empty() && !accept_conflicts {
            return Err(ConfirmError::Conflicts(proposal.conflicts.clone()));
        }
        let Some(proposal) = self.proposals.remove(&id) else {
            return Err(ConfirmError::Unknown);
        };
        self.last_plan += 1;
        let plan = PlanId::new(format!("{epoch}-{}", self.last_plan));
        info!(%plan, epoch, incident = %proposal.incident.id, road_version = proposal.road_version, "plan confirmed");
        let mut values = PlanValues::new();
        let mut orders = Vec::new();
        for (device, proposed) in proposal.devices {
            let claim = PlanClaim {
                plan_id: plan.as_str().to_owned(),
                priority: proposal.priority,
                distance_m: proposed.distance_m,
            };
            values.insert(device.clone(), proposed.value.clone());
            orders.push((device, Order::plan(claim, Some(proposed.value))));
        }
        let skipped = proposal.skipped;
        let dispatches = self.send_plan(now, &plan, false, values, skipped, orders)?;
        Ok((plan, dispatches))
    }

    /// Takes a plan off the road. Works for a plan that another node confirmed too, from
    /// the claims the field processors report.
    pub fn clear(&mut self, now: Now, plan: &PlanId) -> Result<Vec<Dispatch>, ClearError> {
        self.commander.authority(now.uptime).ok_or(NotInControl)?;
        let mut devices = self.live.devices_of(plan);
        if let Some(sent) = self.plans.get(plan) {
            devices.extend(sent.commands.iter().map(|id| id.device.clone()));
        }
        if devices.is_empty() {
            return Err(ClearError::Unknown);
        }
        info!(%plan, "plan cleared");
        let claim = PlanClaim {
            plan_id: plan.as_str().to_owned(),
            ..PlanClaim::default()
        };
        let orders = devices.into_iter();
        let orders = orders.map(|device| (device, Order::plan(claim.clone(), None)));
        let (values, skipped) = Default::default();
        Ok(self.send_plan(now, plan, true, values, skipped, orders.collect())?)
    }

    fn send_plan(
        &mut self,
        now: Now,
        plan: &PlanId,
        clearing: bool,
        values: PlanValues,
        skipped: BTreeSet<DeviceId>,
        orders: Vec<(DeviceId, Order)>,
    ) -> Result<Vec<Dispatch>, NotInControl> {
        let issue = |(device, order)| self.commander.issue(now, &device, order);
        let dispatches: Vec<_> = orders.into_iter().map(issue).collect::<Result<_, _>>()?;
        let sent = SentPlan {
            clearing,
            values,
            skipped,
            sent_at: now.uptime,
            commands: dispatches
                .iter()
                .map(|d| CommandId::of(&d.command))
                .collect(),
            astray: BTreeSet::new(),
            timed_out: false,
        };
        self.plans.insert(plan.clone(), sent);
        Ok(dispatches)
    }

    /// How far a plan sent by this node in this tenure has got.
    pub fn plan_status(&self, plan: &PlanId) -> Option<PlanStatus> {
        self.plans.get(plan).map(|sent| self.status(sent))
    }

    fn status(&self, plan: &SentPlan) -> PlanStatus {
        let mut pending = false;
        let mut missing = plan.astray.clone();
        for (id, status) in self.statuses(plan) {
            match status {
                Some(CommandStatus::Applied) => {}
                Some(CommandStatus::Pending { .. }) => pending = true,
                _ => {
                    missing.insert(id.device.clone());
                }
            }
        }
        match (missing.is_empty(), pending) {
            (false, _) => PlanStatus::PartiallyApplied(missing),
            (true, true) => PlanStatus::Sending,
            (true, false) => PlanStatus::Applied,
        }
    }

    fn statuses<'a>(
        &'a self,
        plan: &'a SentPlan,
    ) -> impl Iterator<Item = (&'a CommandId, Option<&'a CommandStatus>)> {
        let sent = self.commander.desk().map(CommandDesk::sent);
        let status = move |id| sent.and_then(|sent| sent.get(id));
        plan.commands.iter().map(move |id| (id, status(id)))
    }

    /// The plans now in force.
    ///
    /// The field processors decide (ADR 0005). This node's own commands count only until
    /// the reports have had time to catch up with them.
    pub fn active_plans(&self, now: Uptime) -> BTreeMap<PlanId, PlanValues> {
        let mut active = self.live.plans();
        for (id, plan) in &self.plans {
            if now.since(plan.sent_at) >= STALE_AFTER {
                continue;
            }
            if !plan.clearing {
                let values = active.entry(id.clone()).or_default();
                values.extend(plan.values.clone());
            } else if let Some(values) = active.get_mut(id) {
                // Only the signs that have confirmed. There may be others.
                for (command, status) in self.statuses(plan) {
                    if status == Some(&CommandStatus::Applied) {
                        values.remove(&command.device);
                    }
                }
                if values.is_empty() {
                    active.remove(id);
                }
            }
        }
        active
    }

    fn unavailable(&self, now: Uptime) -> BTreeSet<DeviceId> {
        let corridors = self.planner.road.corridors.values();
        let gantries = corridors.flat_map(|c| &c.gantries);
        gantries
            .flat_map(|g| g.speed.iter().chain(g.lanes.values()).chain(&g.message))
            .filter(|device| !self.live.available(now, device))
            .cloned()
            .collect()
    }

    fn plan_event(&mut self, event: PlanEvent) -> Vec<Proposal> {
        let (planner, proposals) = step(std::mem::take(&mut self.planner), event);
        self.planner = planner;
        proposals
    }

    /// Takes a reply to a command.
    pub fn on_ack(&mut self, ack: &CommandAck) {
        if !matches!(self.commander.on_ack(ack), Some(CommandStatus::Refused(_))) {
            return;
        }
        // The plan is looked up here. An older field processor does not name it.
        let command = CommandId {
            device: DeviceId::new(&ack.device_id),
            epoch: ack.epoch,
            sequence: ack.sequence,
        };
        let mut plans = self.plans.iter();
        if let Some((plan, _)) = plans.find(|(_, plan)| plan.commands.contains(&command)) {
            let result = ack.result();
            self.alarms.push(Alarm::Rejected {
                plan: plan.clone(),
                device: command.device,
                reason: format!("{result:?}: {}", ack.detail),
            });
        }
    }

    /// Does what is due. Returns the next request for the lease store.
    pub fn on_tick(&mut self, now: Now) -> Option<StoreRequest> {
        let request = self.commander.on_tick(now);
        let due = |plan: &SentPlan| {
            !plan.timed_out && now.uptime.since(plan.sent_at) >= self.config.plan_timeout
        };
        let late: Vec<_> = self.plans.iter().filter(|(_, p)| due(p)).collect();
        let late: Vec<_> = late
            .into_iter()
            .map(|(id, plan)| (id.clone(), self.unconfirmed(plan)))
            .collect();
        for (plan, devices) in late {
            if let Some(sent) = self.plans.get_mut(&plan) {
                sent.timed_out = true;
            }
            self.not_acknowledged(plan, devices);
        }
        self.watch_refusals(now.uptime);
        self.watch_signs(now.uptime);
        for (id, plan) in &mut self.plans {
            let returned: Vec<_> = plan
                .skipped
                .iter()
                .filter(|device| self.live.available(now.uptime, device))
                .cloned()
                .collect();
            for device in returned {
                plan.skipped.remove(&device);
                warn!(plan = %id, %device, "a skipped sign works again");
                let plan = id.clone();
                self.alarms
                    .push(Alarm::SkippedSignReturned { plan, device });
            }
        }
        request
    }

    /// INV-14: tells of every claim that a sign accepted and its controller then refused.
    fn watch_refusals(&mut self, now: Uptime) {
        let mut refusals = BTreeSet::new();
        if self.commander.authority(now).is_some() {
            for (device, report) in self.live.devices() {
                let Some(refusal) = report.refusal.as_ref().filter(|r| !r.plan_id.is_empty())
                else {
                    continue;
                };
                let (plan, device) = (PlanId::new(&refusal.plan_id), device.clone());
                let refused = (plan.clone(), device.clone());
                if !self.refusals.contains(&refused) {
                    let reason = refusal.reason.clone();
                    warn!(%plan, %device, reason, "a sign cannot show its plan");
                    self.alarms.push(Alarm::Rejected {
                        plan,
                        device,
                        reason,
                    });
                }
                refusals.insert(refused);
            }
        }
        self.refusals = refusals;
    }

    /// Compares what the signs confirmed with what they do. A sign may fail, or let go of a
    /// plan because both sites were out of its reach (INV-16). A plan may turn out to be on a
    /// sign that was not told to drop it.
    fn watch_signs(&mut self, now: Uptime) {
        if self.plans.is_empty() {
            return;
        }
        let claims = self.live.plans();
        let mut lost = Vec::new();
        let mut leftover = Vec::new();
        let mut changed = Vec::new();
        for (id, plan) in &self.plans {
            // Reports may still be on their way.
            let settled = now.since(plan.sent_at) >= STALE_AFTER;
            let claimed = |device: &DeviceId| {
                let values = claims.get(id);
                values.is_some_and(|values| values.contains_key(device))
            };
            let mut astray = BTreeSet::new();
            if plan.clearing {
                let told = |device: &DeviceId| plan.commands.iter().any(|c| c.device == *device);
                let holders = claims.get(id).into_iter().flat_map(BTreeMap::keys);
                let holders = holders.filter(|d| self.live.heard(now, d));
                astray.extend(holders.filter(|d| settled || !told(d)).cloned());
                let new = astray.difference(&plan.astray).cloned();
                leftover.push((id.clone(), new.collect()));
            } else if plan.timed_out {
                for (command, status) in self.statuses(plan) {
                    let device = &command.device;
                    let refused = self.refusals.contains(&(id.clone(), device.clone()));
                    let dropped = settled && !claimed(device);
                    let gone = !self.live.available(now, device) || dropped;
                    // The others were in the alarm when the plan timed out.
                    if status == Some(&CommandStatus::Applied) && (gone || refused) {
                        astray.insert(device.clone());
                        if gone && !plan.astray.contains(device) {
                            lost.push((id.clone(), device.clone()));
                        }
                    }
                }
            }
            if astray != plan.astray {
                changed.push((id.clone(), astray));
            }
        }
        for (id, astray) in changed {
            if let Some(plan) = self.plans.get_mut(&id) {
                plan.astray = astray;
            }
        }
        for (plan, device) in lost {
            warn!(%plan, %device, "a sign no longer shows its plan");
            self.alarms.push(Alarm::SignLost { plan, device });
        }
        for (plan, devices) in leftover {
            self.not_acknowledged(plan, devices);
        }
    }

    fn unconfirmed(&self, plan: &SentPlan) -> BTreeSet<DeviceId> {
        self.statuses(plan)
            .filter(|(_, status)| *status != Some(&CommandStatus::Applied))
            .map(|(id, _)| id.device.clone())
            .collect()
    }

    fn not_acknowledged(&mut self, plan: PlanId, devices: BTreeSet<DeviceId>) {
        if !devices.is_empty() {
            warn!(%plan, ?devices, "plan not acknowledged");
            self.alarms.push(Alarm::NotAcknowledged { plan, devices });
        }
    }

    /// Takes a reply from the lease store.
    ///
    /// Returns the desk of a tenure that has ended, with what was known of its commands. An
    /// operator is told at once about a plan that was still unconfirmed, because no later
    /// reply can be matched to it.
    pub fn on_store_reply(&mut self, now: Uptime, reply: &StoreReply) -> Option<CommandDesk> {
        let unconfirmed: Vec<_> = self
            .plans
            .iter()
            .filter(|(_, plan)| !plan.timed_out)
            .map(|(id, plan)| (id.clone(), self.unconfirmed(plan)))
            .collect();
        let ended = self.commander.on_store_reply(now, reply)?;
        self.plans.clear();
        for (plan, devices) in unconfirmed {
            self.not_acknowledged(plan, devices);
        }
        Some(ended)
    }

    /// Takes the alarms raised since the last call.
    pub fn take_alarms(&mut self) -> Vec<Alarm> {
        std::mem::take(&mut self.alarms)
    }
}
