use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    self, AckResult, AgentState, Command, CommandAck, DeviceReport, DeviceState, OutputValue,
    SourceClass, StateReport,
};
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::sign::{FieldSigns, SignLink};
use caudalis_proto::{
    CommandHeader, DecodeError, DeviceId, FieldProcessorId, Instruction, Message, Now, PlanId,
    SiteId, Timestamp, Uptime,
};
use tracing::{debug, error, info, warn};

use crate::acceptance::{Applied, Refusal, accept};
use crate::holding::{Rights, holding, term_of};
use crate::ports::{ControllerRejection, SignDriver, StateStore, StoreError};
use crate::slots::{Claim, Slots};

/// How often to ask a controller again to show what it has refused.
const RETRY_EVERY: Duration = Duration::from_secs(1);

/// How long an agent that has restarted looks for a site, whatever is due (spec 015, A1).
const GRACE: Duration = Duration::from_secs(10);
/// How long a restart takes at least. A program that stops within a second must count on too.
const RESTART: Duration = Duration::from_secs(1);
/// The time without a site is saved after 1 s, 2 s, 4 s and so on, up to this or a twentieth of the
/// hold time.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// How often to look what the signs are and whether they answer, and how often to tell although nothing has changed
/// (spec 046, A5).
const LINKS_LOOK: Duration = Duration::from_secs(1);
const LINKS_TELL: Duration = Duration::from_secs(20);

/// What a device can display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// Variable speed sign.
    Speed,
    /// Lane-use sign: a speed, an arrow or a cross over one lane (ADR 0018).
    Lane,
    /// Variable message sign.
    Message,
}

impl DeviceKind {
    /// Can a device of this kind show this value?
    pub fn suits(self, value: &OutputValue) -> bool {
        matches!(
            (self, &value.value),
            (_, Some(Value::Blank(_)))
                | (Self::Speed, Some(Value::SpeedKmh(_)))
                | (Self::Lane, Some(Value::Lane(1..=4) | Value::SpeedKmh(_)))
                | (Self::Message, Some(Value::Text(_)))
        )
    }
}

/// Settings of one device.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceConfig {
    /// What it can display.
    pub kind: DeviceKind,
    /// What it shows when a site knows that nobody wants anything else.
    pub default: OutputValue,
    /// What takes the place of a control algorithm while both sites are unreachable.
    /// `None` leaves the default display.
    pub fallback: Option<OutputValue>,
}

/// The default of `claim_hold` (ADR 0016).
pub const CLAIM_HOLD: Duration = Duration::from_secs(60);

/// The default of `algorithm_timeout` (ADR 0016).
pub const ALGORITHM_HOLD: Duration = Duration::from_secs(60);

/// PROVISIONAL (spec 042, A7). How many devices a field processor carries unless told otherwise.
pub const MOST_DEVICES: u32 = 64;

/// Settings of one field processor.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentConfig {
    /// This field processor.
    pub id: FieldProcessorId,
    /// The devices wired to it.
    pub devices: BTreeMap<DeviceId, DeviceConfig>,
    /// How far past its expiry a command is still accepted, to allow for clock error.
    pub expiry_tolerance: Duration,
    /// With both sites unreachable, how long to keep the algorithm slot (INV-16).
    pub algorithm_timeout: Duration,
    /// With both sites unreachable, how long to keep operator and plan claims (INV-16).
    pub claim_hold: Duration,
    /// How often to report every device, changed or not.
    pub snapshot_every: Duration,
    /// Those of its devices that others could drive too. It drives them only while it has the right to
    /// (ADR 0022).
    pub shared: BTreeSet<DeviceId>,
    /// How many devices it can carry.
    pub most: u32,
}

/// The agent could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The saved state could not be read.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The saved state is not valid.
    #[error("saved state is corrupt: {0}")]
    Corrupt(#[from] DecodeError),
}

/// A request at the cabinet could not be carried out.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MaintenanceError {
    /// Another field processor may be driving it (ADR 0022).
    #[error("another field processor may be driving this device now")]
    Away,
    /// There is no such device here, or it cannot show the value.
    #[error("no device here can show that")]
    Unsuitable,
    /// The state could not be saved, so nothing was changed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The controller refused the value, and the slot is as it was. Or it could not be asked, or
    /// it was a release: then that is done, and the sign will follow.
    #[error(transparent)]
    Controller(#[from] ControllerRejection),
}

/// Something the agent did by itself because both sites were unreachable (INV-16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// The algorithm slots were moved to local fallback.
    AlgorithmTimedOut,
    /// Every claim from the centre was cleared, and every device went blank (ADR 0013).
    HoldExpired,
}

#[derive(Clone, Debug, Default)]
struct Device {
    /// The last command accepted, whether or not the controller then showed it.
    applied: Option<Applied>,
    /// Why the controller refused that command, if it did.
    rejection: Option<String>,
    slots: Slots,
    /// What the device is known to show.
    shown: Option<OutputValue>,
    /// What its slots call for but the controller refuses, and why.
    refused: Option<(OutputValue, String)>,
    /// The last command from before the restart, while the agent has not learnt yet whether the
    /// controller accepts it.
    unsettled: Option<Unsettled>,
    faulty: bool,
    /// Under which this field processor has it, or had it last. Only if it is shared.
    term: Option<Applied>,
}

/// A command that may have been acknowledged as applied, or may still be refused.
#[derive(Clone, Debug)]
struct Unsettled {
    command: Option<Applied>,
    /// What the slots would be without it. Whatever changes the slots changes this too.
    without: Slots,
}

impl Device {
    fn report(&self, id: &DeviceId) -> DeviceReport {
        let plan = self.slots.deciding_plan();
        let refusal = |(value, reason): &(OutputValue, String)| field::Refusal {
            value: Some(value.clone()),
            reason: reason.clone(),
            plan_id: plan.map(|id| id.as_str().to_owned()).unwrap_or_default(),
        };
        DeviceReport {
            device_id: id.as_str().to_owned(),
            output: self.shown.clone(),
            slots: Some(self.slots.to_proto()),
            faulty: self.faulty,
            refusal: self.refused.as_ref().map(refusal),
        }
    }

    /// Changes the slots, with and without a command that is not settled. If that makes no
    /// difference any more, there is nothing to settle.
    fn change(&mut self, mut change: impl FnMut(&mut Slots)) {
        change(&mut self.slots);
        if let Some(unsettled) = &mut self.unsettled {
            change(&mut unsettled.without);
        }
        self.unsettled
            .take_if(|unsettled| unsettled.without == self.slots);
    }
}

/// The field processor agent: decides which commands to apply, settles what each device
/// should show, and drives the signs.
pub struct Agent<D, S> {
    config: AgentConfig,
    driver: D,
    store: S,
    highest_epoch: u64,
    revision: u64,
    /// Marks this start in reports.
    boot: u64,
    started_at_ms: u64,
    devices: BTreeMap<DeviceId, Device>,
    /// Saved state of devices that are no longer in the configuration, kept as it was.
    strangers: Vec<DeviceState>,
    /// The disk is behind what is in memory.
    unsaved: bool,
    /// The commands that are on disk without their outcome. If the agent stops now, a restart
    /// carries them out again.
    unfinished: BTreeMap<DeviceId, Applied>,
    connected: BTreeSet<SiteId>,
    /// When the last site was lost. `None` while one is connected.
    cut_off_since: Option<Uptime>,
    /// How long no site had been reachable before that, in earlier runs of the program.
    cut_off_before: Duration,
    /// What the disk is to say of both together, and what it says.
    cut_off: Duration,
    cut_off_on_disk: Duration,
    /// How long after `cut_off_since` to save it next.
    cut_off_save: Duration,
    algorithm_timed_out: bool,
    hold_expired: bool,
    retry_at: Uptime,
    /// The last device whose controller was asked again and refused.
    retried: Option<DeviceId>,
    snapshot_at: Uptime,
    changed: BTreeSet<DeviceId>,
    /// How many reports this process has made.
    reports: u64,
    rights: Rights,
    /// What the sites were last told of the signs, when to look again, and when to tell it again in any case.
    links: Vec<SignLink>,
    links_look_at: Uptime,
    links_tell_at: Uptime,
}

impl<D: SignDriver, S: StateStore> Agent<D, S> {
    /// Starts from the saved state and shows every saved output again, so that a restart
    /// changes nothing on the road (INV-15).
    pub fn start(
        config: AgentConfig,
        driver: D,
        store: S,
        boot: u64,
        now: Now,
    ) -> Result<Self, StartError> {
        let started_at_ms = now.wall.as_millis();
        let now = now.uptime;
        let saved = match store.load()? {
            Some(bytes) => AgentState::decode(bytes)?,
            None => AgentState::default(),
        };
        let mut agent = Self {
            rights: Rights::new(config.shared.clone()),
            config,
            driver,
            store,
            highest_epoch: saved.highest_epoch,
            revision: saved.revision,
            boot,
            started_at_ms,
            devices: BTreeMap::new(),
            strangers: Vec::new(),
            unsaved: false,
            unfinished: BTreeMap::new(),
            connected: BTreeSet::new(),
            cut_off_since: Some(now),
            cut_off_before: Duration::from_millis(saved.cut_off_ms),
            cut_off: Duration::from_millis(saved.cut_off_ms).saturating_add(RESTART),
            cut_off_on_disk: Duration::ZERO,
            cut_off_save: RESTART,
            algorithm_timed_out: false,
            hold_expired: false,
            retry_at: now,
            retried: None,
            snapshot_at: now,
            changed: BTreeSet::new(),
            reports: 0,
            links: Vec::new(),
            links_look_at: now,
            links_tell_at: now,
        };
        let mut saved_devices = BTreeMap::new();
        for device in saved.devices {
            let id = DeviceId::new(&device.device_id);
            if agent.config.devices.contains_key(&id) {
                saved_devices.insert(id, device);
            } else {
                warn!(device = %id, "saved state is for a device no longer here");
                agent.strangers.push(device);
            }
        }
        for id in agent.config.devices.keys().cloned().collect::<Vec<_>>() {
            let saved = saved_devices.remove(&id).unwrap_or_else(|| {
                info!(device = %id, "nothing is saved for this device, so it is blank until a site knows better");
                DeviceState {
                    slots: Some(field::Slots {
                        unknown: true,
                        ..field::Slots::default()
                    }),
                    ..DeviceState::default()
                }
            });
            agent.restore(id, saved);
        }
        // Settles a command that was pending, and puts this process's reports after those of
        // the last one.
        agent.save_or_mark();
        Ok(agent)
    }

    fn restore(&mut self, id: DeviceId, mut saved: DeviceState) {
        if saved.slots.is_none() && saved.applied_epoch.is_some() {
            // Saved before there were slots, when every command came from an operator.
            let by_operator = |value| field::Slots {
                operator: Some(value),
                ..field::Slots::default()
            };
            saved.slots = saved.output.clone().map(by_operator);
            saved.pending_slots = saved.pending_output.map(by_operator);
        }
        let applied = match (saved.applied_epoch, saved.applied_sequence) {
            (Some(epoch), Some(sequence)) => Some(Applied { epoch, sequence }),
            _ => None,
        };
        let mut device = Device {
            applied,
            rejection: saved.controller_rejection,
            slots: self.usable(&id, saved.slots),
            shown: saved.output,
            refused: None,
            unsettled: None,
            faulty: false,
            term: saved
                .term_epoch
                .zip(saved.term_sequence)
                .map(|(epoch, sequence)| Applied { epoch, sequence }),
        };
        if self.rights.shared().contains(&id) {
            // Somebody else may have it by now. What is pending is settled when it is driven again.
            if let Some(pending) = saved.pending_slots {
                let pending = self.usable(&id, Some(pending));
                device.unsettled = Some(Unsettled {
                    command: applied,
                    without: std::mem::replace(&mut device.slots, pending),
                });
            }
            self.devices.insert(id, device);
            return;
        }
        // Finish a command that was saved but perhaps not shown.
        if let Some(pending) = saved.pending_slots {
            let unfinished = applied.map(|applied| (id.clone(), applied));
            self.unfinished.extend(unfinished);
            let pending = self.usable(&id, Some(pending));
            let value = self.wanted(&id, &pending);
            match self.driver.show(&id, &value) {
                Ok(()) => {
                    device.slots = pending;
                    device.shown = Some(value);
                }
                Err(rejection @ ControllerRejection::Refused(_)) => {
                    warn!(device = %id, %rejection, "controller refused the last command");
                    device.rejection = Some(rejection.to_string());
                }
                Err(rejection) => {
                    warn!(device = %id, %rejection, "the last command is not settled yet");
                    device.unsettled = Some(Unsettled {
                        command: applied,
                        without: std::mem::replace(&mut device.slots, pending),
                    });
                }
            }
        }
        let value = self.wanted(&id, &device.slots);
        match self.driver.show(&id, &value) {
            Ok(()) => device.shown = Some(value.clone()),
            // Leave it for the retry. The controller holds its own frame meanwhile.
            Err(rejection) => {
                warn!(device = %id, %rejection, "saved output refused at start");
                let refused = matches!(rejection, ControllerRejection::Refused(_));
                if refused && device.shown.as_ref() == Some(&value) {
                    // The disk was behind: it shows something else by now, and has to be asked again.
                    device.shown = None;
                }
                device.refused = Some((value.clone(), rejection.to_string()));
            }
        }
        self.driver.expect(&id, &value);
        self.devices.insert(id, device);
    }

    /// Reads saved slots, leaving out any value the device cannot show. That happens only
    /// if a device was replaced by one of another kind. What the new one should show is unknown.
    fn usable(&self, id: &DeviceId, slots: Option<field::Slots>) -> Slots {
        let mut slots = slots.map(Slots::from_proto).unwrap_or_default();
        let kind = self.config.devices.get(id).map(|c| c.kind);
        let suits = |value: &OutputValue| kind.is_some_and(|kind| kind.suits(value));
        let saved = slots.clone();
        slots.local_maintenance = slots.local_maintenance.filter(suits);
        slots.operator = slots.operator.filter(suits);
        slots.plans.retain(|_, claim| suits(&claim.value));
        slots.algorithm = slots.algorithm.filter(suits);
        slots.local_fallback = slots.local_fallback.filter(suits);
        slots.unknown |= slots != saved;
        slots
    }

    /// What a device should show, given its slots.
    fn wanted(&self, id: &DeviceId, slots: &Slots) -> OutputValue {
        let default = || self.config.devices.get(id).map(|c| c.default.clone());
        slots.resolve().or_else(default).unwrap_or_default()
    }

    /// Decides on a command from either site and applies it if it is current.
    pub fn on_command(&mut self, now: Timestamp, command: &Command) -> CommandAck {
        let header = match command.header() {
            Ok(header) => header,
            Err(missing) => {
                warn!(device = %command.device_id, epoch = command.epoch, sequence = command.sequence, %missing, "command refused");
                return command.ack(AckResult::Malformed, missing.to_string());
            }
        };
        let (id, epoch) = (header.device.clone(), header.epoch);
        let plan = header.plan.as_ref().map_or("", |p| p.plan_id.as_str());

        let Some(kind) = self.config.devices.get(&id).map(|c| c.kind) else {
            warn!(device = %id, epoch, plan, sequence = header.sequence, "command for a device this field processor does not have");
            return command.ack(AckResult::UnknownDevice, "");
        };
        if let Instruction::Set(value) = &header.instruction
            && !kind.suits(value)
        {
            warn!(device = %id, epoch, plan, sequence = header.sequence, ?kind, "command value does not suit the device");
            return command.ack(AckResult::Malformed, format!("not a {kind:?} value"));
        }
        if self.rights.away(&id) {
            debug!(device = %id, epoch, plan, sequence = header.sequence, "command for a device that another field processor may have");
            return command.ack(AckResult::UnknownDevice, "it has no right to it now");
        }
        let before = self.devices.get(&id).cloned().unwrap_or_default();
        let Some(slots) = change(&before.slots, &header) else {
            warn!(device = %id, epoch, sequence = header.sequence, source = ?header.source, "command for a slot that is not the centre's");
            return command.ack(AckResult::Malformed, "that slot is set at the cabinet");
        };

        // Nothing counts as seen until it is on disk, or a restart would forget the fence.
        let highest_before = self.highest_epoch;
        self.highest_epoch = highest_before.max(epoch);
        let applied = match accept(
            &header,
            self.highest_epoch,
            before.applied,
            now,
            self.config.expiry_tolerance,
        ) {
            Ok(applied) => applied,
            Err(refusal) => {
                debug!(device = %id, epoch, plan, sequence = header.sequence, %refusal, "command not applied");
                if self.highest_epoch > highest_before
                    && let Err(error) = self.save(None)
                {
                    error!(device = %id, epoch, sequence = header.sequence, %error, "could not save the new epoch");
                    self.highest_epoch = highest_before;
                    return command.ack(AckResult::StorageFailed, error.to_string());
                }
                let unsettled = before.unsettled.as_ref();
                if refusal == Refusal::AlreadyApplied
                    && unsettled.is_some_and(|unsettled| unsettled.command == before.applied)
                {
                    return command.ack(AckResult::StorageFailed, "not settled since the restart");
                }
                if let (Refusal::AlreadyApplied, Some(rejection)) = (refusal, before.rejection) {
                    if self.in_doubt(command) {
                        return command.ack(AckResult::StorageFailed, rejection);
                    }
                    return command.ack(AckResult::ControllerRejected, rejection);
                }
                return command.ack(refusal.into(), refusal.to_string());
            }
        };

        // Save first. If we stop between saving and showing, the restart shows the new
        // value; the other way round it would put the old one back. A new value is saved
        // as pending, because the controller may yet refuse it. A release is not: it
        // stands whatever the controller says. Neither is blank, which is for a sign that
        // may be dark, and has to be there when it lights up again (INV-33).
        // Nor is one that somebody at the cabinet outranks. The controller is not asked for its
        // value, so what the controller says of the other one is not about this command.
        let outranked = slots.local_maintenance.is_some();
        let stands = outranked
            || match &header.instruction {
                Instruction::Set(value) => value.is_blank(),
                Instruction::Release | Instruction::ShowDefault => true,
            };
        let accepted = Device {
            applied: Some(applied),
            rejection: None,
            slots: if stands {
                slots.clone()
            } else {
                before.slots.clone()
            },
            shown: before.shown.clone(),
            refused: before.refused.clone(),
            unsettled: before
                .unsettled
                .as_ref()
                .filter(|_| stands)
                .and_then(|unsettled| {
                    let without = change(&unsettled.without, &header)?;
                    let command = unsettled.command;
                    (without != slots).then_some(Unsettled { command, without })
                }),
            faulty: before.faulty,
            term: before.term,
        };
        self.devices.insert(id.clone(), accepted);
        if let Err(error) = self.save((!stands).then_some((&id, &slots))) {
            error!(device = %id, epoch, plan, sequence = applied.sequence, %error, "command not applied");
            self.devices.insert(id, before);
            self.highest_epoch = highest_before;
            return command.ack(AckResult::StorageFailed, error.to_string());
        }
        self.unfinished.insert(id.clone(), applied);
        self.changed.insert(id.clone());
        let value = self.wanted(&id, &slots);
        let shown = if stands {
            self.drive(&id, &value)
        } else if self.driver.healthy(&id) {
            self.show_if_new(&id, &value).map(drop)
        } else {
            // It may have failed since it showed this.
            let shown = self.driver.show(&id, &value);
            if let (Ok(()), Some(device)) = (&shown, self.devices.get_mut(&id)) {
                device.shown = Some(value);
            }
            shown
        };
        let Some(device) = self.devices.get_mut(&id) else {
            return command.ack(AckResult::UnknownDevice, "");
        };
        if let Err(rejection) = shown
            && !outranked
        {
            warn!(device = %id, epoch, plan, sequence = applied.sequence, %rejection, "controller refused the command");
            // The sequence stays used, and the sign keeps what it was showing.
            device.rejection = Some(rejection.to_string());
            if !stands {
                device.unsettled = before.unsettled;
            }
            self.save_or_mark();
            if self.unsaved {
                // The disk does not know of the refusal, so a restart will ask the controller
                // again and may succeed. "Refused" could turn out to be wrong.
                return command.ack(AckResult::StorageFailed, rejection.to_string());
            }
            return command.ack(AckResult::ControllerRejected, rejection.to_string());
        }
        if !stands {
            device.slots = slots;
            device.refused = None;
        }
        if before.shown == device.shown && before.slots == device.slots {
            // An algorithm or a probe repeats itself, up to once a second.
            debug!(device = %id, epoch, plan, sequence = applied.sequence, "command applied again");
        } else {
            info!(device = %id, epoch, plan, sequence = applied.sequence, "command applied");
        }
        command.ack(AckResult::Applied, "")
    }

    /// Sets or empties the local maintenance slot, from the cabinet. It outranks every
    /// command from the centre, so a value that the controller refuses does not stay there.
    pub fn set_maintenance(
        &mut self,
        id: &DeviceId,
        value: Option<OutputValue>,
    ) -> Result<(), MaintenanceError> {
        if self.rights.away(id) {
            return Err(MaintenanceError::Away);
        }
        let kind = self.config.devices.get(id).map(|c| c.kind);
        let suitable = kind.is_some_and(|kind| value.as_ref().is_none_or(|v| kind.suits(v)));
        let Some(device) = self.devices.get_mut(id).filter(|_| suitable) else {
            return Err(MaintenanceError::Unsuitable);
        };
        let before = device.clone();
        let release = value.is_none();
        device.change(|slots| slots.local_maintenance.clone_from(&value));
        if let Err(error) = self.save(None) {
            self.devices.insert(id.clone(), before);
            return Err(error.into());
        }
        self.changed.insert(id.clone());
        let value = self
            .devices
            .get(id)
            .map(|d| self.wanted(id, &d.slots))
            .unwrap_or_default();
        let shown = self.drive(id, &value);
        if matches!(shown, Err(ControllerRejection::Refused(_)))
            && !release
            && let Some(device) = self.devices.get_mut(id)
        {
            device.change(|slots| {
                slots
                    .local_maintenance
                    .clone_from(&before.slots.local_maintenance);
            });
            let value = device.slots.clone();
            let value = self.wanted(id, &value);
            self.save_or_mark();
            // The sign has kept what it showed.
            let _ = self.drive(id, &value);
        }
        Ok(shown?)
    }

    /// A session to a site has opened. `settles_unknown` says whether that site tells which
    /// devices may show their default again (ADR 0013). If not, all of them do, as they did
    /// before there was such a command.
    pub fn on_connect(&mut self, now: Uptime, site: SiteId, settles_unknown: bool) {
        self.check_rights(now);
        if !settles_unknown && self.devices.values().any(|d| d.slots.unknown) {
            warn!(field_processor = %self.config.id, %site, "this site is of an older release, so blank signs show their default");
            for (id, device) in &mut self.devices {
                if device.slots.unknown {
                    device.change(|slots| slots.unknown = false);
                    self.changed.insert(id.clone());
                }
            }
            self.save_or_mark();
            self.drive_all();
        }
        self.connected.insert(site);
        self.rights.ask_now(now);
        self.cut_off_since = None;
        // The next tick saves that.
        (self.cut_off_before, self.cut_off) = (Duration::ZERO, Duration::ZERO);
        self.algorithm_timed_out = false;
        self.hold_expired = false;
        self.snapshot_at = now;
    }

    /// A session to a site has closed.
    pub fn on_disconnect(&mut self, now: Uptime, site: &SiteId) {
        self.connected.remove(site);
        if self.connected.is_empty() && self.cut_off_since.is_none() {
            self.cut_off_since = Some(now);
            self.cut_off_save = RESTART;
        }
    }

    /// Lets go of what it has no right to any more (ADR 0022). Call it before anything else that may
    /// change a sign, because the machine may have been frozen.
    pub fn check_rights(&mut self, now: Uptime) {
        for id in self.rights.lapsed(now) {
            warn!(device = %id, field_processor = %self.config.id, "the right to drive it has run out");
            self.driver.attend(&id, false);
        }
    }

    /// Does what is due. Call it several times a second.
    pub fn on_tick(&mut self, now: Uptime) -> Vec<AgentEvent> {
        self.check_rights(now);
        let events = self.check_outage(now);
        if now >= self.retry_at {
            self.retry_at = now + RETRY_EVERY;
            self.retry();
            let rights = &self.rights;
            for (id, device) in self.devices.iter_mut().filter(|(id, _)| !rights.away(id)) {
                let faulty = !self.driver.healthy(id);
                if device.faulty != faulty {
                    device.faulty = faulty;
                    self.changed.insert(id.clone());
                }
            }
            if self.unsaved {
                self.save_or_mark();
            }
        }
        // What a command came to goes to disk at once, so that a restart does not have to find
        // out again. Many commands that come together need one save.
        if !self.unfinished.is_empty() && !self.unsaved {
            self.save_or_mark();
        }
        self.count_outage(now);
        events
    }

    /// Keeps the time without a site on the disk, so that a restart does not begin it anew.
    fn count_outage(&mut self, now: Uptime) {
        let due = match self.cut_off_since {
            // There is nothing left to give up.
            Some(_) if self.hold_expired => false,
            Some(since) => {
                let passed = now.since(since);
                let due = passed >= self.cut_off_save;
                if due {
                    let longest = SAVE_EVERY.max(self.config.claim_hold / 20);
                    self.cut_off_save = passed + passed.clamp(RESTART, longest);
                    self.cut_off = self.cut_off.max(self.cut_off_before + passed);
                }
                due
            }
            None => self.cut_off_on_disk > Duration::ZERO,
        };
        if due && !self.unsaved {
            self.save_or_mark();
        }
    }

    /// Whether no site could be reached for so long, in this run of the program and before it.
    fn cut_off_for(&self, now: Uptime, limit: Duration) -> bool {
        let Some(since) = self.cut_off_since else {
            return false;
        };
        let before = self.cut_off_before;
        // One that restarts again and again has had time enough.
        if before > limit.saturating_add(GRACE) {
            return true;
        }
        now.since(since) >= limit.saturating_sub(before).max(GRACE.min(limit))
    }

    /// INV-16: what to give up when nobody has been in touch for too long.
    fn check_outage(&mut self, now: Uptime) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        if !self.algorithm_timed_out && self.cut_off_for(now, self.config.algorithm_timeout) {
            self.algorithm_timed_out = true;
            events.push(AgentEvent::AlgorithmTimedOut);
            for (id, device) in &mut self.devices {
                let fallback = self.config.devices.get(id).and_then(|c| c.fallback.clone());
                if device.slots.algorithm.is_some() {
                    self.changed.insert(id.clone());
                }
                device.change(|slots| {
                    if slots.algorithm.take().is_some() {
                        slots.local_fallback.clone_from(&fallback);
                    }
                });
            }
        }
        if !self.hold_expired && self.cut_off_for(now, self.config.claim_hold) {
            self.hold_expired = true;
            events.push(AgentEvent::HoldExpired);
            for (id, device) in &mut self.devices {
                device.change(|slots| {
                    let local_maintenance = slots.local_maintenance.take();
                    *slots = Slots {
                        local_maintenance,
                        unknown: true,
                        ..Slots::default()
                    };
                });
                self.changed.insert(id.clone());
            }
        }
        if !events.is_empty() {
            warn!(field_processor = %self.config.id, ?events, "both sites unreachable");
            self.save_or_mark();
            self.drive_all();
        }
        events
    }

    /// For how long no site has been reachable, as far as it counts for the claims (INV-10).
    pub fn cut_off(&self, now: Uptime) -> Duration {
        let since = self.cut_off_since.map(|since| now.since(since));
        since.map_or(Duration::ZERO, |since| self.cut_off_before + since)
    }

    /// How many sites can be reached.
    pub fn sites_connected(&self) -> usize {
        self.connected.len()
    }

    /// The report that is due to every connected site, if any (ADR 0005).
    pub fn take_report(&mut self, now: Uptime) -> Option<StateReport> {
        let snapshot = now >= self.snapshot_at;
        if self.connected.is_empty() || !(snapshot || !self.changed.is_empty()) {
            return None;
        }
        let changed = std::mem::take(&mut self.changed);
        if snapshot {
            self.snapshot_at = now + self.config.snapshot_every;
        }
        let included = self
            .devices
            .iter()
            .filter(|(id, _)| !self.rights.away(id))
            .filter(|(id, _)| snapshot || changed.contains(*id));
        let devices = included.map(|(id, device)| device.report(id));
        self.reports += 1;
        Some(StateReport {
            serial: self.reports,
            boot: self.boot,
            started_at_ms: self.started_at_ms,
            unsaved: self.unsaved,
            field_processor_id: self.config.id.as_str().to_owned(),
            revision: self.revision,
            snapshot,
            devices: devices.collect(),
        })
    }

    /// How every device is, for somebody at the cabinet.
    pub fn look(&self) -> impl Iterator<Item = DeviceReport> {
        let here = self.devices.iter().filter(|(id, _)| !self.rights.away(id));
        here.map(|(id, device)| device.report(id))
    }

    /// What the signs that it drives are, for the sites, if that has changed or was told a while ago (ADR 0024). It
    /// goes through every site.
    pub fn take_signs(&mut self, now: Uptime) -> Option<FieldSigns> {
        if self.connected.is_empty() || now < self.links_look_at {
            return None;
        }
        self.links_look_at = now + LINKS_LOOK;
        let here = self.devices.keys().filter(|id| !self.rights.away(id));
        let links: Vec<_> = here.filter_map(|id| self.driver.link(id)).collect();
        if links.is_empty() || (links == self.links && now < self.links_tell_at) {
            return None;
        }
        self.links_tell_at = now + LINKS_TELL;
        self.links.clone_from(&links);
        Some(FieldSigns {
            field_processor_id: self.config.id.as_str().to_owned(),
            signs: links,
        })
    }

    /// The question to the node in control whether it may go on driving what others could drive too, if
    /// it is time for one. It goes through every site.
    pub fn take_hold_request(&mut self, now: Uptime) -> Option<HoldRequest> {
        if self.connected.is_empty() {
            return None;
        }
        let request = self.rights.ask(now)?;
        let shared = self.rights.shared().iter();
        let known = shared.filter_map(|id| Some((id, self.devices.get(id)?.term?)));
        let (idle, held): (Vec<_>, Vec<_>) = known.partition(|(id, _)| self.rights.away(id));
        let list = |devices: Vec<(&DeviceId, Applied)>| {
            let devices = devices.into_iter();
            devices.map(|(id, term)| holding(id, term)).collect()
        };
        let able = self.rights.shared().iter();
        let able = able.filter(|id| self.driver.ready(id));
        let fixed = self.devices.len() - self.rights.shared().len();
        Some(HoldRequest {
            field_processor_id: self.config.id.as_str().to_owned(),
            boot: self.boot,
            request,
            epoch: self.highest_epoch,
            held: list(held),
            idle: list(idle),
            able: able.map(|id| id.as_str().to_owned()).collect(),
            shared: self
                .rights
                .shared()
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect(),
            let_go: self.rights.told(),
            fixed: u32::try_from(fixed).unwrap_or(u32::MAX),
            most: self.config.most,
        })
    }

    /// Takes the answer: goes on with the devices in it, takes those that are new, and lets go of all others.
    pub fn on_hold_answer(&mut self, now: Uptime, answer: &HoldAnswer) {
        self.check_rights(now);
        if answer.boot != self.boot || answer.epoch < self.highest_epoch {
            return;
        }
        let Some(until) = self.rights.counts(now, answer) else {
            return;
        };
        let mut held = BTreeSet::new();
        let mut woken = Vec::new();
        // What there was before, should the disk fail.
        let mut before = Vec::new();
        for grant in &answer.grants {
            let Some(granted) = &grant.holding else {
                continue;
            };
            let (id, term) = (
                DeviceId::new(&granted.device_id),
                term_of(granted.term.as_ref()),
            );
            let Some(device) = self.devices.get(&id) else {
                continue;
            };
            if !self.rights.shared().contains(&id) {
                continue;
            }
            if device.term == Some(term) {
                if self.rights.away(&id) {
                    woken.push(id.clone());
                }
                held.insert(id);
            } else if device.term.is_none_or(|known| known < term)
                && self.rights.away(&id)
                && let Some(slots) = &grant.slots
            {
                let mut slots = self.usable(&id, Some(slots.clone()));
                slots.local_maintenance = None;
                info!(device = %id, field_processor = %self.config.id, epoch = term.epoch, sequence = term.sequence, "takes a device over");
                let device = Device {
                    applied: Some(term),
                    term: Some(term),
                    slots,
                    ..Device::default()
                };
                self.unfinished.remove(&id);
                if let Some(old) = self.devices.insert(id.clone(), device) {
                    before.push((id.clone(), old));
                }
                woken.push(id.clone());
                held.insert(id);
            }
        }
        let epoch_before = self.highest_epoch;
        self.highest_epoch = answer.epoch;
        if (!before.is_empty() || epoch_before != answer.epoch)
            && let Err(error) = self.save(None)
        {
            // It must not forget what it has, nor the fence.
            error!(field_processor = %self.config.id, %error, "could not save the right to devices");
            self.highest_epoch = epoch_before;
            for (id, old) in before {
                held.remove(&id);
                woken.retain(|other| *other != id);
                self.devices.insert(id, old);
            }
            if epoch_before != answer.epoch {
                return;
            }
        }
        let gone: Vec<_> = self.rights.held().difference(&held).cloned().collect();
        self.rights.accept(now, answer, until, held);
        for id in gone {
            info!(device = %id, field_processor = %self.config.id, "lets go of a device");
            self.driver.attend(&id, false);
            if let Some(device) = self.devices.get(&id) {
                let term = device.term.unwrap_or(Applied {
                    epoch: 0,
                    sequence: 0,
                });
                let report = device.report(&id);
                self.rights.give_back(now, &id, term, report);
            }
        }
        for id in woken {
            self.driver.attend(&id, true);
            self.changed.insert(id.clone());
            // Nobody has looked after it for a while.
            let Some(device) = self.devices.get_mut(&id) else {
                continue;
            };
            let before = device.shown.take();
            let slots = device.slots.clone();
            let value = self.wanted(&id, &slots);
            if let Err(rejection) = self.drive(&id, &value) {
                warn!(device = %id, %rejection, "a device taken over does not follow yet");
                // If it was its own before, it still shows what it did, as after any restart.
                let refused = matches!(rejection, ControllerRejection::Refused(_));
                if let Some(device) = self.devices.get_mut(&id)
                    && device.shown.is_none()
                    && !(refused && before.as_ref() == Some(&value))
                {
                    device.shown = before;
                }
            }
        }
    }

    /// Whether it drives this device now.
    pub fn holds(&self, device: &DeviceId) -> bool {
        self.devices.contains_key(device) && !self.rights.away(device)
    }

    /// The devices that others could drive too, and that this one has a right to now.
    pub fn held(&self) -> &BTreeSet<DeviceId> {
        self.rights.held()
    }

    /// What every device shows now and why, for history (spec 012, A7). Neither counted nor
    /// timed yet.
    pub fn showing(&self) -> impl Iterator<Item = field::Shown> {
        let here = self.devices.iter().filter(|(id, _)| !self.rights.away(id));
        here.map(|(id, device)| {
            // If the controller refuses what the slots call for, they did not decide this.
            let decided = device.slots.highest();
            let decided = decided.filter(|(_, value)| device.shown.as_ref() == Some(value));
            let slot = decided.map(|(slot, _)| slot).unwrap_or_default();
            let plan = device.slots.deciding_plan();
            let plan = plan.filter(|_| slot == field::Slot::ResponsePlan);
            field::Shown {
                device_id: id.as_str().to_owned(),
                index: 0,
                at_ms: 0,
                output: device.shown.clone(),
                faulty: device.faulty,
                slot: slot.into(),
                plan_id: plan.map(|id| id.as_str().to_owned()).unwrap_or_default(),
                epoch: device.applied.map(|a| a.epoch).unwrap_or_default(),
                sequence: device.applied.map(|a| a.sequence).unwrap_or_default(),
            }
        })
    }

    /// Names this start of the agent.
    pub fn boot(&self) -> u64 {
        self.boot
    }

    /// What a device is known to show.
    pub fn output(&self, device: &str) -> Option<&OutputValue> {
        self.devices.get(device)?.shown.as_ref()
    }

    /// The slots of a device.
    pub fn slots(&self, device: &str) -> Option<&Slots> {
        self.devices.get(device).map(|d| &d.slots)
    }

    /// Was this command refused in a way that a restart may yet undo?
    pub fn in_doubt(&self, command: &Command) -> bool {
        self.unsaved
            && (self.unfinished.get(command.device_id.as_str())).is_some_and(|applied| {
                (applied.epoch, applied.sequence) == (command.epoch(), command.sequence())
            })
    }

    /// Is the disk behind? A restart now would lose what the last events changed.
    pub fn unsaved(&self) -> bool {
        self.unsaved
    }

    /// The highest lease epoch seen.
    pub fn highest_epoch(&self) -> u64 {
        self.highest_epoch
    }

    /// Brings every device to what its slots say. A refusal waits for the next time.
    fn drive_all(&mut self) {
        let wanted: Vec<_> = self
            .devices
            .iter()
            .filter(|(id, _)| !self.rights.away(id))
            .map(|(id, d)| (id.clone(), self.wanted(id, &d.slots)))
            .collect();
        for (id, value) in wanted {
            if let Err(rejection) = self.drive(&id, &value) {
                warn!(device = %id, %rejection, "controller refuses still");
            }
        }
    }

    /// The same, but at most one controller is asked that refuses or does not answer. Each may
    /// take a while, and commands for the others wait meanwhile.
    fn retry(&mut self) {
        let here = self.devices.keys().filter(|id| !self.rights.away(id));
        let ids: Vec<_> = here.cloned().collect();
        let last = self.retried.take();
        let from = ids.partition_point(|id| last.as_ref().is_some_and(|last| id <= last));
        for id in ids.iter().skip(from).chain(ids.iter().take(from)) {
            let Some(device) = self.devices.get(id) else {
                continue;
            };
            let value = self.wanted(id, &device.slots);
            if self.retried.is_some() && device.shown.as_ref() != Some(&value) {
                continue;
            }
            if let Err(rejection) = self.drive(id, &value) {
                debug!(device = %id, %rejection, "controller refuses still");
                if !matches!(rejection, ControllerRejection::Unreachable(_)) {
                    self.retried = Some(id.clone());
                }
            }
        }
    }

    /// Has a device show what its slots call for. A change is reported, and so is a refusal.
    fn drive(&mut self, id: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let result = self.show_if_new(id, value);
        if self.settle(id, &result) {
            // Back to what it was to show before the command that has turned out refused.
            let slots = self.devices.get(id).map(|device| &device.slots);
            let value = slots
                .map(|slots| self.wanted(id, slots))
                .unwrap_or_default();
            return self.drive(id, &value);
        }
        if result.is_err() {
            // It may come round later, and must not be brought back to what it showed before.
            self.driver.expect(id, value);
        }
        let refused = result.as_ref().err();
        let refused = refused.map(|rejection| (value.clone(), rejection.to_string()));
        if let Some(device) = self.devices.get_mut(id)
            && (device.refused != refused || matches!(result, Ok(true)))
        {
            device.refused = refused;
            self.changed.insert(id.clone());
        }
        result.map(drop)
    }

    /// Learns how a command from before the restart ended. Returns true if it was refused.
    fn settle(&mut self, id: &DeviceId, result: &Result<bool, ControllerRejection>) -> bool {
        let Some(device) = self.devices.get(id) else {
            return false;
        };
        let Some(Unsettled { without, .. }) = &device.unsettled else {
            return false;
        };
        let refusal = match result {
            Ok(_) => None,
            Err(ControllerRejection::Refused(_))
                if self.wanted(id, without) == self.wanted(id, &device.slots) =>
            {
                // It has refused something else, which hides this command.
                return false;
            }
            Err(refusal @ ControllerRejection::Refused(_)) => Some(refusal.to_string()),
            Err(_) => return false,
        };
        let refused = refusal.is_some();
        info!(device = %id, refused, "the last command before the restart is settled");
        if let Some(device) = self.devices.get_mut(id)
            && let Some(unsettled) = device.unsettled.take()
            && refused
        {
            device.slots = unsettled.without;
            // What it shows now was never learnt after the restart.
            device.shown = None;
            if unsettled.command == device.applied {
                device.rejection = refusal;
                // Until this is on disk, a restart would ask again.
                let unfinished = device.applied.map(|applied| (id.clone(), applied));
                self.unfinished.extend(unfinished);
            }
        }
        self.changed.insert(id.clone());
        self.save_or_mark();
        refused
    }

    /// Has the device show a value, unless it does already. Returns whether it changed.
    fn show_if_new(
        &mut self,
        id: &DeviceId,
        value: &OutputValue,
    ) -> Result<bool, ControllerRejection> {
        let Some(device) = self.devices.get_mut(id) else {
            return Ok(false);
        };
        if device.shown.as_ref() == Some(value) {
            // Something else may have been asked for in vain since.
            self.driver.expect(id, value);
            return Ok(false);
        }
        self.driver.show(id, value)?;
        device.shown = Some(value.clone());
        Ok(true)
    }

    /// Saves, or remembers to try again on a later tick.
    fn save_or_mark(&mut self) {
        if let Err(error) = self.save(None) {
            error!(field_processor = %self.config.id, %error, "could not save; will try again");
            self.unsaved = true;
        }
    }

    /// Saves everything. `pending` is a device and the slots it will have if the controller
    /// accepts the command in hand.
    fn save(&mut self, pending: Option<(&DeviceId, &Slots)>) -> Result<(), StoreError> {
        let devices = self.devices.iter().map(|(id, device)| DeviceState {
            device_id: id.as_str().to_owned(),
            applied_epoch: device.applied.map(|a| a.epoch),
            applied_sequence: device.applied.map(|a| a.sequence),
            output: device.shown.clone(),
            controller_rejection: device.rejection.clone(),
            slots: Some(
                device
                    .unsettled
                    .as_ref()
                    .map_or(&device.slots, |unsettled| &unsettled.without)
                    .to_proto(),
            ),
            pending_output: None,
            pending_slots: pending
                .filter(|(p, _)| *p == id)
                .map(|(_, slots)| slots)
                .or(device.unsettled.as_ref().map(|_| &device.slots))
                .map(Slots::to_proto),
            term_epoch: device.term.map(|term| term.epoch),
            term_sequence: device.term.map(|term| term.sequence),
        });
        let state = AgentState {
            highest_epoch: self.highest_epoch,
            devices: devices.chain(self.strangers.iter().cloned()).collect(),
            revision: self.revision + 1,
            cut_off_ms: u64::try_from(self.cut_off.as_millis()).unwrap_or(u64::MAX),
        };
        self.store.save(state.encode_to_vec().into())?;
        self.revision += 1;
        self.cut_off_on_disk = self.cut_off;
        self.unsaved = false;
        self.unfinished.clear();
        Ok(())
    }
}

/// The slots after a command. `None` if the command is for a slot the centre may not write.
fn change(slots: &Slots, command: &CommandHeader) -> Option<Slots> {
    let mut slots = slots.clone();
    let value = match &command.instruction {
        Instruction::Set(value) => Some(value.clone()),
        Instruction::Release => None,
        Instruction::ShowDefault => {
            slots.unknown = false;
            return Some(slots);
        }
    };
    match (command.source, &command.plan) {
        (SourceClass::Operator, _) => slots.operator = value,
        (SourceClass::ResponsePlan, Some(plan)) => {
            let id = PlanId::new(&plan.plan_id);
            let (priority, distance_m) = (plan.priority, plan.distance_m);
            match value {
                Some(value) => slots.plans.insert(
                    id,
                    Claim {
                        value,
                        priority,
                        distance_m,
                    },
                ),
                None => slots.plans.remove(&id),
            };
        }
        (SourceClass::Algorithm, _) => {
            // An algorithm is back, so the stand-in for it goes.
            slots.local_fallback = None;
            slots.algorithm = value;
        }
        _ => return None,
    }
    Some(slots)
}
