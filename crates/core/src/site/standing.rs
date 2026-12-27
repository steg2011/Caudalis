//! Works out what is wrong now, for the list that operators work from (spec 044).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::alarm::{self, AlarmNotes, Place, Priority};
use caudalis_proto::field::DeviceReport;
use caudalis_proto::{DeviceId, FieldProcessorId, Now, PlanId, Uptime};

use super::{Alarm, SiteCore};
use crate::alarms::{AlarmList, Wrong, alarm};
use crate::projection::plan_entity;
use crate::{LogStore, STALE_AFTER};

/// How often to look.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How often to tell the other nodes.
const TELL_EVERY: Duration = Duration::from_secs(5);
const NO_CONTROL: &str = "no_control";
/// How long nobody must have heard of a node in control. It tells the others every 5 s that it is.
const NO_CONTROL_AFTER: Duration = Duration::from_secs(15);
/// How long another node must have been silent. It is heard several times a second.
const NODE_SILENT_AFTER: Duration = Duration::from_secs(5);
/// Longer than a plan may take to reach its signs, and to be reported.
const PLAN_AFTER: Duration = Duration::from_secs(8);
/// Longer than it takes to send a change to every sign and to hear of it.
const SIGN_AFTER: Duration = Duration::from_secs(2);

/// The list, and what it takes to keep it.
#[derive(Clone, Debug, Default)]
pub(super) struct Noticed {
    list: AlarmList,
    now: Now,
    /// When a node was last known to be in control.
    pub(super) control_at: Uptime,
    /// What has begun and ended, for the history.
    news: Vec<Alarm>,
    look_at: Uptime,
    tell_at: Uptime,
}

pub(super) fn wrong(after: Duration, alarm: alarm::Alarm) -> Wrong {
    Wrong { alarm, after }
}

fn names<'a>(devices: impl IntoIterator<Item = &'a DeviceId>) -> Vec<String> {
    let devices = devices.into_iter();
    devices.map(|device| device.as_str().to_owned()).collect()
}

/// "1 sign" or "7 signs".
fn signs(count: usize) -> String {
    format!("{count} sign{}", if count == 1 { "" } else { "s" })
}

fn sign_alarm(device: &DeviceId, report: &DeviceReport) -> Option<alarm::Alarm> {
    let of = |kind, priority, detail| alarm(kind, device.as_str(), priority, detail);
    let slots = report.slots.as_ref();
    let one = if report.faulty {
        let detail = "The sign is dark or does not answer its field processor".to_owned();
        of("sign_dark", Priority::Medium, detail)
    } else if let Some(refusal) = &report.refusal {
        let detail = format!(
            "The sign refuses what it should show: {}",
            refusal.reason.trim_end_matches('.')
        );
        of("sign_refuses", Priority::Medium, detail)
    } else if slots.is_some_and(|slots| slots.local_maintenance.is_some()) {
        let detail = "Somebody at the cabinet has control of the sign".to_owned();
        of("sign_in_hand", Priority::Low, detail)
    } else if slots.is_some_and(|slots| slots.unknown) {
        let detail = "The sign is blank, because nobody knows what it should show".to_owned();
        of("sign_unknown", Priority::Medium, detail)
    } else {
        return None;
    };
    Some(alarm::Alarm {
        device_ids: vec![device.as_str().to_owned()],
        ..one
    })
}

impl<S: LogStore> SiteCore<S> {
    /// What is wrong now, and what was and nobody has acknowledged. The most urgent first.
    pub fn alarm_list(&self) -> &AlarmList {
        &self.noticed.list
    }

    /// An operator has seen these alarms, named by their keys. Returns those that waited for it. It changes
    /// nothing on the road, so any node may take it.
    pub fn acknowledge_alarms(
        &mut self,
        now: Now,
        operator: &str,
        keys: &[String],
    ) -> Vec<alarm::Alarm> {
        let seen = self.noticed.list.acknowledge(now.wall, operator, keys);
        if !seen.is_empty() {
            self.noticed.tell_at = now.uptime;
            let what: Vec<_> = seen.iter().map(|alarm| alarm.key.as_str()).collect();
            self.alarms.push(Alarm::Acknowledged {
                operator: operator.to_owned(),
                what: what.join(", "),
            });
        }
        seen
    }

    /// Takes what has begun and what has ended since the last time, for the history.
    pub fn take_alarm_news(&mut self) -> Vec<Alarm> {
        std::mem::take(&mut self.noticed.news)
    }

    /// Takes an alarm that somebody else has raised for this node.
    pub fn raise(&mut self, alarm: Alarm) {
        self.alarms.push(alarm);
    }

    /// Takes the list for the other nodes, if it is time to tell them.
    pub fn take_alarm_notes(&mut self, now: Uptime) -> Option<AlarmNotes> {
        if now < self.noticed.tell_at {
            return None;
        }
        self.noticed.tell_at = now + TELL_EVERY;
        Some(AlarmNotes {
            node_id: self.replica.node().as_str().to_owned(),
            alarms: self.noticed.list.all().cloned().collect(),
        })
    }

    /// Takes the list of another node.
    pub fn on_alarm_notes(&mut self, now: Now, notes: &AlarmNotes) {
        if self.replica.knows(&notes.node_id) {
            self.noticed.list.hear(now.wall, &notes.alarms);
        }
    }

    pub(super) fn look_for_wrong(&mut self, now: Now) {
        self.noticed.now = now;
        if self.commander.authority(now.uptime).is_some() {
            self.noticed.control_at = now.uptime;
        }
        if now.uptime < self.noticed.look_at {
            return;
        }
        self.noticed.look_at = now.uptime + LOOK_EVERY;
        let mut found = self.wrong_nodes(now.uptime);
        self.wrong_signs(now.uptime, &mut found);
        self.wrong_plans(now.uptime, &mut found);
        self.wrong_traffic(now.uptime, &mut found);
        let in_control = self.commander.authority(now.uptime).is_some();
        for news in self.noticed.list.look(now, found) {
            // Each node keeps a history. One of them is enough for this.
            if !in_control && news.kind != NO_CONTROL {
                continue;
            }
            let (detail, plan, devices) = (news.detail, news.plan_id, news.device_ids);
            self.noticed.news.push(if news.ended_ms == 0 {
                Alarm::Began {
                    detail,
                    plan,
                    devices,
                }
            } else {
                Alarm::Ended {
                    detail,
                    plan,
                    devices,
                }
            });
        }
    }

    fn wrong_nodes(&self, now: Uptime) -> Vec<Wrong> {
        let mut found = Vec::new();
        let started = self.replica.started_at();
        let control_at = self.noticed.control_at.max(started);
        if now.since(control_at) >= NO_CONTROL_AFTER {
            let detail = "No node is in control: no sign can be changed from here";
            let one = alarm(NO_CONTROL, "all", Priority::Critical, detail);
            found.push(wrong(Duration::ZERO, one));
        }
        for other in self.replica.others() {
            let node = other.node.as_str();
            if now.since(other.heard_at.unwrap_or(started)) >= NODE_SILENT_AFTER {
                let site = other.site.as_str().to_uppercase();
                let detail = format!("Node {node} at site {site} does not answer");
                let one = alarm("node_silent", node, Priority::High, detail);
                found.push(wrong(Duration::ZERO, one));
            }
        }
        if let Some((version, why)) = &self.road_source.missed
            && !self.road_source.waits
        {
            let node = self.replica.node().as_str();
            let detail = format!("Node {node} does not run version {version} of the road: {why}");
            let one = alarm("road_refused", node, Priority::Medium, detail);
            found.push(wrong(Duration::ZERO, one));
        }
        found
    }

    fn wrong_signs(&self, now: Uptime, found: &mut Vec<Wrong>) {
        let homes = self.holders.homes();
        let cabinets = self.live.cabinets();
        let on_road: BTreeSet<_> = self.planner.road.signs().collect();
        // Those that are named with what causes it have no alarm of their own (spec 044, A6).
        let mut named = BTreeSet::new();
        let mut of_field: BTreeMap<&FieldProcessorId, BTreeSet<&DeviceId>> = BTreeMap::new();
        for (device, home) in homes {
            let last = self.live.reporter(device).unwrap_or(home);
            // Detectors are on the road too, but are no signs.
            if on_road.contains(device) {
                of_field.entry(last).or_default().insert(device);
            }
            of_field.entry(home).or_default();
        }
        let started = self.replica.started_at();
        for (field, devices) in &of_field {
            let heard_at = cabinets.get(*field).map_or(started, |c| c.heard_at);
            if now.since(heard_at) < STALE_AFTER {
                continue;
            }
            let count = devices.len();
            let detail = match count {
                0 => format!("Field processor {field} does not answer. No sign depends on it now"),
                _ => format!(
                    "Field processor {field} does not answer. {} cannot be changed or seen",
                    signs(count)
                ),
            };
            let one = alarm("field_silent", field.as_str(), Priority::High, detail);
            let device_ids = names(devices.iter().copied());
            found.push(wrong(Duration::ZERO, alarm::Alarm { device_ids, ..one }));
            named.extend(devices.iter().copied());
        }
        let shared = self.holders.shared().map(|(device, _)| device);
        let undriven = shared.filter(|device| {
            on_road.contains(device)
                && !self.live.heard(now, device)
                && self.holders.holder(now, device).is_none()
        });
        let undriven: BTreeSet<_> = undriven.collect();
        // The others may find one yet.
        let most = self.holders.move_time();
        let late = undriven.iter().copied();
        let late = late.filter(|device| self.live.silent_for(now, device) >= most);
        let late: BTreeSet<_> = late.collect();
        if !late.is_empty() {
            let detail = format!("No field processor drives {}", signs(late.len()));
            let one = alarm("no_holder", "all", Priority::High, detail);
            let device_ids = names(late);
            found.push(wrong(SIGN_AFTER, alarm::Alarm { device_ids, ..one }));
        }
        named.extend(undriven);
        let mut away: BTreeMap<_, BTreeSet<&DeviceId>> = BTreeMap::new();
        for device in on_road {
            if !self.live.heard(now, device) {
                let since = self.live.silent_for(now, device);
                if since >= STALE_AFTER && !named.contains(device) {
                    let detail =
                        "Nothing is heard of the sign, although its field processor answers";
                    let one = alarm("sign_silent", device.as_str(), Priority::Medium, detail);
                    let device_ids = names([device]);
                    found.push(wrong(SIGN_AFTER, alarm::Alarm { device_ids, ..one }));
                }
                continue;
            }
            let Some(report) = self.live.device(device) else {
                continue;
            };
            found.extend(sign_alarm(device, report).map(|one| wrong(SIGN_AFTER, one)));
            if let (Some(home), Some(at)) =
                (self.holders.preferred(device), self.live.reporter(device))
                && home != at
                && self.holders.is_shared(device)
            {
                away.entry(home).or_default().insert(device);
            }
        }
        for (home, devices) in away {
            let detail = format!(
                "{} of field processor {home} on others now",
                match devices.len() {
                    1 => "1 sign is".to_owned(),
                    count => format!("{count} signs are"),
                }
            );
            let one = alarm("signs_moved", home.as_str(), Priority::Low, detail);
            let device_ids = names(devices);
            found.push(wrong(SIGN_AFTER, alarm::Alarm { device_ids, ..one }));
        }
    }

    fn wrong_plans(&self, now: Uptime, found: &mut Vec<Wrong>) {
        let claims = self.live.plans();
        let logged = self.replica.projection();
        let plans = logged.plans();
        let mut push = |kind, plan: &PlanId, detail, devices: Vec<String>| {
            let incident = plans.get(plan).map(|plan| plan.incident_id.as_str());
            let mut incidents = logged.incidents();
            let found_in = incidents.find(|(_, i)| Some(i.incident_id.as_str()) == incident);
            let place = found_in.map(|(corridor, incident)| Place {
                corridor: corridor.to_owned(),
                position_m: incident.position_m,
                lanes: incident.blocked_lanes.clone(),
            });
            let one = alarm::Alarm {
                device_ids: devices,
                plan_id: plan.as_str().to_owned(),
                place,
                ..alarm(kind, plan.as_str(), Priority::High, detail)
            };
            found.push(wrong(PLAN_AFTER, one));
        };
        for (id, plan) in &plans {
            let devices = plan.signs.iter().map(|sign| DeviceId::new(&sign.device_id));
            let missing = devices.filter(|device| {
                let claimed = claims.get(id).is_some_and(|c| c.contains_key(device));
                !claimed || !self.live.available(now, device)
            });
            let missing: BTreeSet<_> = missing.collect();
            if !missing.is_empty() {
                let (count, of) = (missing.len(), plan.signs.len());
                let detail = format!("The plan is not on {count} of its {of} signs");
                push("plan_incomplete", id, detail, names(&missing));
            }
        }
        for (id, values) in &claims {
            let holders = values.keys().filter(|device| self.live.heard(now, device));
            let holders: Vec<_> = holders.collect();
            if !holders.is_empty() && logged.is_deleted(&plan_entity(id)) {
                let detail = format!("The plan has ended, but not on {}", signs(holders.len()));
                push("plan_left", id, detail, names(holders));
            }
        }
    }

    /// Puts something that only happens into the list, if an operator must not miss it. What stands is there
    /// anyway, and the rest is only for the history.
    pub(super) fn note_alarm(&mut self, raised: &Alarm) {
        let node = || self.replica.node().as_str().to_owned();
        let (priority, subject) = match raised {
            Alarm::Rejected { plan, device, .. } => (Priority::High, format!("{plan}/{device}")),
            Alarm::OverrideRefused { device, .. } => (Priority::High, device.to_string()),
            Alarm::ChangeIncomplete { plan, .. } => (Priority::High, plan.to_string()),
            Alarm::HandoverFailed { to } => (Priority::High, to.to_string()),
            Alarm::EpochRefused { device, .. } => (Priority::High, device.to_string()),
            Alarm::BusLost | Alarm::WrongInstallation | Alarm::LogDiskFailed => {
                (Priority::High, node())
            }
            Alarm::SkippedSignReturned { plan, device } => {
                (Priority::Medium, format!("{plan}/{device}"))
            }
            Alarm::OverrideDiffers { device } => (Priority::Medium, device.to_string()),
            Alarm::EventSetAside { event, .. } => (Priority::Medium, event.to_string()),
            Alarm::ShadowMismatch { corridor, .. } | Alarm::Drift { corridor } => {
                (Priority::Low, format!("{}/{corridor}", node()))
            }
            Alarm::NotAcknowledged { .. }
            | Alarm::SignLost { .. }
            | Alarm::RoadRefused { .. }
            | Alarm::WarningsOverridden { .. }
            | Alarm::PlanReplaced { .. }
            | Alarm::FieldOrdered { .. }
            | Alarm::Began { .. }
            | Alarm::Ended { .. }
            | Alarm::Acknowledged { .. }
            | Alarm::DevicesMoved { .. }
            | Alarm::NoHolder { .. } => return,
        };
        let told = raised.told();
        let mut detail = told.detail;
        if let Alarm::BusLost | Alarm::WrongInstallation | Alarm::LogDiskFailed = raised {
            detail = format!("Node {}: {detail}", node());
        } else if let Some(first) = detail.get(..1).map(str::to_uppercase) {
            detail.replace_range(..1, &first);
        }
        let one = alarm::Alarm {
            device_ids: told.devices,
            plan_id: told.plan_id,
            ..alarm(raised.kind(), &subject, priority, detail)
        };
        self.noticed.list.happened(self.noticed.now.wall, one);
    }
}
