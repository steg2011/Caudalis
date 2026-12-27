use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_fp_agent::{AgentConfig, AgentEvent};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, CommandAction, LaneState, OutputValue, Slots, SourceClass,
};
use caudalis_proto::{DeviceId, PlanId, SiteId, Timestamp};

use crate::{Entry, Event, History, Violation};

/// Who can want something of a device. Highest priority first (INV-10).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Maintenance,
    Operator,
    Plan(String),
    Algorithm,
    Fallback,
    /// Nobody knows, so the sign is to be blank (INV-33).
    Unknown,
}

#[derive(Clone, Debug)]
struct Want {
    value: OutputValue,
    priority: u32,
    distance_m: u32,
}

/// One sign at the end of a run.
#[derive(Debug)]
pub struct Sign<'a> {
    /// The plans with a claim on it.
    pub plans: BTreeSet<String>,
    /// The plans that hold it blank, because they do not know it.
    pub blank_for: BTreeSet<String>,
    /// Nobody has said that it may show its default.
    pub unknown: bool,
    /// What an operator set it to.
    pub operator: Option<OutputValue>,
    /// Nothing outranks the plans, so they decide, or the default does.
    pub by_plan_or_default: bool,
    /// What it shows.
    pub shown: Option<&'a OutputValue>,
    /// It shows what its slots call for.
    pub as_wanted: bool,
    /// It is dark.
    pub dark: bool,
}

/// How long a refusal excuses a wrong display: until every sign of the field processor has had
/// its turn. The agent asks one that refuses every second (spec 007, A13).
const TURN: Duration = Duration::from_secs(1);
const MARGIN: Duration = Duration::from_millis(500);
/// How long an agent that has restarted may look for a site, whatever is due.
const GRACE: Duration = Duration::from_secs(10);
/// When an agent first saves for how long it has been without a site.
const SAVED_AFTER: Duration = Duration::from_secs(1);

type Wants = BTreeMap<DeviceId, BTreeMap<Who, Want>>;

/// What one field processor ought to be doing, worked out from the history.
struct Field<'a> {
    config: &'a AgentConfig,
    wants: Wants,
    /// What its disk says, while that is behind.
    on_disk: Option<Wants>,
    /// A command that was refused but that a restart may still carry out.
    in_doubt: Option<&'a Command>,
    /// One that was in doubt when a command for another slot of the same sign was carried out. The
    /// sign need not tell, so what the field processor reports of the plans does.
    maybe: Option<&'a Command>,
    /// Those that were in doubt when it lost sight of the device. They are settled when it has it again.
    away: BTreeMap<DeviceId, &'a Command>,
    /// Its signs were just told that they may show their defaults. If it crashes at that moment,
    /// nobody knows whether that is on its disk.
    defaults_in_doubt: bool,
    /// `wants` as it was before the last event.
    before: Wants,
    /// When it last gave up. That is on its disk unless it says otherwise at once.
    gave_up_at: Option<Timestamp>,
    running: bool,
    sites: BTreeSet<&'a SiteId>,
    /// Since when it has run without a site.
    alone_since: Option<Timestamp>,
    /// Since when it has had none, over restarts.
    lonely_since: Option<Timestamp>,
    /// How much of that it must have counted when it started.
    counted: Duration,
    /// How often it has started since.
    starts: u32,
    /// When it gave up the last thing. It counts no further.
    done_at: Option<Timestamp>,
    /// Its disk is behind, or was when it stopped, so nobody knows what it has counted.
    disk_behind: bool,
    unsure: bool,
    timed_out: bool,
    hold_expired: bool,
}

/// Checks every display against the slot and claim rules (INV-10, INV-11, INV-12, INV-31),
/// and against INV-15 and INV-16.
///
/// The rules are written here a second time, and differently, on purpose. This must not
/// call the agent's own code.
///
/// Returns every sign as it was at the end.
pub fn displays<'a>(
    history: &'a History,
    found: &mut Vec<Violation>,
) -> BTreeMap<&'a DeviceId, Sign<'a>> {
    let mut fields: BTreeMap<&str, Field> = BTreeMap::new();
    let mut owner: BTreeMap<&DeviceId, &str> = BTreeMap::new();
    let mut showing: BTreeMap<&DeviceId, &OutputValue> = BTreeMap::new();
    // What a controller refused last, if it has not changed since.
    let mut refused: BTreeMap<&DeviceId, (&OutputValue, Timestamp)> = BTreeMap::new();
    let mut dark: BTreeSet<&DeviceId> = BTreeSet::new();
    // Devices to look at once everything that happens at this moment has happened.
    let mut touched: BTreeSet<&DeviceId> = BTreeSet::new();
    let mut now = history.start;
    let mut restarting = false;

    let end = [None];
    for entry in history.entries.iter().map(Some).chain(end) {
        if entry.is_none_or(|e| e.at > now) {
            for field in fields.values_mut() {
                field.saved_by(entry.map_or(now, |e| e.at));
            }
            // A refusal is no excuse for giving up.
            let next = entry.map_or(now, |e| e.at);
            let overdue = refused.extract_if(.., |device, (value, at)| {
                let owned_by = owner.get(device);
                let field = owned_by.and_then(|f| fields.get(f));
                let signs = owner.values().filter(|f| Some(*f) == owned_by).count();
                let excused = TURN * u32::try_from(signs).unwrap_or(u32::MAX) + MARGIN;
                next.since(*at) > excused
                    && field.is_some_and(|f| f.running && f.wanted(device) == **value)
            });
            for (device, (value, at)) in overdue {
                found.push(Violation {
                    rule: "display",
                    at: now,
                    detail: format!("{device} was not asked for {value:?} again since {at}"),
                });
            }
            for device in std::mem::take(&mut touched) {
                let Some(field) = owner.get(device).and_then(|f| fields.get_mut(f)) else {
                    continue;
                };
                let shown = showing.get(device).copied();
                if let Some(value) = shown.filter(|_| field.away.contains_key(device)) {
                    // As below: one that is hidden by another changes no sign.
                    field.finish_doubtful(device, value);
                    field.away.remove(device);
                }
                let wanted = field.wanted(device);
                let excused = refused.get(device).is_some_and(|(v, _)| **v == wanted);
                if field.running && shown != Some(&wanted) && !excused {
                    found.push(Violation {
                        rule: "display",
                        at: now,
                        detail: format!("{device} shows {shown:?}, not {wanted:?}"),
                    });
                }
            }
        }
        let Some(Entry { at, event }) = entry else {
            break;
        };
        now = *at;
        let mut report = |rule, detail| {
            found.push(Violation {
                rule,
                at: *at,
                detail,
            })
        };
        match event {
            Event::Configured(config) => {
                // Those that others could drive too have nobody yet.
                let own = config.devices.keys();
                for device in own.filter(|device| !config.shared.contains(*device)) {
                    owner.insert(device, config.id.as_str());
                    touched.insert(device);
                }
                fields.insert(config.id.as_str(), Field::new(config, *at));
            }
            Event::RanBefore { field } => {
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.wants.values_mut().for_each(BTreeMap::clear);
                    field.before = field.wants.clone();
                }
            }
            Event::Decided {
                field,
                command,
                result,
                in_doubt,
                ..
            } => {
                restarting = false;
                if let Some(field) = fields.get_mut(field.as_str()) {
                    // Neither do blank and the default wait for the controller.
                    let blank = command.value.as_ref().is_some_and(OutputValue::is_blank);
                    let empties = [CommandAction::Release, CommandAction::ShowDefault];
                    let release = empties.contains(&command.action()) || blank;
                    let accepted = match result {
                        AckResult::Applied => true,
                        // The release stands. Only what is left was refused.
                        AckResult::ControllerRejected => release,
                        _ => false,
                    };
                    if *in_doubt && !release {
                        // Saved, up to and including this command.
                        field.in_doubt = Some(command);
                        field.on_disk = Some(field.wants.clone());
                    }
                    if accepted || (*in_doubt && release) {
                        // The newest command for a slot decides.
                        let slot = |c: &Command| {
                            let plan = c.plan.as_ref().map(|plan| plan.plan_id.clone());
                            (c.device_id.clone(), c.source_class, plan)
                        };
                        let earlier = field.in_doubt.take().or(field.maybe);
                        field.maybe = earlier.filter(|c| slot(c) != slot(command));
                        field.on_disk = None;
                        field.obey(command);
                        if let Some((device, _)) =
                            owner.get_key_value(&DeviceId::new(&command.device_id))
                        {
                            touched.insert(device);
                        }
                    }
                    field.before = field.wants.clone();
                }
            }
            Event::Took {
                field,
                device,
                slots,
                ..
            } => {
                restarting = false;
                if let Some(field) = fields.get_mut(field.as_str()) {
                    owner.insert(device, field.config.id.as_str());
                    touched.insert(device);
                    if let Some(slots) = slots {
                        field.take(device, slots);
                    }
                }
            }
            Event::Left { device, .. } => {
                owner.remove(device);
                refused.remove(device);
            }
            Event::Maintenance { device, value } => {
                restarting = false;
                let field = owner.get(device).and_then(|f| fields.get_mut(f));
                if let Some(field) = field {
                    let wants = field.wants.entry(device.clone()).or_default();
                    match value {
                        Some(value) => wants.insert(Who::Maintenance, Want::plain(value)),
                        None => wants.remove(&Who::Maintenance),
                    };
                    field.before = field.wants.clone();
                    touched.insert(device);
                }
            }
            Event::Session {
                field,
                site,
                up,
                settles_unknown,
            } => {
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.session(*at, site, *up, &mut report);
                    if *up && !settles_unknown {
                        field.show_defaults(*at);
                        touched.extend(field.config.devices.keys());
                    }
                }
            }
            Event::GaveUp { field, what } => {
                restarting = false;
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.give_up(*at, *what, &mut report);
                    touched.extend(field.config.devices.keys());
                }
            }
            Event::Unsaved { field, unsaved } => {
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.disk_behind = *unsaved;
                    if !unsaved {
                        // A command that is hidden by another changes no sign when a restart
                        // carries it out. Only a controller that refuses would have said so.
                        let absent = field.in_doubt.filter(|command| {
                            let holder = owner.get(&DeviceId::new(&command.device_id));
                            holder != Some(&field.config.id.as_str())
                        });
                        if let Some(command) = absent {
                            let device = DeviceId::new(&command.device_id);
                            field.away.insert(device, command);
                        } else if let Some(command) = field.in_doubt
                            && let Some((device, _)) =
                                showing.get_key_value(&DeviceId::new(&command.device_id))
                            && let Some(value) = showing.get(device).copied()
                        {
                            field.finish_doubtful(device, value);
                        }
                        (field.on_disk, field.in_doubt) = (None, None);
                        field.defaults_in_doubt = false;
                    } else if field.on_disk.is_none() {
                        field.on_disk = Some(field.before.clone());
                    }
                }
            }
            Event::Stopped { field, .. } => {
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.overdue(*at, &mut report);
                    field.stopped(*at);
                }
            }
            Event::Starting { field } => {
                restarting = true;
                if let Some(field) = fields.get_mut(field.as_str()) {
                    field.running = true;
                    field.alone_since = Some(*at);
                    field.starts += 1;
                    (field.timed_out, field.hold_expired, field.done_at) = (false, false, None);
                    // It knows only what it had saved.
                    if let Some(saved) = field.on_disk.take() {
                        field.wants = saved;
                    }
                    field.before = field.wants.clone();
                    touched.extend(field.config.devices.keys());
                }
            }
            Event::StartFailed { field, reason } => {
                report("start-failed", format!("{field}: {reason}"));
            }
            Event::Refused { device, value } => {
                refused.insert(device, (value, *at));
            }
            Event::Dark { device, dark: true } => {
                dark.insert(device);
            }
            Event::Dark { device, .. } => {
                dark.remove(device);
            }
            Event::Known {
                node,
                device,
                plans,
                ..
            } => {
                let field = owner.get(device).and_then(|f| fields.get_mut(f));
                let known = plans.iter().map(PlanId::as_str);
                let field = field.map(|field| {
                    field.learn(device, |field| {
                        known.clone().eq(field.plans_on(device, false).iter())
                    });
                    &*field
                });
                let actual = field.map(|f| f.plans_on(device, false)).unwrap_or_default();
                if !plans.iter().map(PlanId::as_str).eq(actual.iter()) {
                    let detail =
                        format!("{node} knows plans {plans:?} on {device}, not {actual:?}");
                    report("INV-21", detail);
                }
            }
            Event::Showed { device, value, .. } => {
                let field = owner.get(device).and_then(|f| fields.get_mut(f));
                let wanted = field.map(|field| {
                    // One that it had before it stopped is finished only once it has it again.
                    let finishes = restarting || field.config.shared.contains(device);
                    if finishes && field.wanted(device) != *value {
                        if std::mem::take(&mut field.defaults_in_doubt) {
                            field.forget_unknown();
                        }
                        field.finish_doubtful(device, value);
                    }
                    field.learn(device, |field| field.wanted(device) == *value);
                    field.wanted(device)
                });
                if wanted.as_ref() != Some(value) {
                    let rule = if restarting { "INV-15" } else { "display" };
                    let detail = format!("{device} changed to {value:?}, not {wanted:?}");
                    report(rule, detail);
                }
                showing.insert(device, value);
                refused.remove(device);
            }
            _ => {}
        }
    }
    for field in fields.values() {
        let mut report = |rule, detail| {
            found.push(Violation {
                rule,
                at: now,
                detail,
            })
        };
        field.overdue(now, &mut report);
    }
    let sign = |(device, field): (&&'a DeviceId, &&str)| {
        let (device, field) = (*device, fields.get(field)?);
        let shown = showing.get(device).copied();
        let highest = field.wants.get(device).and_then(|w| w.keys().next());
        let sign = Sign {
            plans: field.plans_on(device, false),
            blank_for: field.plans_on(device, true),
            unknown: field
                .wants
                .get(device)
                .is_some_and(|wants| wants.contains_key(&Who::Unknown)),
            operator: field
                .wants
                .get(device)
                .and_then(|wants| wants.get(&Who::Operator))
                .map(|want| want.value.clone()),
            by_plan_or_default: matches!(highest, None | Some(Who::Plan(_) | Who::Unknown)),
            shown,
            as_wanted: shown == Some(&field.wanted(device)),
            dark: dark.contains(device),
        };
        Some((device, sign))
    };
    owner.iter().filter_map(sign).collect()
}

impl Want {
    fn plain(value: &OutputValue) -> Self {
        Self {
            value: value.clone(),
            priority: 0,
            distance_m: 0,
        }
    }
}

type Report<'r> = &'r mut dyn FnMut(&'static str, String);

impl<'a> Field<'a> {
    fn new(config: &'a AgentConfig, at: Timestamp) -> Self {
        // Nothing is saved yet.
        let unknown = || BTreeMap::from([(Who::Unknown, Want::plain(&OutputValue::blank()))]);
        let devices = config.devices.keys();
        let wants: Wants = devices.map(|id| (id.clone(), unknown())).collect();
        Self {
            config,
            before: wants.clone(),
            wants,
            on_disk: None,
            in_doubt: None,
            maybe: None,
            away: BTreeMap::new(),
            defaults_in_doubt: false,
            gave_up_at: None,
            running: true,
            sites: BTreeSet::new(),
            alone_since: Some(at),
            lonely_since: Some(at),
            counted: Duration::ZERO,
            starts: 0,
            done_at: None,
            disk_behind: false,
            unsure: false,
            timed_out: false,
            hold_expired: false,
        }
    }

    /// It takes a device over, and goes on with what it is told.
    fn take(&mut self, device: &DeviceId, slots: &Slots) {
        let mut wants = BTreeMap::new();
        let mut want = |who, value: &Option<OutputValue>| {
            if let Some(value) = value {
                wants.insert(who, Want::plain(value));
            }
        };
        want(Who::Operator, &slots.operator);
        want(Who::Algorithm, &slots.algorithm);
        want(Who::Fallback, &slots.local_fallback);
        if slots.unknown {
            want(Who::Unknown, &Some(OutputValue::blank()));
        }
        for plan in &slots.plans {
            if let (Some(claim), Some(value)) = (&plan.claim, &plan.value) {
                let want = Want {
                    value: value.clone(),
                    priority: claim.priority,
                    distance_m: claim.distance_m,
                };
                wants.insert(Who::Plan(claim.plan_id.clone()), want);
            }
        }
        let of_it = |command: &&Command| command.device_id == device.as_str();
        self.in_doubt = self.in_doubt.filter(|command| !of_it(command));
        self.maybe = self.maybe.filter(|command| !of_it(command));
        self.away.remove(device);
        for all in [
            Some(&mut self.wants),
            Some(&mut self.before),
            self.on_disk.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            all.insert(device.clone(), wants.clone());
        }
    }

    /// A site that will never say so has come: all signs may show their defaults.
    fn show_defaults(&mut self, at: Timestamp) {
        self.saved_by(at);
        self.gave_up_at = Some(at);
        self.defaults_in_doubt = true;
        self.forget_unknown();
    }

    fn forget_unknown(&mut self) {
        for wants in self.wants.values_mut() {
            wants.remove(&Who::Unknown);
        }
    }

    fn obey(&mut self, command: &Command) {
        if command.action() == CommandAction::ShowDefault {
            let device = DeviceId::new(&command.device_id);
            if let Some(wants) = self.wants.get_mut(&device) {
                wants.remove(&Who::Unknown);
            }
            return;
        }
        let who = match (command.source_class(), &command.plan) {
            (SourceClass::Operator, _) => Who::Operator,
            (SourceClass::Algorithm, _) => Who::Algorithm,
            (SourceClass::ResponsePlan, Some(plan)) => Who::Plan(plan.plan_id.clone()),
            _ => return,
        };
        let device = DeviceId::new(&command.device_id);
        let wants = self.wants.entry(device).or_default();
        if who == Who::Algorithm {
            wants.remove(&Who::Fallback);
        }
        match &command.value {
            Some(value) if command.action() != CommandAction::Release => {
                let plan = command.plan.as_ref();
                let want = Want {
                    value: value.clone(),
                    priority: plan.map_or(0, |p| p.priority),
                    distance_m: plan.map_or(0, |p| p.distance_m),
                };
                wants.insert(who, want);
            }
            _ => {
                wants.remove(&who);
            }
        }
    }

    /// Carries out the command in doubt, if that explains the value on display.
    fn finish_doubtful(&mut self, device: &DeviceId, value: &OutputValue) {
        let doubtful = self.in_doubt.filter(|c| c.device_id == device.as_str());
        let doubtful = doubtful.or_else(|| self.away.get(device).copied());
        if let Some(command) = doubtful {
            let without = self.wants.clone();
            self.obey(command);
            if self.wanted(device) == *value {
                self.in_doubt = None;
                self.away.remove(device);
                // Whatever happens next, another restart would do the same again.
                self.before = self.wants.clone();
            } else {
                self.wants = without;
            }
        }
    }

    /// Carries out the command that may have been, if that explains what was seen and nothing else does.
    fn learn(&mut self, device: &DeviceId, explained: impl Fn(&Self) -> bool) {
        let maybe = self.maybe.filter(|c| c.device_id == device.as_str());
        if let Some(command) = maybe
            && !explained(self)
        {
            let without = self.wants.clone();
            self.obey(command);
            if explained(self) {
                (self.maybe, self.before) = (None, self.wants.clone());
            } else {
                self.wants = without;
            }
        }
    }

    fn session(&mut self, at: Timestamp, site: &'a SiteId, up: bool, report: Report) {
        if up {
            self.overdue(at, report);
            self.sites.insert(site);
            (self.alone_since, self.lonely_since) = (None, None);
            (self.counted, self.starts, self.unsure) = (Duration::ZERO, 0, false);
            (self.timed_out, self.hold_expired, self.done_at) = (false, false, None);
        } else {
            self.sites.remove(site);
            if self.running && self.sites.is_empty() && self.alone_since.is_none() {
                (self.alone_since, self.lonely_since) = (Some(at), Some(at));
            }
        }
    }

    /// It has stopped. What it saved last is at least half of what this run has added, or nothing if
    /// that was less than a second.
    fn stopped(&mut self, at: Timestamp) {
        if let Some(since) = self.alone_since.take() {
            let alone = self.done_at.unwrap_or(at).since(since);
            if self.starts > 0 || alone > SAVED_AFTER {
                self.counted += alone / 2;
            }
        }
        self.lonely_since = self.lonely_since.or(Some(at));
        self.unsure |= self.disk_behind;
        self.running = false;
        self.sites.clear();
    }

    /// The longest it may wait in this run (spec 015, A1).
    fn patience(&self, limit: Duration) -> Duration {
        let counted = if self.unsure {
            Duration::ZERO
        } else {
            self.counted
        };
        if counted > limit + GRACE {
            return Duration::ZERO;
        }
        limit.saturating_sub(counted).max(GRACE.min(limit))
    }

    /// INV-16: not before its time, and with the right effect.
    fn give_up(&mut self, at: Timestamp, what: AgentEvent, report: Report) {
        self.overdue(at, report);
        let (limit, done) = match what {
            AgentEvent::AlgorithmTimedOut => (self.config.algorithm_timeout, &mut self.timed_out),
            AgentEvent::HoldExpired => (self.config.claim_hold, &mut self.hold_expired),
        };
        *done = true;
        if what == AgentEvent::HoldExpired {
            self.done_at = Some(at);
        }
        // It counts a second for each restart, which may have been faster.
        let alone = self.lonely_since.map(|since| at.since(since));
        let most = alone.map(|alone| alone + Duration::from_secs(1) * self.starts);
        if !self.unsure && most.is_none_or(|most| most + tolerance(limit) < limit) {
            report("INV-16", format!("{what:?} after {alone:?} alone"));
        }
        self.saved_by(at);
        self.gave_up_at = Some(at);
        for (device, wants) in &mut self.wants {
            match what {
                AgentEvent::AlgorithmTimedOut => {
                    let fallback = self.config.devices.get(device);
                    let fallback = fallback.and_then(|d| d.fallback.as_ref());
                    if wants.remove(&Who::Algorithm).is_some()
                        && let Some(value) = fallback
                    {
                        wants.insert(Who::Fallback, Want::plain(value));
                    }
                }
                AgentEvent::HoldExpired => {
                    wants.retain(|who, _| *who == Who::Maintenance);
                    wants.insert(Who::Unknown, Want::plain(&OutputValue::blank()));
                }
            }
        }
    }

    /// What it gave up before this moment is on its disk.
    fn saved_by(&mut self, at: Timestamp) {
        if self.gave_up_at.take_if(|gave_up| *gave_up < at).is_some() {
            self.before = self.wants.clone();
            self.defaults_in_doubt &= self.on_disk.is_some();
        }
    }

    /// INV-16: has it held on for too long?
    fn overdue(&self, at: Timestamp, report: Report) {
        let Some(since) = self.alone_since.filter(|_| self.running) else {
            return;
        };
        let alone = at.since(since);
        for (limit, done) in [
            (self.config.algorithm_timeout, self.timed_out),
            (self.config.claim_hold, self.hold_expired),
        ] {
            if !done && alone > self.patience(limit) + tolerance(limit) {
                let id = &self.config.id;
                report("INV-16", format!("{id} did nothing after {alone:?} alone"));
            }
        }
    }

    /// The plans with a claim on a device, those that hold it blank or the others.
    fn plans_on(&self, device: &DeviceId, blank: bool) -> BTreeSet<String> {
        let wants = self.wants.get(device).into_iter().flatten();
        let plans = wants.filter_map(|(who, want)| match who {
            Who::Plan(id) if want.value.is_blank() == blank => Some(id.clone()),
            _ => None,
        });
        plans.collect()
    }

    /// What a device should show.
    fn wanted(&self, device: &DeviceId) -> OutputValue {
        let default = self.config.devices.get(device).map(|d| d.default.clone());
        let default = default.unwrap_or_default();
        let Some(wants) = self.wants.get(device) else {
            return default;
        };
        let plans: Vec<&Want> = wants
            .iter()
            .filter(|(who, _)| matches!(who, Who::Plan(_)))
            .map(|(_, want)| want)
            .collect();
        // `Who` is in order of priority, so the first is the one that counts.
        match wants.iter().next() {
            None => default,
            Some((Who::Plan(_), _)) => together(&plans).unwrap_or(default),
            Some((_, want)) => want.value.clone(),
        }
    }
}

/// Clocks may run at a different rate, and timers are looked at now and then.
fn tolerance(limit: Duration) -> Duration {
    limit / 500 + Duration::from_millis(100)
}

/// Settles the claims of several plans, given in order of plan ID.
fn together(plans: &[&Want]) -> Option<OutputValue> {
    // A plan that does not know the sign has no say if there is one that does.
    let knowing = plans.iter().copied().filter(|want| !want.value.is_blank());
    let knowing: Vec<_> = knowing.collect();
    let plans = if knowing.is_empty() { plans } else { &knowing };
    let values = || plans.iter().filter_map(|want| want.value.value.as_ref());
    // ADR 0018: closed, an arrow, the lowest speed, open. Text has no order of its own.
    let lane = |state: LaneState| Value::Lane(state.into());
    if values().any(|v| *v == lane(LaneState::Closed)) {
        return Some(lane(LaneState::Closed).into());
    }
    let plain = |v: &Value| matches!(v, Value::SpeedKmh(_)) || *v == lane(LaneState::Open);
    // Text, or arrows that may disagree. A later one must be strictly better to win.
    let mut best: Option<&Want> = None;
    for want in plans {
        if want.value.value.as_ref().is_some_and(plain) {
            continue;
        }
        let better = best.is_none_or(|best| {
            want.priority > best.priority
                || (want.priority == best.priority && want.distance_m < best.distance_m)
        });
        if better {
            best = Some(want);
        }
    }
    let speeds = values().filter_map(|v| match v {
        Value::SpeedKmh(kmh) => Some(*kmh),
        _ => None,
    });
    if let (None, Some(lowest)) = (best, speeds.min()) {
        return Some(Value::SpeedKmh(lowest).into());
    }
    best.or(plans.first().copied())
        .map(|want| want.value.clone())
}
