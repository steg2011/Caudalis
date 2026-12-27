mod blank;
mod change;
mod detected;
mod hold;
mod standing;
mod told;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{
    Changes, Conflict, Incident, PROVISIONAL_SPEED_RULES, PlanEvent, PlanState, PlanValues,
    Proposal, RoadModel, SpeedRules, Warning, step,
};
use caudalis_lease::{StoreReply, StoreRequest};
use caudalis_proto::control::SpeedLimit;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, CommandAck, OutputValue, PlanClaim, StateReport};
use caudalis_proto::log::event::Change;
use caudalis_proto::log::peer_message::Body;
use caudalis_proto::log::{
    Comparison, Deletion, Event, Overridden, Override, PeerMessage, Plan, Standing, StandingRoad,
};
use caudalis_proto::manage::field_order::What;
use caudalis_proto::manage::{FieldOrder, FieldOrderAnswer, MachineReport};
use caudalis_proto::share::HoldAnswer;
use caudalis_proto::sign::SignLink;
use caudalis_proto::{
    CorridorId, DeviceId, EventId, FieldProcessorId, IncidentId, NodeId, Now, PlanId, SiteId,
    Uptime,
};
use tracing::{error, info, warn};

pub use hold::Placed;
pub use told::Told;

use crate::journal::{corridor_of, incident_event, plan_event, sign};
use crate::projection::{incident_entity, override_entity, plan_entity};
use crate::shadow::Shadow;
use crate::{
    CommandDesk, CommandId, CommandStatus, Commander, Detectors, Dispatch, FORGET_AFTER, Gate,
    HoldTimes, Holders, LiveState, LogStore, Machines, NotInControl, Order, OrderError, Probe,
    Projection, Question, Replica, STALE_AFTER, ShadowCounts, gate, order_text,
};

/// The default of `plan_timeout` (ADR 0016).
pub const PLAN_TIMEOUT: Duration = Duration::from_secs(5);

/// PROVISIONAL (ADR 0016). How many steps the gate asks for: an hour.
pub const PROVISIONAL_SHADOW_STEPS: u64 = 360;

/// Settings of the core.
#[derive(Clone, Debug)]
pub struct SiteConfig {
    /// How long the signs of a plan have to acknowledge before the operator is told
    /// (INV-19).
    pub plan_timeout: Duration,
    /// How often the active node compares the event log with the road.
    pub reconcile_every: Duration,
    /// How long a handover may take to begin before it is called off (INV-28).
    pub handover_timeout: Duration,
    /// The settings of queue protection, which runs in shadow.
    pub speed_rules: SpeedRules,
    /// What this build is called. Nodes count for each release apart how they compare with it
    /// (ADR 0011).
    pub release: String,
    /// How many steps have to agree before control goes to something newer (ADR 0011).
    pub shadow_steps: u64,
    /// How long the right to a shared device lasts, and when it goes home (ADR 0022).
    pub hold: HoldTimes,
    /// This installation is for development (ADR 0010).
    pub lab: bool,
}

impl Default for SiteConfig {
    fn default() -> Self {
        Self {
            plan_timeout: PLAN_TIMEOUT,
            reconcile_every: Duration::from_secs(5),
            handover_timeout: Duration::from_millis(500),
            speed_rules: PROVISIONAL_SPEED_RULES,
            release: env!("CARGO_PKG_VERSION").to_owned(),
            shadow_steps: PROVISIONAL_SHADOW_STEPS,
            hold: HoldTimes::default(),
            lab: false,
        }
    }
}

/// Names one proposal on one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProposalId(pub u64);

/// Nothing was proposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProposeError {
    /// This node is still catching up with the others (INV-24).
    #[error("this node is not ready")]
    NotReady,
    /// The incident was closed, and its ID cannot be used again (INV-22).
    #[error("the incident is closed")]
    Closed,
    /// The plan that it should replace is not in force.
    #[error("the plan to change is not in force any more")]
    NoSuchPlan,
}

/// Control stays where it is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandoverError {
    /// This node may not command, so it has nothing to hand over.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// No node at that site can take over now.
    #[error("no node at that site is ready")]
    NotReady,
    /// What is there is newer, and has not shown that it does the same (ADR 0011).
    #[error("{}", .0.join("; "))]
    Shut(Vec<String>),
    /// What is there does something else. Only an override with a reason goes past this (ADR 0015).
    #[error("{}", .0.join("; "))]
    Differs(Vec<String>),
}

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
    /// The incident has been closed, perhaps at another node.
    #[error("the incident is closed")]
    Closed,
    /// It contradicts itself or another plan, and the operator has not accepted that.
    #[error("the proposal has conflicts that were not accepted")]
    Conflicts(Vec<Conflict>),
    /// The road has no signs for all that it calls for, and the operator has not overridden that
    /// (spec 032).
    #[error("the proposal has warnings that were not overridden")]
    Warnings(Vec<Warning>),
}

/// A plan was not cleared, or an incident not closed. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClearError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// There is none.
    #[error("no such plan or incident")]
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

/// The command was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// The device is on nobody's road any more, or moves to another field processor.
    #[error("this sign has left the road or moves to another cabinet: it can only be released")]
    OffTheRoad,
}

/// The probe was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// The road model names no canary.
    #[error("this version of the road has no canary")]
    NoCanary,
}

/// What the canary always shows.
const CANARY: &str = "CANARY";

/// Where a node has its road model from (spec 011).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoadSource {
    /// The assignment in the database that brought it, or 0 for the file of the installation.
    pub assignment: u64,
    /// The number of its version in the database, or 0 for the file of the installation. The
    /// file has a number of its own, which says nothing here.
    pub version: u64,
    /// The version that the other site is to run, as far as this node knows.
    pub other_site: u64,
    /// It has worked for long enough, so the node will not go back by itself.
    pub settled: bool,
    /// Signs that have left the road, or their field processor, and that somebody may still hold.
    /// They can be released, but not set.
    pub kept: BTreeSet<DeviceId>,
    /// Every sign that some node may have on its road. `None` if all of them can be set.
    pub signs: Option<BTreeSet<DeviceId>>,
    /// The version that the node should run instead, and why it does not.
    pub missed: Option<(u64, String)>,
    /// That is only because its turn has not come: its site is in control.
    pub waits: bool,
}

/// Why a node leaves a version of the road that is staged at its site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    /// Its site is in control.
    InControl,
    /// It has not heard yet which site is.
    Unknown,
}

/// Something an operator must be told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Alarm {
    /// These signs have not confirmed the plan, or its removal, in time (INV-19). After a
    /// takeover: they do not show what the event log says they should.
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
    /// An event could not be processed and was set aside (INV-25).
    EventSetAside {
        /// The event.
        event: EventId,
        /// Why.
        reason: String,
    },
    /// Two nodes made different pictures from the same events (INV-23). It is repaired, but
    /// it should not have happened.
    Drift {
        /// Where they differed.
        corridor: CorridorId,
    },
    /// This node's release gives other results than the active node's, from the same
    /// measurements. The newer of the two must not take control (ADR 0011). Which is wrong
    /// is for people to find out.
    ShadowMismatch {
        /// Where.
        corridor: CorridorId,
        /// The round in which it was found.
        round: u64,
    },
    /// Nothing reaches this node, not even its own messages: its bus server has failed. If
    /// it was in control it has given that up.
    BusLost,
    /// The lease store is of a lab and this node is not, or the other way round. It never
    /// takes control (ADR 0010).
    WrongInstallation,
    /// This node does not run the version of the road that it should (spec 011).
    RoadRefused {
        /// The version it should run.
        version: u64,
        /// Why it does not.
        problem: String,
    },
    /// This node cannot save events. If it stops, those that no other node has are lost.
    LogDiskFailed,
    /// A sign refused what an operator asked of it, when it was told. The event log says what
    /// was asked.
    OverrideRefused {
        /// The sign.
        device: DeviceId,
        /// Why.
        reason: String,
    },
    /// A device did not hold what the event log said an operator had set. The log now says
    /// what the device holds.
    OverrideDiffers {
        /// The device.
        device: DeviceId,
    },
    /// Control could not be handed over. It has stayed here, unless the lease was lost.
    HandoverFailed {
        /// The site it should have gone to.
        to: SiteId,
    },
    /// This device refuses what this node commands, because it has seen a higher epoch, although
    /// this node is in control. The lease store has forgotten that epoch (spec 018, A5), or the
    /// field processor does not tell the truth.
    EpochRefused {
        /// The first device that did.
        device: DeviceId,
        /// The epoch it refused.
        epoch: u64,
    },
    /// An operator put a plan in force in spite of its warnings (spec 032, A5).
    WarningsOverridden {
        /// The plan.
        plan: PlanId,
        /// Who did. Empty if nobody knows.
        operator: String,
        /// Why, in the operator's words.
        reason: String,
        /// The warnings.
        warnings: Vec<Warning>,
    },
    /// A plan has taken the place of another, which is off the road (spec 034, A4). No fault: every
    /// operator should know.
    PlanReplaced {
        /// The plan now in force.
        plan: PlanId,
        /// The one that is gone.
        before: PlanId,
    },
    /// A changed plan did not reach every sign, or this node lost control meanwhile. The plan before
    /// is still in force as well, and the stricter of the two shows (spec 034, A5).
    ChangeIncomplete {
        /// The changed plan.
        plan: PlanId,
        /// The one that it should have replaced.
        before: PlanId,
    },
    /// An administrator has given an order to the manager of a field processor (spec 041, A8). No
    /// fault: every operator should know.
    FieldOrdered {
        /// The field processor.
        field: FieldProcessorId,
        /// Who did.
        operator: String,
        /// What they want of it, such as "restart agent".
        what: String,
    },
    /// Something is wrong (spec 044). Only the node in control says so, or any if there is none.
    Began {
        /// What.
        detail: String,
        /// The plan, or nothing.
        plan: String,
        /// The devices.
        devices: Vec<String>,
    },
    /// That is over.
    Ended {
        /// What it was.
        detail: String,
        /// The plan, or nothing.
        plan: String,
        /// The devices.
        devices: Vec<String>,
    },
    /// An operator has seen alarms (spec 044). No fault: it goes into the history.
    Acknowledged {
        /// Who has.
        operator: String,
        /// Which alarms, by their keys.
        what: String,
    },
    /// These devices are on this field processor now, and were on another (ADR 0022). No fault of the
    /// signs, but something may be wrong with the field processor that had them.
    DevicesMoved {
        /// The field processor that has them now.
        to: FieldProcessorId,
        /// The devices.
        devices: BTreeSet<DeviceId>,
    },
    /// No field processor drives these devices, and none can take them: the others are full, off or not
    /// configured for them (ADR 0022).
    NoHolder {
        /// The devices.
        devices: BTreeSet<DeviceId>,
    },
}

impl Alarm {
    /// Every kind there is.
    pub const KINDS: [&'static str; 24] = [
        "not_acknowledged",
        "rejected",
        "sign_lost",
        "skipped_sign_returned",
        "event_set_aside",
        "drift",
        "shadow_mismatch",
        "bus_lost",
        "wrong_installation",
        "road_refused",
        "log_disk_failed",
        "override_refused",
        "override_differs",
        "handover_failed",
        "epoch_refused",
        "warnings_overridden",
        "plan_replaced",
        "change_incomplete",
        "field_ordered",
        "began",
        "ended",
        "acknowledged",
        "devices_moved",
        "no_holder",
    ];

    /// What kind it is, for programs. Operators and the metrics call it that.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NotAcknowledged { .. } => "not_acknowledged",
            Self::Rejected { .. } => "rejected",
            Self::SignLost { .. } => "sign_lost",
            Self::SkippedSignReturned { .. } => "skipped_sign_returned",
            Self::EventSetAside { .. } => "event_set_aside",
            Self::Drift { .. } => "drift",
            Self::ShadowMismatch { .. } => "shadow_mismatch",
            Self::BusLost => "bus_lost",
            Self::WrongInstallation => "wrong_installation",
            Self::RoadRefused { .. } => "road_refused",
            Self::LogDiskFailed => "log_disk_failed",
            Self::OverrideRefused { .. } => "override_refused",
            Self::OverrideDiffers { .. } => "override_differs",
            Self::HandoverFailed { .. } => "handover_failed",
            Self::EpochRefused { .. } => "epoch_refused",
            Self::WarningsOverridden { .. } => "warnings_overridden",
            Self::PlanReplaced { .. } => "plan_replaced",
            Self::ChangeIncomplete { .. } => "change_incomplete",
            Self::FieldOrdered { .. } => "field_ordered",
            Self::Began { .. } => "began",
            Self::Ended { .. } => "ended",
            Self::Acknowledged { .. } => "acknowledged",
            Self::DevicesMoved { .. } => "devices_moved",
            Self::NoHolder { .. } => "no_holder",
        }
    }
}

/// What this node last sent for one plan.
#[derive(Clone, Debug)]
struct SentPlan {
    /// True once the operator has cleared it. The commands are then releases.
    clearing: bool,
    values: PlanValues,
    sent_at: Uptime,
    commands: Vec<CommandId>,
    /// Signs that do not do as they confirmed, or that nobody told. The operator knows.
    astray: BTreeSet<DeviceId>,
    /// The timeout has passed, and the operator was told if need be.
    timed_out: bool,
}

/// How long a report may take to arrive. One that comes this long after a command has expired
/// shows whether the command was carried out.
const REPORT_DELAY: Duration = Duration::from_secs(1);

/// How often to compare what the signs report with the plans.
const WATCH_EVERY: Duration = Duration::from_millis(200);

/// What a node has done since it took control.
#[derive(Clone, Debug)]
struct Tenure {
    /// From then on, reports show everything that earlier holders sent.
    settled_at: Uptime,
    /// When to compare the event log with the road next.
    reconcile_at: Uptime,
    /// Signs that were missing from a plan the first time have been reported.
    checked: bool,
    /// Signs that do not follow a plan of an earlier tenure. The operator knows.
    astray: BTreeSet<(PlanId, DeviceId)>,
    /// Signs that came back into use, or still hold a cleared plan, already reported.
    told: BTreeSet<(PlanId, DeviceId)>,
    /// When an operator last commanded each device, and the command if it set something. A sign
    /// cannot refuse a release, only what the release uncovers.
    overridden: BTreeMap<DeviceId, (Uptime, Option<CommandId>)>,
    /// Where control is about to go, and since when.
    handover: Option<(SiteId, Uptime)>,
    /// A device has refused its epoch. The operator knows.
    refused: bool,
    /// When a device was last told what to show while nothing else is wanted, and by which command.
    asked: BTreeMap<(DeviceId, blank::Fix), (Uptime, CommandId)>,
}

/// One node's core: what it may command, what it knows, and what it proposes.
#[derive(Clone, Debug)]
pub struct SiteCore<S> {
    config: SiteConfig,
    commander: Commander,
    live: LiveState,
    replica: Replica<S>,
    planner: PlanState,
    shadow: Shadow,
    proposals: BTreeMap<ProposalId, Proposal>,
    last_proposal: u64,
    /// This proposal and those before it were made for another road.
    outdated: u64,
    last_plan: u64,
    /// Plans sent in this tenure.
    plans: BTreeMap<PlanId, SentPlan>,
    changed: change::ChangedPlans,
    tenure: Option<Tenure>,
    /// Who is acting. Empty unless an operator is.
    operator: String,
    /// Desks of tenures that have ended.
    ended: Vec<CommandDesk>,
    /// Refusals now on the road that the operator knows of.
    refusals: BTreeSet<(PlanId, DeviceId)>,
    /// When to compare the plans with the signs next.
    watch_at: Uptime,
    alarms: Vec<Alarm>,
    /// Commands that this node decided on by itself.
    dispatches: Vec<Dispatch>,
    road_source: RoadSource,
    machines: Machines,
    holders: Holders,
    /// What each sign is, and who said so last.
    links: BTreeMap<DeviceId, (FieldProcessorId, SignLink)>,
    /// What field processors may drive, not sent yet.
    answers: Vec<HoldAnswer>,
    /// When to look for devices without a holder next.
    unplaced_at: Uptime,
    noticed: standing::Noticed,
    detectors: Detectors,
}

impl<S: LogStore> SiteCore<S> {
    /// Starts knowing the road, what is in its copy of the event log, and nothing else.
    pub fn new(
        config: SiteConfig,
        commander: Commander,
        replica: Replica<S>,
        planner: PlanState,
    ) -> Self {
        let mut core = Self {
            holders: Holders::new(config.hold),
            links: BTreeMap::new(),
            answers: Vec::new(),
            unplaced_at: Uptime::default(),
            noticed: standing::Noticed::default(),
            detectors: Detectors::default(),
            shadow: Shadow::new(config.speed_rules.clone(), config.release.clone()),
            config,
            commander,
            live: LiveState::new(replica.started_at()),
            replica,
            planner,
            proposals: BTreeMap::new(),
            last_proposal: 0,
            outdated: 0,
            last_plan: 0,
            plans: BTreeMap::new(),
            changed: change::ChangedPlans::default(),
            tenure: None,
            ended: Vec::new(),
            refusals: BTreeSet::new(),
            watch_at: Uptime::default(),
            alarms: Vec::new(),
            dispatches: Vec::new(),
            road_source: RoadSource::default(),
            machines: Machines::default(),
            operator: String::new(),
        };
        // It may answer another node before its first tick.
        let standing = core.standing();
        core.replica.tell_standing(standing);
        core
    }

    /// Does something for an operator, whose name goes into the events that this causes.
    pub fn on_behalf_of<T>(&mut self, operator: &str, action: impl FnOnce(&mut Self) -> T) -> T {
        operator.clone_into(&mut self.operator);
        let result = action(self);
        self.operator.clear();
        result
    }

    /// Whether this node may command now, and is not about to hand over.
    pub fn in_control(&self, now: Uptime) -> Option<u64> {
        self.authority(now).ok()
    }

    /// Whether the road model has this device, or a field processor has reported it.
    pub fn knows(&self, device: &DeviceId) -> bool {
        corridor_of(&self.planner.road, device).is_some() || self.live.device(device).is_some()
    }

    /// The road model that proposals are made from.
    pub fn road(&self) -> &RoadModel {
        &self.planner.road
    }

    /// The right to command and the commands sent.
    pub fn commander(&self) -> &Commander {
        &self.commander
    }

    /// What the field processors have reported.
    pub fn live(&self) -> &LiveState {
        &self.live
    }

    /// This node's copy of the event log.
    pub fn replica(&self) -> &Replica<S> {
        &self.replica
    }

    /// The same, for tests that damage it.
    pub fn replica_mut(&mut self) -> &mut Replica<S> {
        &mut self.replica
    }

    /// The incidents, plans and overrides that exist.
    pub fn projection(&self) -> &Projection {
        self.replica.projection()
    }

    /// Takes a message from another core node.
    pub fn on_peer(&mut self, now: Uptime, message: &PeerMessage) {
        let active = self.commander.authority(now).is_some();
        self.replica.on_message(now, message, active);
        if matches!(message.body, Some(Body::Hashes(_))) {
            // Only the node in control sends these.
            self.noticed.control_at = now;
        }
        if let Some(Body::SpeedStep(step)) = &message.body
            && self.replica.knows(&message.node_id)
            && self.shadow.compare(&self.planner.road, step)
        {
            self.alarms.push(Alarm::ShadowMismatch {
                corridor: CorridorId::new(&step.corridor),
                round: step.round,
            });
        }
    }

    /// Takes the messages for other core nodes.
    pub fn take_messages(&mut self) -> Vec<(NodeId, PeerMessage)> {
        self.replica.take_messages()
    }

    /// The limits that queue protection would set now. It runs in shadow.
    pub fn shadow_limits(&self, corridor: &CorridorId) -> &[SpeedLimit] {
        self.shadow.limits(corridor)
    }

    /// How this node's algorithms compare with those of an active node of that release.
    pub fn shadow_counts(&self, release: &str) -> ShadowCounts {
        self.shadow.counts(&self.planner.road, release)
    }

    /// The releases that this node has been compared with.
    pub fn shadow_releases(&self) -> impl Iterator<Item = &str> {
        self.shadow.releases()
    }

    /// What this build is called.
    pub fn release(&self) -> &str {
        &self.config.release
    }

    /// Whether this node serves operators: it is in control, or it has caught up (INV-24).
    pub fn serves(&self, now: Uptime) -> bool {
        self.in_control(now).is_some() || self.replica().ready()
    }

    /// Whether this installation is for development.
    pub fn lab(&self) -> bool {
        self.config.lab
    }

    /// Runs the algorithms on what has been measured. The active node has the others repeat
    /// each step.
    fn run_shadow(&mut self, now: Now, active: bool) {
        let steps = self.shadow.on_tick(now.wall, &self.planner.road);
        if active {
            for step in steps {
                self.replica.send_to_all(&Body::SpeedStep(step));
            }
        }
    }

    /// The epoch to act under, unless control is about to go elsewhere.
    fn authority(&self, now: Uptime) -> Result<u64, NotInControl> {
        let leaving = self.tenure.as_ref().is_none_or(|t| t.handover.is_some());
        let epoch = self.commander.authority(now).ok_or(NotInControl)?;
        if leaving {
            Err(NotInControl)
        } else {
            Ok(epoch)
        }
    }

    /// Writes an event under the present epoch.
    fn write(&mut self, now: Now, epoch: u64, corridor: &str, entity: String, change: Change) {
        let event = Event {
            entity_id: entity,
            corridor: corridor.to_owned(),
            node: self.replica.node().as_str().to_owned(),
            at_ms: now.wall.as_millis(),
            change: Some(change),
            operator: self.operator.clone(),
        };
        if let Err(error) = self.replica.write(epoch, &event) {
            // The command itself has gone out. The road will be compared with the log.
            error!(%error, epoch, entity = event.entity_id, "event not written");
        }
    }

    fn delete(&mut self, now: Now, epoch: u64, corridor: &str, entity: String, reason: &str) {
        let reason = reason.to_owned();
        let deletion = Change::Deletion(Deletion { reason });
        self.write(now, epoch, corridor, entity, deletion);
    }

    fn corridor_of(&self, device: &DeviceId) -> String {
        let corridor = corridor_of(&self.planner.road, device);
        corridor.map(|c| c.as_str().to_owned()).unwrap_or_default()
    }

    /// Records what the operator slot of a device holds now, in place of what was there.
    fn write_override(
        &mut self,
        now: Now,
        epoch: u64,
        device: &DeviceId,
        value: Option<OutputValue>,
    ) {
        let corridor = self.corridor_of(device);
        let mut old = self.projection().overrides();
        let old = old.remove(device).unwrap_or_default().into_iter();
        for entity in old.map(|(id, _)| id.to_owned()).collect::<Vec<_>>() {
            self.delete(now, epoch, &corridor, entity, "replaced or released");
        }
        if value.is_some() {
            let entity = override_entity(device, self.replica.next_event(epoch));
            let device_id = device.as_str().to_owned();
            let set = Override { device_id, value };
            self.write(now, epoch, &corridor, entity, Change::Override(set));
        }
    }

    /// Takes a report from a field processor.
    pub fn on_report(&mut self, now: Uptime, report: &StateReport) {
        self.live.on_report(now, report);
    }

    /// The field processors as machines (spec 041).
    pub fn machines(&self) -> &Machines {
        &self.machines
    }

    /// Takes what the manager of a field processor says of its machine.
    pub fn on_machine_report(&mut self, now: Uptime, report: MachineReport) {
        self.machines.on_report(now, report);
    }

    /// Takes what came of an order to a manager.
    pub fn on_order_answer(&mut self, answer: &FieldOrderAnswer) {
        self.machines.on_answer(answer);
    }

    /// Gives an order to the manager of a field processor. Returns its ID.
    pub fn order_field(
        &mut self,
        now: Now,
        field: &FieldProcessorId,
        what: What,
    ) -> Result<String, OrderError> {
        self.authority(now.uptime)?;
        let node = self.replica.node();
        let names = format!("{node}-{}", self.replica.started_at().as_millis());
        let text = order_text(Some(&what));
        let id = self
            .machines
            .order(now, &names, &self.operator, field, what)?;
        self.alarms.push(Alarm::FieldOrdered {
            field: field.clone(),
            operator: self.operator.clone(),
            what: text,
        });
        Ok(id)
    }

    /// Takes the orders for managers. Every node of both sites passes them on.
    pub fn take_orders(&mut self) -> Vec<FieldOrder> {
        self.machines.take_orders()
    }

    /// Whether an operator may set this device. One that has left the road can only be released:
    /// nodes that know that nobody holds it have forgotten the way (spec 011, A8).
    pub fn may_set(&self, device: &DeviceId) -> bool {
        let source = &self.road_source;
        let signs = source.signs.as_ref();
        signs.is_none_or(|signs| signs.contains(device))
            && !source.kept.contains(device)
            && self.planner.road.canary.as_ref() != Some(device)
    }

    /// Passes on an operator's command for one device. No value empties the operator slot.
    pub fn command(
        &mut self,
        now: Now,
        device: &DeviceId,
        value: Option<OutputValue>,
    ) -> Result<Dispatch, CommandError> {
        let epoch = self.authority(now.uptime)?;
        if value.is_some() && !self.may_set(device) {
            return Err(CommandError::OffTheRoad);
        }
        let order = Order::operator(value.clone());
        let dispatch = self.commander.issue(now, device, order)?;
        if let Some(tenure) = &mut self.tenure {
            let command = CommandId {
                device: device.clone(),
                epoch: dispatch.command.epoch(),
                sequence: dispatch.command.sequence(),
            };
            let sent = (now.uptime, value.is_some().then_some(command));
            tenure.overridden.insert(device.clone(), sent);
        }
        self.write_override(now, epoch, device, value);
        Ok(dispatch)
    }

    /// Passes on a control algorithm's command. No value empties the algorithm slot. This
    /// is no operator event, so it is not logged.
    pub fn algorithm_command(
        &mut self,
        now: Now,
        device: &DeviceId,
        value: Option<OutputValue>,
    ) -> Result<Dispatch, NotInControl> {
        self.authority(now.uptime)?;
        self.commander.issue(now, device, Order::algorithm(value))
    }

    /// Sends the canary a command that changes nothing (spec 013). No operator event, so it is not
    /// logged. The desk knows the answers.
    pub fn probe(&mut self, now: Now) -> Result<Dispatch, ProbeError> {
        self.authority(now.uptime)?;
        let canary = self.planner.road.canary.as_ref();
        let canary = canary.ok_or(ProbeError::NoCanary)?;
        let order = Order::algorithm(Some(Value::Text(CANARY.to_owned()).into()));
        Ok(self.commander.probe(now, canary, order)?)
    }

    /// What is known of a probe, and whether that is all: the canary has answered through every
    /// site.
    pub fn probed(&self, id: &CommandId) -> Option<(&Probe, bool)> {
        let probes = self.commander.desk()?.probes();
        let probe = probes.iter().find(|probe| probe.id == *id)?;
        let mut sites = self.replica.roads().map(|(site, _)| site);
        let ours = self.commander.lease().site();
        let all = probe.ways.contains(ours) && sites.all(|site| probe.ways.contains(site));
        Some((probe, probe.applied && all))
    }

    /// Replaces the road model. Plans already confirmed are not touched (INV-18). Proposals
    /// that are open cannot be confirmed any more.
    ///
    /// The gateway must keep the way to every sign that the last road had: see
    /// [`let_go`](Self::let_go).
    pub fn load_road(&mut self, road: RoadModel) {
        self.outdated = self.last_proposal;
        self.shadow.on_road(&self.planner.road, &road);
        self.detectors.keep(&road);
        self.plan_event(PlanEvent::Road(road));
    }

    /// Where the road comes from, and why it is not another one. Tells operators if that is
    /// new.
    pub fn tell_road(&mut self, source: RoadSource) {
        if let Some((version, problem)) = &source.missed
            && self.road_source.missed != source.missed
        {
            self.alarms.push(Alarm::RoadRefused {
                version: *version,
                problem: problem.clone(),
            });
        }
        self.replica
            .tell_road(source.settled.then_some(source.assignment));
        self.road_source = source;
    }

    /// Where the road comes from.
    pub fn road_source(&self) -> &RoadSource {
        &self.road_source
    }

    /// Which of these signs nobody has to reach any more, although a road had them on which this
    /// node or another may have set them (spec 011, A8). `kept` says which field processor each
    /// one is on, and whether the present road has it on another. `assigned` is the assignment
    /// that each site is to run.
    ///
    /// Not hearing of a sign says nothing about it. It is let go of only if its field processor
    /// has said that nobody holds it, and no node can set it any more.
    pub fn let_go<'a>(
        &self,
        now: Uptime,
        kept: impl IntoIterator<Item = (&'a DeviceId, bool)>,
        assigned: &BTreeMap<SiteId, u64>,
    ) -> BTreeSet<DeviceId> {
        if !self.replica.ready() {
            return BTreeSet::new();
        }
        let mut others = self.replica.roads();
        let done = others.all(|(site, runs)| runs.is_some() && runs == assigned.get(site).copied());
        let active = self.active_plans(now);
        let logged = self.projection();
        let (plans, overrides) = (logged.plans(), logged.overrides());
        let wanted = |sign: &DeviceId| {
            let mut plans = plans.values().flat_map(|plan| &plan.signs);
            overrides.contains_key(sign)
                || active.values().any(|plan| plan.contains_key(sign))
                || plans.any(|s| s.device_id == sign.as_str())
        };
        let free = |sign: &DeviceId, moved: bool| {
            // An operator who wants it back releases it, and then the event log has nothing.
            if wanted(sign) {
                return false;
            }
            // Its new field processor cannot be told anything as long as the old one counts. A node
            // in repair must not make that last.
            if moved && self.live.silent_for(now, sign) >= FORGET_AFTER {
                return true;
            }
            let slots = self.live.device(sign).and_then(|r| r.slots.as_ref());
            let holds = slots.is_none_or(|slots| {
                slots.operator.is_some() || !slots.plans.is_empty() || slots.algorithm.is_some()
            });
            done && self.live.heard_since(now, sign, Uptime::default()) && !holds
        };
        kept.into_iter()
            .filter(|(sign, moved)| free(sign, *moved))
            .map(|(sign, _)| sign.clone())
            .collect()
    }

    /// Whether this node may take a version of the road that only its own site is to run. Such a
    /// version goes live by a handover, whose gate asks for evidence (ADR 0011), and not because
    /// control has come here already.
    pub fn may_take_staged(&self) -> Result<(), Staged> {
        let lease = self.commander.lease();
        match lease.last_site() {
            Some(site) if site == lease.site() => Err(Staged::InControl),
            Some(_) => Ok(()),
            None => Err(Staged::Unknown),
        }
    }

    /// Works out a response to an incident, whether a person or a detector reported it.
    ///
    /// Nothing is sent. Only [`SiteCore::confirm`] does that, and only an operator may call
    /// it (INV-32). An earlier proposal for the same incident is withdrawn.
    ///
    /// The active node also records the incident.
    pub fn propose(
        &mut self,
        now: Now,
        incident: Incident,
    ) -> Result<(ProposalId, &Proposal), ProposeError> {
        self.work_out(now, incident, Changes::default())
    }

    fn work_out(
        &mut self,
        now: Now,
        incident: Incident,
        changes: Changes,
    ) -> Result<(ProposalId, &Proposal), ProposeError> {
        let authority = self.authority(now.uptime);
        if authority.is_err() && !self.replica.ready() {
            return Err(ProposeError::NotReady);
        }
        if self.is_closed(&incident.id) {
            return Err(ProposeError::Closed);
        }
        if let Ok(epoch) = authority
            && changes.replaces.is_none()
        {
            self.write_incident(now, epoch, &incident);
        }
        self.proposals
            .retain(|_, old| old.incident.id != incident.id);
        self.plan_event(PlanEvent::Active(self.active_plans(now.uptime)));
        self.plan_event(PlanEvent::Unavailable(self.unavailable(now.uptime)));
        self.plan_event(PlanEvent::Blank(self.blank(now.uptime)));
        let mut proposals = self.plan_event(PlanEvent::Changed(incident, changes));
        // An incident always gives one proposal, if only an empty one.
        let proposal = proposals.pop().ok_or(ProposeError::Closed)?;
        self.last_proposal += 1;
        let id = ProposalId(self.last_proposal);
        Ok((id, self.proposals.entry(id).or_insert(proposal)))
    }

    fn is_closed(&self, incident: &IncidentId) -> bool {
        self.projection().is_deleted(&incident_entity(incident))
    }

    /// Records an incident, unless the log has it just so.
    fn write_incident(&mut self, now: Now, epoch: u64, incident: &Incident) {
        let event = incident_event(incident);
        if self.projection().incident(&incident.id) != Some(&event) {
            let entity = incident_entity(&incident.id);
            let corridor = incident.corridor.as_str();
            self.write(now, epoch, corridor, entity, Change::Incident(event));
        }
    }

    /// A proposal that has neither been confirmed nor withdrawn.
    pub fn proposal(&self, id: ProposalId) -> Option<&Proposal> {
        self.proposals.get(&id)
    }

    /// Closes an incident for good. Plans made for it stay until they are cleared.
    pub fn close_incident(&mut self, now: Now, id: &IncidentId) -> Result<(), ClearError> {
        let epoch = self.authority(now.uptime)?;
        if self.projection().incident(id).is_none() {
            return Err(ClearError::Unknown);
        }
        self.proposals.retain(|_, old| old.incident.id != *id);
        let entity = incident_entity(id);
        let corridor = self.projection().corridor_of(&entity).unwrap_or_default();
        let corridor = corridor.to_owned();
        self.delete(now, epoch, &corridor, entity, "closed");
        Ok(())
    }

    /// Puts a proposal in force: gives it a plan ID and returns all of its commands, to be
    /// sent together (INV-19). They carry exactly the values the operator saw (INV-18).
    ///
    /// One with warnings is refused. [`SiteCore::confirm_anyway`] is for those.
    pub fn confirm(
        &mut self,
        now: Now,
        id: ProposalId,
        accept_conflicts: bool,
    ) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        self.put_in_force(now, id, accept_conflicts, None)
    }

    /// The same for an operator who has seen the warnings of the proposal and wants it all the
    /// same, for this reason. Everybody is told, if there were any (spec 032, A5).
    pub fn confirm_anyway(
        &mut self,
        now: Now,
        id: ProposalId,
        accept_conflicts: bool,
        reason: &str,
    ) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        self.put_in_force(now, id, accept_conflicts, Some(reason))
    }

    fn put_in_force(
        &mut self,
        now: Now,
        id: ProposalId,
        accept_conflicts: bool,
        override_reason: Option<&str>,
    ) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        let epoch = self.authority(now.uptime)?;
        let proposal = self.proposals.get(&id).ok_or(ConfirmError::Unknown)?;
        if self.is_closed(&proposal.incident.id) {
            return Err(ConfirmError::Closed);
        }
        let usable = |device| self.available(now.uptime, device);
        if proposal.active != self.active_plans(now.uptime)
            || proposal.blank != self.blank(now.uptime)
            || id.0 <= self.outdated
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
        if !proposal.warnings.is_empty() && override_reason.is_none() {
            return Err(ConfirmError::Warnings(proposal.warnings.clone()));
        }
        let Some(proposal) = self.proposals.remove(&id) else {
            return Err(ConfirmError::Unknown);
        };
        self.last_plan += 1;
        let plan = PlanId::new(format!("{epoch}-{}", self.last_plan));
        info!(%plan, epoch, incident = %proposal.incident.id, road_version = proposal.road_version, "plan confirmed");
        let mut values = PlanValues::new();
        let mut orders = Vec::new();
        let mut signs = Vec::new();
        for (device, proposed) in &proposal.devices {
            let claim = PlanClaim {
                plan_id: plan.as_str().to_owned(),
                priority: proposal.priority,
                distance_m: proposed.distance_m,
            };
            let value = proposed.value.clone();
            values.insert(device.clone(), value.clone());
            signs.push(sign(device, claim.clone(), value.clone()));
            orders.push((device.clone(), Order::plan(claim, Some(value))));
        }
        let dispatches = self.send_plan(now, &plan, false, values, orders)?;
        self.changed.confirmed(&plan, &proposal, &self.operator);
        // A standby may have made the proposal, and could not record the incident then. That of a plan
        // in force is recorded only now.
        self.write_incident(now, epoch, &proposal.incident);
        if let Some(reason) = override_reason.filter(|_| !proposal.warnings.is_empty()) {
            warn!(%plan, epoch, operator = self.operator, reason, warnings = ?proposal.warnings, "warnings overridden");
            self.alarms.push(Alarm::WarningsOverridden {
                plan: plan.clone(),
                operator: self.operator.clone(),
                reason: reason.to_owned(),
                warnings: proposal.warnings.clone(),
            });
        }
        let change = Change::Plan(plan_event(&plan, &proposal, signs));
        let corridor = proposal.incident.corridor.as_str();
        self.write(now, epoch, corridor, plan_entity(&plan), change);
        Ok((plan, dispatches))
    }

    /// Takes a plan off the road. Works for a plan that another node confirmed too, from
    /// the event log and the claims the field processors report.
    pub fn clear(&mut self, now: Now, plan: &PlanId) -> Result<Vec<Dispatch>, ClearError> {
        let epoch = self.authority(now.uptime)?;
        let entity = plan_entity(plan);
        let mut devices = self.live.devices_of(plan);
        let known = self.projection().plans().get(plan).copied().cloned();
        let signs = known.iter().flat_map(|plan| &plan.signs);
        devices.extend(signs.map(|sign| DeviceId::new(&sign.device_id)));
        if let Some(sent) = self.plans.get(plan) {
            devices.extend(sent.commands.iter().map(|id| id.device.clone()));
        }
        if devices.is_empty() && known.is_none() {
            return Err(ClearError::Unknown);
        }
        info!(%plan, epoch, "plan cleared");
        self.changed.cleared(plan);
        if !self.projection().is_deleted(&entity) {
            let corridor = match self.projection().corridor_of(&entity) {
                Some(corridor) => corridor.to_owned(),
                None => devices
                    .first()
                    .map(|d| self.corridor_of(d))
                    .unwrap_or_default(),
            };
            self.delete(now, epoch, &corridor, entity, "cleared");
        }
        let claim = PlanClaim {
            plan_id: plan.as_str().to_owned(),
            ..PlanClaim::default()
        };
        let orders = devices.into_iter();
        let orders = orders.map(|device| (device, Order::plan(claim.clone(), None)));
        Ok(self.send_plan(now, plan, true, PlanValues::new(), orders.collect())?)
    }

    fn send_plan(
        &mut self,
        now: Now,
        plan: &PlanId,
        clearing: bool,
        values: PlanValues,
        orders: Vec<(DeviceId, Order)>,
    ) -> Result<Vec<Dispatch>, NotInControl> {
        let issue = |(device, order)| self.commander.issue(now, &device, order);
        let dispatches: Vec<_> = orders.into_iter().map(issue).collect::<Result<_, _>>()?;
        let sent = SentPlan {
            clearing,
            values,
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
        let signs = self.planner.road.signs();
        signs
            .filter(|device| !self.available(now, device))
            .cloned()
            .collect()
    }

    /// The signs that a plan in force skipped, or that have lost their part of one, and that none
    /// sets.
    fn blank(&self, now: Uptime) -> BTreeSet<DeviceId> {
        let plans = self.replica.projection().plans();
        let skipped = plans.values().flat_map(|plan| &plan.skipped);
        let mut blank: BTreeSet<_> = skipped.map(DeviceId::new).collect();
        blank.extend(self.live.blank());
        let set = self.active_plans(now);
        blank.retain(|sign| !set.values().any(|values| values.contains_key(sign)));
        blank
    }

    fn plan_event(&mut self, event: PlanEvent) -> Vec<Proposal> {
        let (planner, proposals) = step(std::mem::take(&mut self.planner), event);
        self.planner = planner;
        proposals
    }

    /// Takes a reply to a command.
    pub fn on_ack(&mut self, now: Uptime, ack: &CommandAck) {
        // Whoever has a higher epoch has it from a later holder, and there is none.
        if ack.result() == AckResult::StaleEpoch
            && self.commander.authority(now) == Some(ack.epoch)
            && let Some(tenure) = self.tenure.as_mut().filter(|tenure| !tenure.refused)
        {
            tenure.refused = true;
            self.alarms.push(Alarm::EpochRefused {
                device: DeviceId::new(&ack.device_id),
                epoch: ack.epoch,
            });
        }
        let (result, device) = (ack.result(), DeviceId::new(&ack.device_id));
        if result == AckResult::UnknownDevice && self.holders.is_shared(&device) {
            // This one has no right to it now. It may have a moment later, when the command comes again,
            // or another one has carried it out already. So this says nothing of the command.
            return;
        }
        if !matches!(self.commander.on_ack(ack), Some(CommandStatus::Refused(_))) {
            return;
        }
        // The plan is looked up here. An older field processor does not name it.
        let command = CommandId::of_ack(ack);
        let mut plans = self.plans.iter();
        if let Some((plan, _)) = plans.find(|(_, plan)| plan.commands.contains(&command)) {
            let result = ack.result();
            self.alarms.push(Alarm::Rejected {
                plan: plan.clone(),
                device: command.device,
                reason: format!("{result:?}: {}", ack.detail),
            });
            return;
        }
        let latest = self.tenure.as_ref();
        let latest = latest.and_then(|t| t.overridden.get(&command.device));
        if latest.is_some_and(|(_, latest)| latest.as_ref() == Some(&command)) {
            self.alarms.push(Alarm::OverrideRefused {
                device: command.device,
                reason: format!("{:?}: {}", ack.result(), ack.detail),
            });
        }
    }

    /// What this node runs, and what it has found by repeating the steps of others.
    fn standing(&self) -> Standing {
        let comparisons = self.shadow.releases().map(|release| {
            let counts = self.shadow_counts(release);
            let names = |ids: &BTreeSet<CorridorId>| ids.iter().map(ToString::to_string).collect();
            Comparison {
                release: release.to_owned(),
                compared: counts.compared,
                mismatched: counts.mismatched,
                agreed: counts.agreed,
                apart: counts.apart,
                changed: names(&counts.changed),
                quiet: counts.quiet,
                no_detectors: counts.no_detectors,
                differed: names(&counts.differed),
                blind: counts.blind,
            }
        });
        let source = &self.road_source;
        let (wanted, problem) = source.missed.clone().unwrap_or_default();
        Standing {
            release: self.config.release.clone(),
            comparisons: comparisons.collect(),
            road: Some(StandingRoad {
                version: self.planner.road.version,
                assignment: source.assignment,
                wanted,
                problem,
                other_site: source.other_site,
                file: source.version == 0,
            }),
        }
    }

    /// Whether control may go to a site, from what its nodes have said just now (ADR 0011).
    pub fn gate(&self, now: Uptime, to: &SiteId) -> Gate {
        gate(&Question {
            active: self.replica.node(),
            standing: &self.standing(),
            to,
            there: &self.replica.standings(now, to),
            steps: self.config.shadow_steps,
        })
    }

    /// How many steps the gate asks for.
    pub fn shadow_steps(&self) -> u64 {
        self.config.shadow_steps
    }

    /// Hands control over to a site (INV-28), if the gate is open.
    ///
    /// With a reason, it goes there even if the algorithms there give other results (ADR 0015).
    /// That holds for this one time. Returns what has been overridden, if anything has, which
    /// belongs in the audit log.
    ///
    /// This node stops commanding at once. It releases the lease as soon as a node there
    /// has the whole event log. If that takes too long it carries on and raises an alarm.
    pub fn hand_over(
        &mut self,
        now: Uptime,
        to: &SiteId,
        reason: Option<&str>,
    ) -> Result<Option<Overridden>, HandoverError> {
        self.authority(now)?;
        if !self.replica.can_take_over(now, to, false) {
            return Err(HandoverError::NotReady);
        }
        let gate = self.gate(now, to);
        if !gate.shut.is_empty() {
            let reasons = gate.shut.into_iter().chain(gate.mismatches);
            return Err(HandoverError::Shut(reasons.collect()));
        }
        let overridden = match (gate.mismatches.is_empty(), reason) {
            (true, _) => None,
            (false, None) => return Err(HandoverError::Differs(gate.mismatches)),
            (false, Some(reason)) => Some(Overridden {
                reason: reason.to_owned(),
                release_from: self.config.release.clone(),
                release_to: gate.release,
                corridors: gate.corridors.into_iter().collect(),
            }),
        };
        if let Some(Overridden {
            reason, corridors, ..
        }) = &overridden
        {
            warn!(%to, reason, ?corridors, "the gate is overridden");
        }
        info!(%to, "handing over");
        if let Some(tenure) = &mut self.tenure {
            tenure.handover = Some((to.clone(), now));
        }
        Ok(overridden)
    }

    /// Leaves control to somebody who hears what happens (spec 005, A18).
    fn give_up(&mut self, now: Uptime) {
        let unconfirmed = self.all_unconfirmed();
        // Its neighbour first, then anybody.
        let site = self.commander.lease().site().clone();
        if let Some(desk) = self.commander.release(now, site) {
            self.end_tenure(desk, unconfirmed);
        }
    }

    fn continue_handover(&mut self, now: Uptime) {
        let tenure = self.tenure.as_mut();
        let Some((to, since)) = tenure.and_then(|t| t.handover.clone()) else {
            return;
        };
        if self.replica.can_take_over(now, &to, true) {
            let unconfirmed = self.all_unconfirmed();
            if let Some(desk) = self.commander.release(now, to) {
                if let Some(tenure) = &mut self.tenure {
                    tenure.handover = None;
                }
                self.end_tenure(desk, unconfirmed);
            }
        } else if now.since(since) >= self.config.handover_timeout {
            warn!(%to, "handover called off");
            if let Some(tenure) = &mut self.tenure {
                tenure.handover = None;
            }
            self.alarms.push(Alarm::HandoverFailed { to });
        }
    }

    /// Does what is due. Returns the next request for the lease store.
    pub fn on_tick(&mut self, now: Now) -> Option<StoreRequest> {
        let authority = self.commander.authority(now.uptime);
        if self.replica.status_due(now.uptime) {
            let standing = self.standing();
            self.replica.tell_standing(standing);
        }
        self.replica.on_tick(now.uptime, authority.is_some());
        if self.replica.deaf() {
            self.give_up(now.uptime);
        }
        let authority = self.commander.authority(now.uptime);
        self.run_shadow(now, authority.is_some());
        self.continue_handover(now.uptime);
        self.commander.has_seen(self.replica.extent().newest());
        let request = self.commander.on_tick(now, self.replica.ready());
        self.look_for_unplaced(now.uptime);
        self.look_for_wrong(now);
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
        let watch = now.uptime >= self.watch_at;
        if watch {
            self.watch_at = now.uptime + WATCH_EVERY;
            self.watch_refusals(now.uptime);
            self.watch_signs(now.uptime);
        }
        if let Ok(epoch) = self.authority(now.uptime) {
            self.finish_changes(now);
            self.find_returned_signs(now.uptime);
            let due = |tenure: &Tenure| now.uptime >= tenure.reconcile_at;
            if self.tenure.as_ref().is_some_and(due) {
                self.reconcile(now, epoch);
            }
            if watch {
                self.keep_blank(now);
            }
        }
        request
    }

    fn find_returned_signs(&mut self, now: Uptime) {
        let mut returned = Vec::new();
        for (id, plan) in self.replica.projection().plans() {
            let skipped = plan.skipped.iter().map(DeviceId::new);
            let back = skipped.filter(|device| self.live.available(now, device));
            returned.extend(back.map(|device| (id.clone(), device)));
        }
        for (plan, device) in returned {
            if self.tell_once(&plan, &device) {
                warn!(%plan, %device, "a skipped sign works again");
                self.alarms
                    .push(Alarm::SkippedSignReturned { plan, device });
            }
        }
    }

    /// Returns true the first time in this tenure.
    fn tell_once(&mut self, plan: &PlanId, device: &DeviceId) -> bool {
        let tenure = self.tenure.as_mut();
        tenure.is_some_and(|t| t.told.insert((plan.clone(), device.clone())))
    }

    /// Makes the event log agree with the road, which is right (ADR 0005, ADR 0008), and
    /// tells the operator where plans did not arrive.
    fn reconcile(&mut self, now: Now, epoch: u64) {
        let Some(tenure) = &mut self.tenure else {
            return;
        };
        tenure.reconcile_at = now.uptime + self.config.reconcile_every;
        let first = !std::mem::replace(&mut tenure.checked, true);
        self.reconcile_plans(now, epoch, first);
        self.reconcile_overrides(now, epoch);
    }

    fn reconcile_plans(&mut self, now: Now, epoch: u64, first: bool) {
        // Commands and reports may still be on their way.
        let recent = |plan: &PlanId| {
            let sent = self.plans.get(plan);
            sent.is_some_and(|sent| now.uptime.since(sent.sent_at) < STALE_AFTER)
        };
        let mut claims: BTreeMap<PlanId, BTreeMap<DeviceId, _>> = BTreeMap::new();
        for (device, report) in self.live.devices() {
            for plan in report.slots.iter().flat_map(|slots| &slots.plans) {
                let blank = plan.value.as_ref().is_some_and(OutputValue::is_blank);
                if let Some(claim) = plan.claim.as_ref().filter(|_| !blank) {
                    let id = PlanId::new(&claim.plan_id);
                    let signs = claims.entry(id).or_default();
                    signs.insert(device.clone(), plan.clone());
                }
            }
        }
        let settled_at = self.settled_at();
        let known = self.projection().plans();
        let mut gone = Vec::new();
        let mut incomplete = Vec::new();
        for (id, plan) in known.iter().filter(|(id, _)| !recent(id)) {
            let signs = plan.signs.iter().map(|s| DeviceId::new(&s.device_id));
            let signs: BTreeSet<_> = signs.collect();
            let holders = claims.get(id);
            let sent_at = self
                .plans
                .get(id)
                .map(|sent| self.carried_out(sent.sent_at));
            let since = sent_at.unwrap_or(settled_at);
            let heard = |d| self.live.heard_since(now.uptime, d, since);
            if holders.is_none() && signs.iter().all(heard) {
                gone.push((id.clone(), signs));
            } else {
                let holds = |device: &DeviceId| holders.is_some_and(|h| h.contains_key(device));
                let lacking = signs.into_iter().filter(|device| !holds(device));
                incomplete.push((id.clone(), lacking.collect::<BTreeSet<_>>()));
            }
        }
        let mut lost = Vec::new();
        let mut leftover = Vec::new();
        for (id, signs) in claims.iter().filter(|(id, _)| !recent(id)) {
            let heard = signs.keys().filter(|d| self.live.heard(now.uptime, d));
            if self.plans.contains_key(id) {
                // Watched all the time.
            } else if self.projection().is_deleted(&plan_entity(id)) {
                leftover.extend(heard.map(|device| (id.clone(), device.clone())));
            } else if !known.contains_key(id) && heard.count() > 0 {
                let sign = |(device, claim): (&DeviceId, &_)| {
                    let (device_id, claim) =
                        (device.as_str().to_owned(), Some(Clone::clone(claim)));
                    caudalis_proto::log::PlanSign { device_id, claim }
                };
                let plan = Plan {
                    plan_id: id.as_str().to_owned(),
                    signs: signs.iter().map(sign).collect(),
                    recovered: true,
                    ..Plan::default()
                };
                lost.push((id.clone(), plan));
            }
        }
        for (plan, mut signs) in gone {
            info!(%plan, epoch, "no sign holds this plan any more");
            // The operator knows of some, and of all that were told in this tenure.
            if let Some(tenure) = &self.tenure {
                signs.retain(|d| !tenure.astray.contains(&(plan.clone(), d.clone())));
            }
            if !self.plans.contains_key(&plan) {
                self.not_acknowledged(plan.clone(), signs);
            }
            let entity = plan_entity(&plan);
            let corridor = self.projection().corridor_of(&entity).unwrap_or_default();
            let corridor = corridor.to_owned();
            self.delete(now, epoch, &corridor, entity, "no sign holds it");
        }
        for (id, plan) in lost {
            warn!(plan = %id, epoch, "a plan on the road was not in the event log");
            let first = plan.signs.first().map(|s| DeviceId::new(&s.device_id));
            let corridor = first.map(|d| self.corridor_of(&d)).unwrap_or_default();
            let change = Change::Plan(plan);
            self.write(now, epoch, &corridor, plan_entity(&id), change);
        }
        if first {
            for (plan, devices) in incomplete {
                let astray = devices.iter().map(|device| (plan.clone(), device.clone()));
                if let Some(tenure) = &mut self.tenure {
                    tenure.astray.extend(astray);
                }
                self.not_acknowledged(plan, devices);
            }
        }
        let mut signs: BTreeMap<PlanId, BTreeSet<DeviceId>> = BTreeMap::new();
        for (plan, device) in leftover {
            if self.tell_once(&plan, &device) {
                signs.entry(plan).or_default().insert(device);
            }
        }
        for (plan, devices) in signs {
            self.not_acknowledged(plan, devices);
        }
    }

    fn reconcile_overrides(&mut self, now: Now, epoch: u64) {
        let known = self.projection().overrides();
        let mut wrong = Vec::new();
        for (device, report) in self.live.devices() {
            let tenure = self.tenure.as_ref();
            let sent_at = tenure
                .and_then(|t| t.overridden.get(device))
                .map(|(at, _)| at);
            let recent = sent_at.is_some_and(|at| now.uptime.since(*at) < STALE_AFTER);
            let since = sent_at.map_or(self.settled_at(), |at| self.carried_out(*at));
            if recent || !self.live.heard_since(now.uptime, device, since) {
                continue;
            }
            let shown = report.slots.as_ref().and_then(|s| s.operator.clone());
            let logged = known.get(device).map(Vec::as_slice).unwrap_or_default();
            let agrees = match (&shown, logged) {
                (None, []) => true,
                (Some(shown), [(_, only)]) => only.value.as_ref() == Some(shown),
                _ => false,
            };
            if !agrees {
                wrong.push((device.clone(), shown));
            }
        }
        for (device, value) in wrong {
            warn!(%device, epoch, "override in the event log set to what the device holds");
            self.write_override(now, epoch, &device, value);
            self.alarms.push(Alarm::OverrideDiffers { device });
        }
    }

    /// When reports show whether a command sent at this moment was carried out.
    fn carried_out(&self, sent_at: Uptime) -> Uptime {
        sent_at + self.commander.validity() + REPORT_DELAY
    }

    /// The same for everything that earlier holders sent.
    fn settled_at(&self) -> Uptime {
        let tenure = self.tenure.as_ref();
        tenure.map(|tenure| tenure.settled_at).unwrap_or_default()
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
                // A dark sign is as good as blank. The plan was made without it.
                let slots = report.slots.as_ref();
                let mut claims = slots.into_iter().flat_map(|slots| &slots.plans);
                let blank = claims.any(|plan| {
                    let of_it = |claim: &PlanClaim| claim.plan_id == refusal.plan_id;
                    plan.claim.as_ref().is_some_and(of_it)
                        && plan.value.as_ref().is_some_and(OutputValue::is_blank)
                });
                if blank && report.faulty {
                    continue;
                }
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
        let claims = self.live.plans();
        let mut lost = self.watch_earlier_plans(now, &claims);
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

    /// Does the same for the plans of earlier tenures, once they have been compared with the
    /// road. Returns the signs that no longer follow them.
    fn watch_earlier_plans(
        &mut self,
        now: Uptime,
        claims: &BTreeMap<PlanId, PlanValues>,
    ) -> Vec<(PlanId, DeviceId)> {
        let Some(tenure) = self.tenure.as_mut().filter(|tenure| tenure.checked) else {
            return Vec::new();
        };
        let mut astray = BTreeSet::new();
        for (id, plan) in self.replica.projection().plans() {
            if self.plans.contains_key(&id) {
                continue;
            }
            for sign in &plan.signs {
                let device = DeviceId::new(&sign.device_id);
                let claimed = claims.get(&id).is_some_and(|v| v.contains_key(&device));
                if !claimed || !self.live.available(now, &device) {
                    astray.insert((id.clone(), device));
                }
            }
        }
        let lost = astray.difference(&tenure.astray).cloned().collect();
        tenure.astray = astray;
        lost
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

    /// Takes a reply from the lease store. See [`take_ended`](Self::take_ended).
    pub fn on_store_reply(&mut self, now: Uptime, reply: &StoreReply) {
        let unconfirmed = self.all_unconfirmed();
        let epoch = self.commander.desk().map(CommandDesk::epoch);
        if let Some(desk) = self.commander.on_store_reply(now, reply) {
            self.end_tenure(desk, unconfirmed);
        }
        if self.commander.desk().map(CommandDesk::epoch) != epoch && self.commander.desk().is_some()
        {
            self.tenure = Some(Tenure {
                settled_at: now + self.commander.validity() + REPORT_DELAY,
                // By then the commands of the last holder have run out and every field
                // processor has reported.
                reconcile_at: now + STALE_AFTER,
                checked: false,
                astray: BTreeSet::new(),
                told: BTreeSet::new(),
                overridden: BTreeMap::new(),
                handover: None,
                refused: false,
                asked: BTreeMap::new(),
            });
        }
    }

    fn all_unconfirmed(&self) -> Vec<(PlanId, BTreeSet<DeviceId>)> {
        let open = self.plans.iter().filter(|(_, plan)| !plan.timed_out);
        open.map(|(id, plan)| (id.clone(), self.unconfirmed(plan)))
            .collect()
    }

    /// An operator is told at once about a plan that was still unconfirmed, because no later
    /// reply can be matched to it.
    fn end_tenure(&mut self, desk: CommandDesk, unconfirmed: Vec<(PlanId, BTreeSet<DeviceId>)>) {
        if let Some((to, _)) = self.tenure.take().and_then(|tenure| tenure.handover) {
            warn!(%to, "lease lost before it was handed over");
            self.alarms.push(Alarm::HandoverFailed { to });
        }
        self.plans.clear();
        let unfinished = self.changed.forget();
        self.alarms.extend(unfinished);
        for (plan, devices) in unconfirmed {
            self.not_acknowledged(plan, devices);
        }
        self.ended.push(desk);
    }

    /// Takes the desks of tenures that have ended, with what was known of their commands.
    pub fn take_ended(&mut self) -> Vec<CommandDesk> {
        std::mem::take(&mut self.ended)
    }

    /// Takes the commands that this node decided on by itself since the last call. They must be sent
    /// at once.
    pub fn take_dispatches(&mut self) -> Vec<Dispatch> {
        std::mem::take(&mut self.dispatches)
    }

    /// Takes the alarms raised since the last call.
    pub fn take_alarms(&mut self) -> Vec<Alarm> {
        self.alarms.extend(self.replica.take_alarms());
        let alarms = std::mem::take(&mut self.alarms);
        for alarm in &alarms {
            self.note_alarm(alarm);
        }
        alarms
    }
}
