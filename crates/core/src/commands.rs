use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use caudalis_proto::field::{
    AckResult, Command, CommandAck, CommandAction, OutputValue, PlanClaim, SourceClass,
};
use caudalis_proto::{DeviceId, SiteId, Timestamp};
use tracing::{info, warn};

/// How long a command stays valid unless the site is configured otherwise (INV-07).
pub const DEFAULT_VALIDITY: Duration = Duration::from_secs(10);

/// What to do with one slot of a device.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    source: SourceClass,
    plan: Option<PlanClaim>,
    value: Option<OutputValue>,
    /// Instead of all that: see [`show_default`](Self::show_default).
    show_default: bool,
}

impl Order {
    /// Fills the operator slot, or empties it if there is no value.
    pub fn operator(value: Option<OutputValue>) -> Self {
        Self {
            source: SourceClass::Operator,
            plan: None,
            value,
            show_default: false,
        }
    }

    /// Fills the algorithm slot, or empties it if there is no value.
    pub fn algorithm(value: Option<OutputValue>) -> Self {
        Self {
            source: SourceClass::Algorithm,
            plan: None,
            value,
            show_default: false,
        }
    }

    /// Changes no slot. Says that nothing is missing, so a device whose slots are all empty is to
    /// show its default and not blank (ADR 0013).
    pub fn show_default() -> Self {
        Self {
            show_default: true,
            ..Self::algorithm(None)
        }
    }

    /// Adds or replaces one plan's claim, or removes it if there is no value.
    pub fn plan(claim: PlanClaim, value: Option<OutputValue>) -> Self {
        Self {
            source: SourceClass::ResponsePlan,
            plan: Some(claim),
            value,
            show_default: false,
        }
    }
}

/// Identifies one command: device, epoch and sequence.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommandId {
    /// The device it is for.
    pub device: DeviceId,
    /// Lease epoch it was issued under.
    pub epoch: u64,
    /// Its place in the device's sequence.
    pub sequence: u64,
}

impl CommandId {
    /// The command that a reply is about.
    pub fn of_ack(ack: &CommandAck) -> Self {
        Self {
            device: DeviceId::new(&ack.device_id),
            epoch: ack.epoch,
            sequence: ack.sequence,
        }
    }

    /// The identity of a command.
    pub fn of(command: &Command) -> Self {
        Self {
            device: DeviceId::new(&command.device_id),
            epoch: command.epoch(),
            sequence: command.sequence(),
        }
    }
}

/// What the core knows about a command it sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandStatus {
    /// Sent, with no answer yet.
    Pending {
        /// When the command stops being valid.
        expires_at: Timestamp,
    },
    /// The field processor applied it.
    Applied,
    /// It was refused, for this reason.
    Refused(AckResult),
    /// It expired with no answer. The device may or may not have applied it.
    Unconfirmed,
}

/// How many commands were sent, and what became of them. Not of probes. Each counts once, by what
/// was known of it first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Sent.
    pub issued: u64,
    /// Carried out.
    pub applied: u64,
    /// Refused.
    pub refused: u64,
    /// Expired without an answer, or the tenure ended before one came.
    pub unconfirmed: u64,
}

impl std::ops::AddAssign for Tally {
    fn add_assign(&mut self, more: Self) {
        self.issued += more.issued;
        self.applied += more.applied;
        self.refused += more.refused;
        self.unconfirmed += more.unconfirmed;
    }
}

/// Numbers commands, and keeps track of what became of them.
///
/// Only the lease holder may use one. It is the sole sequencer (ADR 0003).
#[derive(Clone, Debug)]
pub struct CommandDesk {
    epoch: u64,
    validity: Duration,
    last_sequence: BTreeMap<DeviceId, u64>,
    sent: BTreeMap<CommandId, CommandStatus>,
    /// Those that wait for an answer, by when they expire.
    pending: BTreeSet<(Timestamp, CommandId)>,
    /// How many gateways get each command.
    gateways: usize,
    /// How many of them said that they do not know the way, for those in `pending`.
    no_way: BTreeMap<CommandId, usize>,
    /// The commands of the algorithm in `sent`, oldest first.
    of_algorithm: VecDeque<CommandId>,
    /// The latest probes, oldest first.
    probes: VecDeque<Probe>,
    tally: Tally,
}

/// How many commands of the algorithm to remember once they are settled. It sends them all day long, and
/// nobody asks for an old one. Operators send few, and those are all kept.
const OF_ALGORITHM: usize = 1_000;

/// How many probes to remember. Each asks for its result within a second.
const PROBES: usize = 20;

/// A command that only shows that commands arrive (spec 013).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// The command.
    pub id: CommandId,
    /// The canary has applied it.
    pub applied: bool,
    /// The sites through whose gateways it came and was answered.
    pub ways: BTreeSet<SiteId>,
}

impl CommandDesk {
    /// Starts a desk for one lease epoch. Sequence numbers begin again at 1.
    pub fn new(epoch: u64, validity: Duration) -> Self {
        Self {
            epoch,
            validity,
            last_sequence: BTreeMap::new(),
            sent: BTreeMap::new(),
            pending: BTreeSet::new(),
            gateways: 1,
            no_way: BTreeMap::new(),
            of_algorithm: VecDeque::new(),
            probes: VecDeque::new(),
            tally: Tally::default(),
        }
    }

    /// Says how many gateways get each command. One, if nobody says so.
    pub fn sent_to(mut self, gateways: usize) -> Self {
        self.gateways = gateways;
        self
    }

    /// Stamps a command for one device and records it as pending.
    pub fn issue(&mut self, now: Timestamp, device: &DeviceId, order: Order) -> Command {
        let command = self.stamp(now, device, order);
        let id = CommandId::of(&command);
        let plan = command.plan.as_ref().map_or("", |p| p.plan_id.as_str());
        let source = command.source_class();
        info!(%device, epoch = id.epoch, plan, sequence = id.sequence, ?source, "command issued");
        let expires_at = now + self.validity;
        self.pending.insert((expires_at, id.clone()));
        if source == SourceClass::Algorithm {
            self.of_algorithm.push_back(id.clone());
            self.forget();
        }
        self.sent.insert(id, CommandStatus::Pending { expires_at });
        self.tally.issued += 1;
        command
    }

    /// Forgets the oldest commands of the algorithm, up to the first that still waits for an answer.
    fn forget(&mut self) {
        while self.of_algorithm.len() > OF_ALGORITHM
            && let Some(oldest) = self.of_algorithm.front()
        {
            if matches!(self.sent.get(oldest), Some(CommandStatus::Pending { .. })) {
                return;
            }
            self.sent.remove(oldest);
            self.of_algorithm.pop_front();
        }
    }

    /// The same for a probe, which comes every second. It is soon forgotten.
    pub fn probe(&mut self, now: Timestamp, canary: &DeviceId, order: Order) -> Command {
        let command = self.stamp(now, canary, order);
        if self.probes.len() == PROBES {
            self.probes.pop_front();
        }
        self.probes.push_back(Probe {
            id: CommandId::of(&command),
            applied: false,
            ways: BTreeSet::new(),
        });
        command
    }

    /// Uses up the next number of a device without a command, to order something else among its commands.
    pub fn reserve(&mut self, device: &DeviceId) -> (u64, u64) {
        let last = self.last_sequence.entry(device.clone()).or_default();
        *last += 1;
        (self.epoch, *last)
    }

    /// How many commands there were.
    pub fn tally(&self) -> Tally {
        self.tally
    }

    /// The tenure is over, and nobody will match an answer to its commands any more.
    pub fn end(mut self) -> Tally {
        self.expire(None);
        self.tally
    }

    /// When a command was issued that has no answer yet.
    pub fn waits_since(&self, id: &CommandId) -> Option<Timestamp> {
        match self.sent.get(id)? {
            CommandStatus::Pending { expires_at } => Some(*expires_at - self.validity),
            _ => None,
        }
    }

    /// The latest probes, oldest first.
    pub fn probes(&self) -> &VecDeque<Probe> {
        &self.probes
    }

    fn stamp(&mut self, now: Timestamp, device: &DeviceId, order: Order) -> Command {
        let Order {
            source,
            plan,
            value,
            show_default,
        } = order;
        let last = self.last_sequence.entry(device.clone()).or_default();
        *last += 1;
        let sequence = *last;
        let expires_at = now + self.validity;
        let action = match value {
            _ if show_default => CommandAction::ShowDefault,
            Some(_) => CommandAction::Set,
            None => CommandAction::Release,
        };
        Command {
            device_id: device.as_str().to_owned(),
            epoch: Some(self.epoch),
            sequence: Some(sequence),
            expires_at_ms: Some(expires_at.as_millis()),
            source_class: Some(source.into()),
            value,
            action: action.into(),
            plan,
        }
    }

    /// Records a reply. Several may arrive for one command, one per path and in any order.
    ///
    /// Returns the command's new status if this changed it.
    pub fn on_ack(&mut self, ack: &CommandAck) -> Option<&CommandStatus> {
        let id = CommandId::of_ack(ack);
        if let Some(probe) = self.probes.iter_mut().find(|probe| probe.id == id) {
            use AckResult::{AlreadyApplied, Applied, StaleSequence};
            // Another probe may have overtaken this one on the other way.
            if matches!(ack.result(), Applied | AlreadyApplied | StaleSequence) {
                probe.applied |= ack.result() != StaleSequence;
                let way = Some(&ack.via_site).filter(|site| !site.is_empty());
                probe.ways.extend(way.map(SiteId::new));
            }
            return None;
        }
        // An unknown command belongs to an earlier epoch or another node.
        let status = self.sent.get_mut(&id)?;
        let settled = match ack.result() {
            // These speak only for one copy. Another may have been applied before it, or
            // may yet be, so they settle nothing.
            AckResult::StaleSequence | AckResult::StaleEpoch | AckResult::StorageFailed => {
                warn!(device = %id.device, epoch = id.epoch, sequence = id.sequence, reason = ?ack.result(), "copy not applied");
                return None;
            }
            // A gateway says this, and not a field processor. Nodes take another version of the
            // road at different moments, so another gateway may know the way.
            AckResult::UnknownDevice if ack.via_site.is_empty() => {
                if !matches!(status, CommandStatus::Pending { .. }) {
                    return None;
                }
                let said = self.no_way.entry(id.clone()).or_default();
                *said += 1;
                if *said < self.gateways {
                    return None;
                }
                CommandStatus::Refused(AckResult::UnknownDevice)
            }
            // A duplicate proves that an earlier copy was applied, even if its own reply
            // was lost.
            AckResult::Applied | AckResult::AlreadyApplied => CommandStatus::Applied,
            refused => CommandStatus::Refused(refused),
        };
        if *status == CommandStatus::Applied || *status == settled {
            return None;
        }
        if let CommandStatus::Pending { expires_at } = *status {
            self.pending.remove(&(expires_at, id.clone()));
            self.no_way.remove(&id);
            match settled {
                CommandStatus::Applied => self.tally.applied += 1,
                _ => self.tally.refused += 1,
            }
        }
        if let CommandStatus::Refused(reason) = &settled {
            warn!(device = %id.device, epoch = id.epoch, plan = ack.plan_id, sequence = id.sequence, ?reason, "command refused");
        }
        *status = settled;
        Some(status)
    }

    /// Marks commands that have expired without an answer.
    pub fn on_tick(&mut self, now: Timestamp) {
        self.expire(Some(now));
    }

    /// Gives up on what has expired by then, or on everything.
    fn expire(&mut self, by: Option<Timestamp>) {
        while let Some((expires_at, _)) = self.pending.first()
            && by.is_none_or(|by| by >= *expires_at)
            && let Some((_, id)) = self.pending.pop_first()
        {
            let no_way = self.no_way.remove(&id).unwrap_or_default();
            warn!(device = %id.device, epoch = id.epoch, sequence = id.sequence, no_way, "command unconfirmed");
            self.sent.insert(id, CommandStatus::Unconfirmed);
            self.tally.unconfirmed += 1;
        }
    }

    /// The commands sent in this epoch and what is known about them. Of those of the algorithm only the
    /// latest.
    pub fn sent(&self) -> &BTreeMap<CommandId, CommandStatus> {
        &self.sent
    }

    /// The epoch this desk issues under.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_proto::field::output_value::Value;

    const NOW: Timestamp = Timestamp::from_millis(5_000);

    fn issue(desk: &mut CommandDesk, device: &str) -> Command {
        desk.issue(
            NOW,
            &device.into(),
            Order::operator(Some(Value::SpeedKmh(80).into())),
        )
    }

    fn status(desk: &CommandDesk) -> &CommandStatus {
        desk.sent().values().next().unwrap()
    }

    /// Two probes ask at once, and on the slower way the second overtakes the first.
    #[test]
    fn a_probe_that_was_overtaken_still_shows_that_its_way_works() {
        let mut desk = CommandDesk::new(7, DEFAULT_VALIDITY);
        let order = || Order::algorithm(Some(Value::Text("CANARY".into()).into()));
        let [first, second] = [(); 2].map(|()| desk.probe(NOW, &"canary".into(), order()));
        let mut answer = |command: &Command, result, site: &str| {
            let mut ack = command.ack(result, "");
            ack.via_site = site.into();
            assert_eq!(desk.on_ack(&ack), None);
        };
        answer(&first, AckResult::Applied, "a");
        answer(&second, AckResult::Applied, "b");
        answer(&first, AckResult::StaleSequence, "b");
        // Being overtaken proves the way, but not that it was carried out.
        answer(&second, AckResult::StaleSequence, "a");
        let third = desk.probe(NOW, &"canary".into(), order());
        let ack = third.ack(AckResult::StaleSequence, "");
        assert_eq!(desk.on_ack(&ack), None);
        let both: BTreeSet<SiteId> = ["a".into(), "b".into()].into();
        let found: Vec<_> = desk.probes().iter().map(|p| (p.applied, &p.ways)).collect();
        assert_eq!(
            found,
            [(true, &both), (true, &both), (false, &BTreeSet::new())]
        );
    }

    #[test]
    fn inv_03_stamps_every_required_field() {
        let mut desk = CommandDesk::new(7, DEFAULT_VALIDITY);
        let header = issue(&mut desk, "s1").header().unwrap();
        assert_eq!((header.epoch, header.sequence), (7, 1));
        assert_eq!(header.source, SourceClass::Operator);
        // INV-07: ten seconds by default.
        assert_eq!(header.expires_at, Timestamp::from_millis(15_000));
    }

    #[test]
    fn sequences_are_per_device_and_increase() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY);
        let sequences = ["s1", "s1", "s2", "s1"].map(|d| issue(&mut desk, d).sequence());
        assert_eq!(sequences, [1, 2, 1, 3]);
    }

    #[test]
    fn a_late_reply_cannot_undo_applied() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY);
        let command = issue(&mut desk, "s1");
        desk.on_ack(&command.ack(AckResult::Applied, ""));
        desk.on_ack(&command.ack(AckResult::StaleSequence, ""));
        desk.on_tick(NOW + DEFAULT_VALIDITY);
        assert_eq!(status(&desk), &CommandStatus::Applied);
    }

    #[test]
    fn a_reply_about_one_copy_proves_nothing() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY);
        // Applied, but that reply was lost. A later command follows, then the slow copy.
        let command = issue(&mut desk, "s1");
        desk.on_ack(&command.ack(AckResult::StaleSequence, ""));
        desk.on_ack(&command.ack(AckResult::StorageFailed, ""));
        assert!(matches!(status(&desk), CommandStatus::Pending { .. }));
        // Nor does it replace a real reason.
        desk.on_ack(&command.ack(AckResult::ControllerRejected, ""));
        desk.on_ack(&command.ack(AckResult::StaleEpoch, ""));
        let refused = CommandStatus::Refused(AckResult::ControllerRejected);
        assert_eq!(status(&desk), &refused);
    }

    #[test]
    fn a_gateway_that_does_not_know_the_way_speaks_only_for_itself() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY).sent_to(2);
        let command = issue(&mut desk, "s1");
        let no_way = command.ack(AckResult::UnknownDevice, "no route");
        assert_eq!(desk.on_ack(&no_way), None);
        assert!(matches!(status(&desk), CommandStatus::Pending { .. }));
        // The other one has passed it on, but the answer is lost.
        desk.on_tick(NOW + DEFAULT_VALIDITY);
        assert_eq!(status(&desk), &CommandStatus::Unconfirmed);
        // Nobody knows the way.
        let command = issue(&mut desk, "s2");
        let no_way = command.ack(AckResult::UnknownDevice, "no route");
        assert_eq!(desk.on_ack(&no_way), None);
        let refused = CommandStatus::Refused(AckResult::UnknownDevice);
        assert_eq!(desk.on_ack(&no_way), Some(&refused));
        // The field processor itself does not have it.
        let command = issue(&mut desk, "s3");
        let unknown = CommandAck {
            via_site: "a".into(),
            ..command.ack(AckResult::UnknownDevice, "")
        };
        assert_eq!(desk.on_ack(&unknown), Some(&refused));
    }

    #[test]
    fn a_duplicate_reply_confirms_when_the_first_was_lost() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY);
        let command = issue(&mut desk, "s1");
        desk.on_ack(&command.ack(AckResult::AlreadyApplied, ""));
        assert_eq!(status(&desk), &CommandStatus::Applied);
    }

    #[test]
    fn silence_becomes_unconfirmed_at_expiry_and_a_late_reply_settles_it() {
        let mut desk = CommandDesk::new(1, DEFAULT_VALIDITY);
        let command = issue(&mut desk, "s1");
        desk.on_tick(NOW + DEFAULT_VALIDITY - Duration::from_millis(1));
        assert!(matches!(status(&desk), CommandStatus::Pending { .. }));
        desk.on_tick(NOW + DEFAULT_VALIDITY);
        assert_eq!(status(&desk), &CommandStatus::Unconfirmed);
        desk.on_ack(&command.ack(AckResult::Applied, ""));
        assert_eq!(status(&desk), &CommandStatus::Applied);
        desk.on_ack(&command.ack(AckResult::AlreadyApplied, ""));
        let refused = issue(&mut desk, "s1");
        assert_eq!(desk.waits_since(&CommandId::of(&refused)), Some(NOW));
        desk.on_ack(&refused.ack(AckResult::ControllerRejected, ""));
        assert_eq!(desk.waits_since(&CommandId::of(&refused)), None);
        desk.probe(NOW, &"canary".into(), Order::algorithm(None));
        // The other copy of the refused one was carried out after all.
        assert_eq!(
            desk.on_ack(&refused.ack(AckResult::Applied, "")),
            Some(&CommandStatus::Applied)
        );
        let tally = Tally {
            issued: 2,
            applied: 0,
            refused: 1,
            unconfirmed: 1,
        };
        assert_eq!(desk.tally(), tally);
        issue(&mut desk, "s1");
        let tally = Tally {
            issued: 3,
            unconfirmed: 2,
            ..tally
        };
        assert_eq!(desk.end(), tally);
    }

    #[test]
    fn ignores_replies_from_another_epoch() {
        let mut old = CommandDesk::new(1, DEFAULT_VALIDITY);
        let stale = issue(&mut old, "s1");
        let mut desk = CommandDesk::new(2, DEFAULT_VALIDITY);
        issue(&mut desk, "s1");
        desk.on_ack(&stale.ack(AckResult::Applied, ""));
        assert!(matches!(status(&desk), CommandStatus::Pending { .. }));
    }
}
