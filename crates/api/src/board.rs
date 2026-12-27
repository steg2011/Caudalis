use std::collections::{BTreeMap, VecDeque};

use axum::extract::ws::Utf8Bytes;
use caudalis_core::{Alarm as CoreAlarm, LogStore, PlanStatus, SiteCore};
use caudalis_proto::api::{
    Alarm, Device, Incident, Incidents, NodeStatus, Plan, PlanProgress, Plans, RoadStatus,
    ShadowCount, Update, View, WatchMessage, watch_message::Message,
};
use caudalis_proto::{NodeId, Now, PlanId, Uptime};
use prost::Name;
use tokio::sync::broadcast;
use tracing::error;

use crate::to_json;

/// How many alarms to keep (spec 008, A10).
pub(crate) const ALARMS: usize = 1_000;
/// How many updates a watcher may be behind before it gets a new snapshot instead.
const BEHIND: usize = 64;

/// What a node knows, with the devices that changed since somebody last looked.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Look {
    /// It is another core than the last time, so nothing that was known of devices counts.
    pub anew: bool,
    pub status: NodeStatus,
    pub devices: Vec<Device>,
    pub incidents: Vec<Incident>,
    pub plans: Vec<Plan>,
}

/// When somebody last looked.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    /// The node, and when it started. A site may go on to another node (spec 034, A11).
    core: Option<(NodeId, Uptime)>,
    changes: u64,
    then: Uptime,
}

/// Reads the core. Runs in the node's own loop, so it takes only what has changed of what
/// there can be much of.
pub(crate) fn look<S: LogStore>(core: &SiteCore<S>, now: Now, seen: Seen) -> (Look, Seen) {
    let live = core.live();
    let core_now = (core.replica().node().clone(), core.replica().started_at());
    let anew = seen.core.as_ref() != Some(&core_now);
    let seen = if anew { Seen::default() } else { seen };
    let changed = live.changed_since(seen.changes, seen.then, now.uptime);
    let devices = changed.map(|(report, silent)| Device {
        report: Some(report.clone()),
        silent,
    });
    let incidents = core.projection().incidents();
    let incidents = incidents.map(|(corridor, incident)| Incident {
        corridor: corridor.to_owned(),
        incident: Some(incident.clone()),
    });
    let plans = core.projection().plans().into_iter();
    let plans = plans.map(|(id, plan)| {
        let (progress, missing) = progress(core, &id);
        Plan {
            plan: Some(plan.clone()),
            progress: progress.into(),
            missing,
        }
    });
    let look = Look {
        anew,
        status: status(core, now),
        devices: devices.collect(),
        incidents: incidents.collect(),
        plans: plans.collect(),
    };
    let seen = Seen {
        core: Some(core_now),
        changes: live.changes(),
        then: now.uptime,
    };
    (look, seen)
}

fn progress<S: LogStore>(core: &SiteCore<S>, plan: &PlanId) -> (PlanProgress, Vec<String>) {
    match core.plan_status(plan) {
        None => (PlanProgress::Unknown, Vec::new()),
        Some(PlanStatus::Sending) => (PlanProgress::Sending, Vec::new()),
        Some(PlanStatus::Applied) => (PlanProgress::Applied, Vec::new()),
        Some(PlanStatus::PartiallyApplied(devices)) => {
            let missing = devices.iter().map(|d| d.as_str().to_owned());
            (PlanProgress::Partial, missing.collect())
        }
    }
}

fn status<S: LogStore>(core: &SiteCore<S>, now: Now) -> NodeStatus {
    let epoch = core.in_control(now.uptime);
    let lease = core.commander().lease();
    let shadow = core.shadow_releases().map(|release| {
        let counts = core.shadow_counts(release);
        ShadowCount {
            release: release.to_owned(),
            compared: counts.compared,
            mismatched: counts.mismatched,
            agreed: counts.agreed,
            apart: counts.apart,
            quiet: counts.quiet,
            no_detectors: counts.no_detectors,
            changed: counts.changed.iter().map(ToString::to_string).collect(),
            differed: counts.differed.iter().map(ToString::to_string).collect(),
            blind: counts.blind,
        }
    });
    let source = core.road_source();
    let missed = source.missed.as_ref();
    NodeStatus {
        node_id: core.replica().node().as_str().to_owned(),
        site_id: lease.site().as_str().to_owned(),
        release: core.release().to_owned(),
        ready: core.serves(now.uptime),
        in_control: epoch.is_some(),
        epoch: epoch.unwrap_or_default(),
        site_in_control: lease
            .last_site()
            .map(|site| site.as_str().to_owned())
            .unwrap_or_default(),
        shadow: shadow.collect(),
        lab: core.lab(),
        shadow_steps: core.shadow_steps(),
        // The core knows nothing of it.
        history: None,
        road: Some(RoadStatus {
            version: core.road().version,
            assignment: source.assignment,
            other_site: source.other_site,
            file: source.version == 0,
            wanted: missed.map(|(version, _)| *version).unwrap_or_default(),
            problem: missed.map(|(_, why)| why.clone()).unwrap_or_default(),
            kept: source
                .kept
                .iter()
                .map(|sign| sign.as_str().to_owned())
                .collect(),
        }),
    }
}

/// An alarm as the API shows it.
pub fn alarm(number: u64, at_ms: u64, alarm: &CoreAlarm) -> Alarm {
    let one = |device: &caudalis_proto::DeviceId| vec![device.as_str().to_owned()];
    let (plan, devices, detail) = match alarm {
        CoreAlarm::NotAcknowledged { plan, devices } => (
            plan.as_str(),
            devices.iter().map(|d| d.as_str().to_owned()).collect(),
            "signs did not confirm the plan or its removal in time".to_owned(),
        ),
        CoreAlarm::Rejected {
            plan,
            device,
            reason,
        } => (plan.as_str(), one(device), reason.clone()),
        CoreAlarm::SignLost { plan, device } => (
            plan.as_str(),
            one(device),
            "the sign no longer shows the plan: ask for a new proposal".to_owned(),
        ),
        CoreAlarm::SkippedSignReturned { plan, device } => (
            plan.as_str(),
            one(device),
            "a sign that the plan left out works again: ask for a new proposal".to_owned(),
        ),
        CoreAlarm::EventSetAside { event, reason } => {
            ("", Vec::new(), format!("event {event}: {reason}"))
        }
        CoreAlarm::Drift { corridor } => (
            "",
            Vec::new(),
            format!("corridor {corridor} differed from the active node and was repaired"),
        ),
        CoreAlarm::ShadowMismatch { corridor, round } => (
            "",
            Vec::new(),
            format!("corridor {corridor}, round {round}: this release acts differently"),
        ),
        CoreAlarm::BusLost => (
            "",
            Vec::new(),
            "nothing reaches this node: its bus server has failed".to_owned(),
        ),
        CoreAlarm::WrongInstallation => (
            "",
            Vec::new(),
            "the lease store is of another installation, by its kind or its network: this node \
             takes no control"
                .to_owned(),
        ),
        CoreAlarm::RoadRefused { version, problem } => (
            "",
            Vec::new(),
            format!("this node does not run version {version} of the road: {problem}"),
        ),
        CoreAlarm::LogDiskFailed => ("", Vec::new(), "this node cannot save events".to_owned()),
        CoreAlarm::OverrideRefused { device, reason } => ("", one(device), reason.clone()),
        CoreAlarm::OverrideDiffers { device } => (
            "",
            one(device),
            "the event log now says what the device holds".to_owned(),
        ),
        CoreAlarm::HandoverFailed { to } => {
            ("", Vec::new(), format!("control did not pass to site {to}"))
        }
        CoreAlarm::EpochRefused { device, epoch } => (
            "",
            one(device),
            format!(
                "it has seen a higher epoch than {epoch}, so it takes no command from this node"
            ),
        ),
        CoreAlarm::WarningsOverridden {
            plan,
            operator,
            reason,
            warnings,
        } => {
            let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
            let warnings = warnings.join("; ");
            let detail =
                format!("{operator} confirmed it because \"{reason}\", in spite of: {warnings}");
            (plan.as_str(), Vec::new(), detail)
        }
        CoreAlarm::PlanReplaced { plan, before } => (
            plan.as_str(),
            Vec::new(),
            format!("it has taken the place of plan {before}"),
        ),
        CoreAlarm::ChangeIncomplete { plan, before } => (
            plan.as_str(),
            Vec::new(),
            format!(
                "the changed plan did not reach every sign, so plan {before} is still in force too: \
                 clear that by hand"
            ),
        ),
        CoreAlarm::FieldOrdered {
            field,
            operator,
            what,
        } => (
            "",
            Vec::new(),
            format!("{operator} asked field processor {field}: {what}"),
        ),
        CoreAlarm::DevicesMoved { to, devices } => (
            "",
            devices.iter().map(|id| id.as_str().to_owned()).collect(),
            format!("field processor {to} drives these signs now"),
        ),
        CoreAlarm::NoHolder { devices } => (
            "",
            devices.iter().map(|id| id.as_str().to_owned()).collect(),
            "no field processor drives these signs, and none has room for them or can reach them"
                .to_owned(),
        ),
    };
    Alarm {
        number,
        at_ms,
        kind: alarm.kind().to_owned(),
        plan_id: plan.to_owned(),
        devices,
        detail,
    }
}

/// The copy that readers are served from, and the watchers who follow it (spec 008, A4).
pub(crate) struct Board {
    status: NodeStatus,
    devices: BTreeMap<String, Device>,
    incidents: Vec<Incident>,
    plans: Vec<Plan>,
    alarms: VecDeque<Alarm>,
    raised: u64,
    /// What watchers get. Replaced to be rid of them all.
    updates: broadcast::Sender<Utf8Bytes>,
    /// The view as JSON, until something changes.
    view: Option<Utf8Bytes>,
}

impl Board {
    pub fn new() -> Self {
        Self {
            status: NodeStatus::default(),
            devices: BTreeMap::new(),
            incidents: Vec::new(),
            plans: Vec::new(),
            alarms: VecDeque::new(),
            raised: 0,
            updates: broadcast::channel(BEHIND).0,
            view: None,
        }
    }

    pub fn status(&self) -> &NodeStatus {
        &self.status
    }

    fn view(&self) -> View {
        View {
            status: Some(self.status.clone()),
            devices: self.devices.values().cloned().collect(),
            incidents: self.incidents.clone(),
            plans: self.plans.clone(),
            alarms: self.alarms.iter().cloned().collect(),
        }
    }

    /// A first message, and what follows it.
    pub fn watch(&mut self) -> (Utf8Bytes, broadcast::Receiver<Utf8Bytes>) {
        let view = self.view_json();
        // A `WatchMessage` with the view in it.
        let snapshot = format!("{{\"snapshot\":{view}}}").into();
        (snapshot, self.updates.subscribe())
    }

    /// The view as JSON. Made once for all who ask before something changes.
    pub fn view_json(&mut self) -> Utf8Bytes {
        let view = self.view.take();
        let view = view.unwrap_or_else(|| encode(&self.view()));
        self.view = Some(view.clone());
        view
    }

    /// Takes what the core knows now, and the alarms since the last time.
    pub fn take(&mut self, look: Look, alarms: &[(u64, CoreAlarm)]) {
        if look.anew && !self.devices.is_empty() {
            // Nobody can be told that a device is not known any more.
            self.devices.clear();
            self.view = None;
            self.dismiss();
        }
        let mut update = Update::default();
        if look.status != self.status {
            update.status = Some(look.status.clone());
            self.status = look.status;
        }
        for device in look.devices {
            let id = device.report.as_ref().map(|r| r.device_id.clone());
            let id = id.unwrap_or_default();
            if self.devices.get(&id) != Some(&device) {
                update.devices.push(device.clone());
                self.devices.insert(id, device);
            }
        }
        if look.incidents != self.incidents {
            let incidents = look.incidents.clone();
            update.incidents = Some(Incidents { incidents });
            self.incidents = look.incidents;
        }
        if look.plans != self.plans {
            let plans = look.plans.clone();
            update.plans = Some(Plans { plans });
            self.plans = look.plans;
        }
        for (at_ms, raised) in alarms {
            self.raised += 1;
            let raised = alarm(self.raised, *at_ms, raised);
            update.alarms.push(raised.clone());
            self.alarms.push_back(raised);
            if self.alarms.len() > ALARMS {
                self.alarms.pop_front();
            }
        }
        if update != Update::default() {
            self.view = None;
            if self.updates.receiver_count() > 0 {
                // Nobody may be left by now.
                let _ = self.updates.send(encode(&WatchMessage {
                    message: Some(Message::Update(update)),
                }));
            }
        }
        if !self.status.ready {
            self.dismiss();
        }
    }

    /// The node does not answer. What it last said of itself may no longer be true.
    pub fn lost(&mut self) {
        self.status.ready = false;
        self.status.in_control = false;
        self.status.epoch = 0;
        self.view = None;
        self.dismiss();
    }

    /// Ends the connections of all watchers (INV-24).
    fn dismiss(&mut self) {
        self.updates = broadcast::channel(BEHIND).0;
    }
}

fn encode(message: &impl Name) -> Utf8Bytes {
    match to_json(message) {
        Ok(json) => json.into(),
        Err(error) => {
            // It is made from our own schema.
            error!(%error, "message not encoded");
            Utf8Bytes::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::field::DeviceReport;
    use caudalis_proto::field::output_value::Value;
    use proptest::prelude::*;
    use tokio::sync::broadcast::error::TryRecvError;

    use super::*;
    use crate::from_json;

    /// Does what a console does with what it is told.
    fn follow(view: &mut View, message: &str) {
        let message: WatchMessage = from_json(message.as_bytes()).unwrap();
        let update = match message.message.unwrap() {
            Message::Snapshot(snapshot) => return *view = snapshot,
            Message::Update(update) => update,
        };
        if update.status.is_some() {
            view.status = update.status;
        }
        let id = |device: &Device| device.report.as_ref().unwrap().device_id.clone();
        for device in update.devices {
            view.devices.retain(|known| id(known) != id(&device));
            view.devices.push(device);
        }
        view.devices.sort_by_key(id);
        if let Some(all) = update.incidents {
            view.incidents = all.incidents;
        }
        if let Some(all) = update.plans {
            view.plans = all.plans;
        }
        view.alarms.extend(update.alarms);
        let surplus = view.alarms.len().saturating_sub(ALARMS);
        view.alarms.drain(..surplus);
    }

    fn looks() -> impl Strategy<Value = (Look, usize)> {
        let device = (0..4_u8, 0..3_u32, any::<bool>()).prop_map(|(n, kmh, silent)| Device {
            report: Some(DeviceReport {
                device_id: format!("s{n}"),
                output: Some(Value::SpeedKmh(kmh).into()),
                ..DeviceReport::default()
            }),
            silent,
        });
        let incidents = prop::collection::vec(0..3_u8, 0..3).prop_map(|corridors| {
            let incident = |n: &u8| Incident {
                corridor: n.to_string(),
                incident: None,
            };
            corridors.iter().map(incident).collect()
        });
        let plans = prop::collection::vec(0..5_i32, 0..3).prop_map(|progress| {
            let plan = |n: &i32| Plan {
                progress: *n,
                ..Plan::default()
            };
            progress.iter().map(plan).collect()
        });
        let alarms = prop_oneof![5 => 0..3_usize, 1 => 990..1_010_usize];
        let devices = prop::collection::vec(device, 0..4);
        (0..3_u64, devices, incidents, plans, alarms).prop_map(
            |(epoch, devices, incidents, plans, alarms)| {
                let status = NodeStatus {
                    ready: true,
                    epoch,
                    ..NodeStatus::default()
                };
                let look = Look {
                    anew: false,
                    status,
                    devices,
                    incidents,
                    plans,
                };
                (look, alarms)
            },
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Spec 008 AC6: whoever applies every update has what a new watcher gets, however far
        /// behind they were at times.
        #[test]
        fn a_watcher_has_what_a_new_one_gets(
            steps in prop::collection::vec((looks(), prop::bool::weighted(0.2)), 1..200),
            joins in 0..100_usize,
        ) {
            let mut board = Board::new();
            let mut watcher = None;
            for (step, ((look, alarms), reads)) in steps.into_iter().enumerate() {
                board.take(look, &vec![(1, CoreAlarm::BusLost); alarms]);
                if step == joins {
                    let (snapshot, updates) = board.watch();
                    let mut view = View::default();
                    follow(&mut view, &snapshot);
                    watcher = Some((view, updates));
                }
                let Some((view, updates)) = watcher.as_mut().filter(|_| reads) else {
                    continue;
                };
                loop {
                    match updates.try_recv() {
                        Ok(update) => follow(view, &update),
                        Err(TryRecvError::Lagged(_)) => {
                            let (snapshot, later) = board.watch();
                            follow(view, &snapshot);
                            *updates = later;
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Closed) => panic!("sent away"),
                    }
                }
                prop_assert_eq!(&*view, &board.view());
            }
        }
    }

    #[test]
    fn a_node_that_is_not_ready_sends_watchers_away() {
        let mut board = Board::new();
        let ready = |ready| Look {
            status: NodeStatus {
                ready,
                ..NodeStatus::default()
            },
            ..Look::default()
        };
        board.take(ready(true), &[]);
        let (_, mut updates) = board.watch();
        board.take(ready(true), &[]);
        assert_eq!(updates.try_recv(), Err(TryRecvError::Empty));
        board.take(ready(false), &[]);
        assert!(updates.try_recv().is_ok());
        assert_eq!(updates.try_recv(), Err(TryRecvError::Closed));
    }
}
