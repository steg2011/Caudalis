use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::PlanValues;
use caudalis_proto::field::{DeviceReport, OutputValue, PlanValue, StateReport};
use caudalis_proto::{DeviceId, FieldProcessorId, PlanId, Uptime};

/// How long a device may go unreported before it counts as unavailable. Field processors
/// report everything every 5 s, so this allows for two lost reports.
pub const STALE_AFTER: Duration = Duration::from_secs(12);

/// How long a field processor must have been silent before any other start of it is believed,
/// even one that by its clock and its counts is earlier: its disk or its clock may have been
/// lost. Longer than any message can be on its way.
pub const FORGET_AFTER: Duration = Duration::from_secs(60);

/// What a site knows of a field processor, from its reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cabinet {
    /// The devices it reports on.
    pub devices: BTreeSet<DeviceId>,
    /// When it was last heard.
    pub heard_at: Uptime,
    /// When it started, by its own clock.
    pub started_at_ms: u64,
    /// It cannot save what it does.
    pub unsaved: bool,
    /// Grows with everything that it saves.
    pub revision: u64,
}

/// When a report was made, and in what state its field processor was.
#[derive(Clone, Copy, Debug)]
struct Word {
    /// Revision and serial number of the report.
    version: (u64, u64),
    boot: u64,
    started_at_ms: u64,
    unsaved: bool,
    heard_at: Uptime,
}

impl Word {
    fn new(now: Uptime, report: &StateReport) -> Self {
        Self {
            version: (report.revision, report.serial),
            boot: report.boot,
            started_at_ms: report.started_at_ms,
            unsaved: report.unsaved,
            heard_at: now,
        }
    }

    /// Whether another word of the same field processor was made before this one.
    fn comes_after(&self, other: &Self) -> bool {
        let earlier = other.version < self.version;
        if other.boot != 0 && other.boot == self.boot {
            return earlier;
        }
        // Another start. If its disk was full before, it may count from less again.
        // One of the previous release does not say when it started.
        let (started, known) = (other.started_at_ms, self.started_at_ms);
        let earlier = match started.cmp(&known) {
            Ordering::Equal => earlier,
            _ if started == 0 || known == 0 => earlier,
            order => order.is_lt(),
        };
        earlier && other.heard_at.since(self.heard_at) < FORGET_AFTER
    }
}

#[derive(Clone, Debug)]
struct Live {
    /// The field processor that said so.
    field: FieldProcessorId,
    word: Word,
    report: DeviceReport,
    /// The count of changes when the report last said something new.
    changed: u64,
}

/// What this site knows about the devices on the road.
///
/// It is built from field processor reports and from nothing else (INV-21, ADR 0005). It is
/// never saved and never copied from the other site.
#[derive(Clone, Debug, Default)]
pub struct LiveState {
    devices: BTreeMap<DeviceId, Live>,
    /// The last word of each field processor, even of one that has no device now.
    words: BTreeMap<FieldProcessorId, Word>,
    /// Counts the times that something changed.
    changes: u64,
    /// When this node began to listen.
    since: Uptime,
}

impl LiveState {
    /// Knows nothing yet.
    pub fn new(since: Uptime) -> Self {
        Self {
            since,
            ..Self::default()
        }
    }

    /// Takes a report. Reports may arrive twice or out of order.
    pub fn on_report(&mut self, now: Uptime, report: &StateReport) {
        let word = Word::new(now, report);
        let field = FieldProcessorId::new(&report.field_processor_id);
        let last = self.words.get(&field);
        if last.is_none_or(|last| !last.comes_after(&word)) {
            self.words.insert(field.clone(), word);
        }
        for device in &report.devices {
            let id = DeviceId::new(&device.device_id);
            let old = self.devices.get(&id).is_some_and(|live| {
                // The gateway lets only the one through that has the device now (ADR 0022).
                live.field == field && live.word.comes_after(&word)
            });
            if !old {
                let same = self.devices.get(&id).filter(|live| {
                    live.report == *device && now.since(live.word.heard_at) < STALE_AFTER
                });
                let changed = same.map_or_else(
                    || {
                        self.changes += 1;
                        self.changes
                    },
                    |live| live.changed,
                );
                let live = Live {
                    field: field.clone(),
                    changed,
                    word,
                    report: device.clone(),
                };
                self.devices.insert(id, live);
            }
        }
    }

    /// How often something has changed. See [`changed_since`](Self::changed_since).
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// The devices that have changed since somebody last looked, and whether they are silent
    /// now. `changes` and `then` say when that was: the count and the time.
    pub fn changed_since(
        &self,
        changes: u64,
        then: Uptime,
        now: Uptime,
    ) -> impl Iterator<Item = (&DeviceReport, bool)> {
        self.devices.values().filter_map(move |live| {
            let silent = |at: Uptime| at.since(live.word.heard_at) >= STALE_AFTER;
            let changed = live.changed > changes || silent(now) != silent(then);
            changed.then(|| (&live.report, silent(now)))
        })
    }

    /// The last report on a device, however old.
    pub fn device(&self, device: &DeviceId) -> Option<&DeviceReport> {
        self.devices.get(device).map(|live| &live.report)
    }

    /// The field processor that last reported on a device, however long ago.
    pub fn reporter(&self, device: &DeviceId) -> Option<&FieldProcessorId> {
        self.devices.get(device).map(|live| &live.field)
    }

    /// Has this device been reported on lately?
    pub fn heard(&self, now: Uptime, device: &DeviceId) -> bool {
        let live = self.devices.get(device);
        live.is_some_and(|live| now.since(live.word.heard_at) < STALE_AFTER)
    }

    /// How long nobody has reported on this device. Since this node began to listen, if nobody ever has.
    pub fn silent_for(&self, now: Uptime, device: &DeviceId) -> Duration {
        let live = self.devices.get(device);
        now.since(live.map_or(self.since, |live| live.word.heard_at))
    }

    /// Has this device been reported on lately, and later than the given moment? Not if the
    /// field processor could not save what it reported: after a restart it may hold again
    /// what it let go of, so nothing may be concluded from it.
    pub fn heard_since(&self, now: Uptime, device: &DeviceId, moment: Uptime) -> bool {
        let live = self.devices.get(device);
        self.heard(now, device)
            && live.is_some_and(|live| live.word.heard_at >= moment && !live.word.unsaved)
    }

    /// Every device ever reported on.
    pub fn devices(&self) -> impl Iterator<Item = (&DeviceId, &DeviceReport)> {
        self.devices.iter().map(|(id, live)| (id, &live.report))
    }

    /// Every field processor that was ever heard (INV-21).
    pub fn cabinets(&self) -> BTreeMap<FieldProcessorId, Cabinet> {
        let words = self.words.iter().map(|(field, word)| {
            let cabinet = Cabinet {
                devices: BTreeSet::new(),
                heard_at: word.heard_at,
                started_at_ms: word.started_at_ms,
                unsaved: word.unsaved,
                revision: word.version.0,
            };
            (field.clone(), cabinet)
        });
        let mut cabinets: BTreeMap<_, _> = words.collect();
        for (device, live) in &self.devices {
            if let Some(cabinet) = cabinets.get_mut(&live.field) {
                cabinet.devices.insert(device.clone());
            }
        }
        cabinets
    }

    /// Can a plan count on this device? Not if it is silent, faulty, or in the hands of
    /// somebody at the cabinet, since no command from here would show on it (ADR 0006).
    pub fn available(&self, now: Uptime, device: &DeviceId) -> bool {
        self.devices.get(device).is_some_and(|live| {
            let slots = live.report.slots.as_ref();
            now.since(live.word.heard_at) < STALE_AFTER
                && !live.report.faulty
                && slots.is_none_or(|slots| slots.local_maintenance.is_none())
        })
    }

    /// The plans that have a claim on some device, with what each claims. Not where the claim is
    /// blank: that says that the plan knows nothing of the device (ADR 0013).
    pub fn plans(&self) -> BTreeMap<PlanId, PlanValues> {
        let mut plans: BTreeMap<PlanId, PlanValues> = BTreeMap::new();
        for (device, live) in &self.devices {
            for plan in live.report.slots.iter().flat_map(|slots| &slots.plans) {
                let value = plan.value.as_ref().filter(|value| !value.is_blank());
                if let (Some(claim), Some(value)) = (&plan.claim, value) {
                    let values = plans.entry(PlanId::new(&claim.plan_id)).or_default();
                    values.insert(device.clone(), value.clone());
                }
            }
        }
        plans
    }

    /// The devices on which some plan has a blank claim.
    pub fn blank(&self) -> impl Iterator<Item = DeviceId> {
        let blank = |plan: &PlanValue| plan.value.as_ref().is_some_and(OutputValue::is_blank);
        let devices = self.devices.iter().filter(move |(_, live)| {
            let mut plans = live.report.slots.iter().flat_map(|slots| &slots.plans);
            plans.any(blank)
        });
        devices.map(|(device, _)| device.clone())
    }

    /// The devices on which a plan has a claim that is not blank.
    pub fn devices_of(&self, plan: &PlanId) -> BTreeSet<DeviceId> {
        let plans = self.plans().remove(plan).unwrap_or_default();
        plans.into_keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_proto::field::output_value::Value;
    use caudalis_proto::field::{PlanClaim, PlanValue, Slots};

    fn at(millis: u64) -> Uptime {
        Uptime::from_millis(millis)
    }

    fn device(id: &str, kmh: u32) -> DeviceReport {
        DeviceReport {
            device_id: id.into(),
            output: Some(Value::SpeedKmh(kmh).into()),
            slots: Some(Slots::default()),
            ..DeviceReport::default()
        }
    }

    fn report(revision: u64, devices: Vec<DeviceReport>) -> StateReport {
        StateReport {
            field_processor_id: "fp1".into(),
            revision,
            devices,
            ..StateReport::default()
        }
    }

    fn shows(live: &LiveState, id: &str) -> Option<Value> {
        live.device(&id.into())?.output.clone()?.value
    }

    /// Spec 042, AC9: it is still there, and heard, when others have all its devices.
    #[test]
    fn inv_21_a_field_processor_without_devices_is_still_known() {
        let mut live = LiveState::default();
        live.on_report(at(0), &report(1, vec![device("s1", 80)]));
        let other = StateReport {
            field_processor_id: "fp2".into(),
            ..report(1, vec![device("s1", 60)])
        };
        live.on_report(at(1_000), &other);
        live.on_report(at(2_000), &report(2, vec![]));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(60)));
        assert_eq!(live.reporter(&"s1".into()), Some(&"fp2".into()));
        let cabinets = live.cabinets();
        let of = |field: &str| &cabinets[&FieldProcessorId::new(field)];
        assert!(of("fp1").devices.is_empty());
        assert_eq!(of("fp1").heard_at, at(2_000));
        assert_eq!(of("fp2").devices, ["s1".into()].into());
    }

    #[test]
    fn inv_21_late_reports_do_not_undo_newer_ones() {
        let mut live = LiveState::default();
        live.on_report(at(0), &report(5, vec![device("s1", 80)]));
        live.on_report(at(1), &report(3, vec![device("s1", 60), device("s2", 70)]));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        // The same late report was news about another device.
        assert_eq!(shows(&live, "s2"), Some(Value::SpeedKmh(70)));
    }

    /// Found by seed 3285: a delayed report took a plan off a sign that still showed it.
    #[test]
    fn inv_21_a_very_late_report_is_still_late() {
        let mut live = LiveState::default();
        let from = |boot, revision, kmh| StateReport {
            boot,
            ..report(revision, vec![device("s1", kmh)])
        };
        live.on_report(at(0), &from(7, 5, 80));
        live.on_report(at(60_000), &from(7, 3, 60));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        assert!(!live.heard(at(60_000), &"s1".into()));
        live.on_report(at(60_001), &from(8, 1, 100));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(100)));
    }

    /// Found by seed 2643: plans were taken for gone that came back with a restart, because
    /// the disk had been full when they were let go.
    #[test]
    fn inv_19_nothing_is_concluded_from_what_a_restart_would_undo() {
        let mut live = LiveState::default();
        let unsaved = |serial, unsaved| StateReport {
            serial,
            unsaved,
            ..report(1, vec![device("s1", 60)])
        };
        let known = |live: &LiveState| {
            let (now, device) = (at(10), "s1".into());
            assert!(live.heard(now, &device));
            live.heard_since(now, &device, at(0))
        };
        live.on_report(at(1), &unsaved(1, true));
        assert!(!known(&live));
        live.on_report(at(2), &unsaved(2, false));
        assert!(known(&live));
    }

    /// Found by seed 1290: a report from before a restart came 17 s late, after a silence.
    #[test]
    fn inv_21_starts_are_in_the_order_of_their_clock() {
        let from = |started_at_ms, revision, kmh| StateReport {
            boot: 1_000 - started_at_ms,
            started_at_ms,
            ..report(revision, vec![device("s1", kmh)])
        };
        let mut live = LiveState::default();
        // The disk was full before the restart, so it counts from less again.
        live.on_report(at(0), &from(7, 50, 60));
        live.on_report(at(1), &from(8, 40, 80));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        live.on_report(at(2), &from(7, 51, 60));
        live.on_report(at(40_000), &from(7, 52, 60));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        // This node may hear of the earlier start first when it has heard of none.
        let mut live = LiveState::default();
        live.on_report(at(0), &from(7, 50, 60));
        for revision in 40..50 {
            live.on_report(at(revision), &from(8, revision, 80));
            assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        }
        // Its clock was lost.
        live.on_report(at(20_000), &from(1, 60, 100));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        live.on_report(at(61_000), &from(1, 61, 100));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(100)));
    }

    #[test]
    fn a_replaced_field_processor_is_believed_in_the_end() {
        let mut live = LiveState::default();
        live.on_report(at(0), &report(900, vec![device("s1", 80)]));
        live.on_report(at(59_999), &report(1, vec![device("s1", 100)]));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        live.on_report(at(60_000), &report(2, vec![device("s1", 100)]));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(100)));
    }

    /// Whoever looks now and then sees every change, silence and end of silence included.
    #[test]
    fn nothing_that_changes_is_missed() {
        let mut live = LiveState::default();
        let mut copy: BTreeMap<String, (DeviceReport, bool)> = BTreeMap::new();
        let (mut changes, mut then) = (0, at(0));
        let mut random = 7_u64;
        let mut told = 0;
        for millis in (0..400_000).step_by(1_000) {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let (id, kmh) = ((random >> 40) % 4, (random >> 50) % 3);
            // s3 goes silent for long.
            if id < 3 || millis % 100_000 < 20_000 {
                let kmh = u32::try_from(kmh).unwrap();
                let devices = vec![device(&format!("s{id}"), kmh)];
                live.on_report(at(millis), &report(millis + 1, devices));
            }
            if (random >> 33).is_multiple_of(3) {
                for (report, silent) in live.changed_since(changes, then, at(millis)) {
                    told += 1;
                    copy.insert(report.device_id.clone(), (report.clone(), silent));
                }
                (changes, then) = (live.changes(), at(millis));
                let all = live.devices().map(|(id, report)| {
                    let silent = !live.heard(at(millis), id);
                    (report.device_id.clone(), (report.clone(), silent))
                });
                assert_eq!(copy, all.collect());
            }
        }
        assert!(told < 300, "{told}");
    }

    #[test]
    fn what_makes_a_device_unavailable() {
        let mut live = LiveState::default();
        let s1 = DeviceId::new("s1");
        assert!(!live.available(at(0), &s1));
        live.on_report(at(0), &report(1, vec![device("s1", 80)]));
        assert!(live.available(at(11_999), &s1));
        assert!(!live.available(at(12_000), &s1));

        let mut dark = device("s1", 80);
        dark.faulty = true;
        live.on_report(at(12_000), &report(2, vec![dark]));
        assert!(!live.available(at(12_000), &s1));

        let mut in_hand = device("s1", 80);
        in_hand.slots = Some(Slots {
            local_maintenance: Some(Value::SpeedKmh(80).into()),
            ..Slots::default()
        });
        live.on_report(at(12_000), &report(3, vec![in_hand]));
        assert!(!live.available(at(12_000), &s1));
    }

    #[test]
    fn inv_21_active_plans_come_from_the_claims_reported() {
        let claim = |plan: &str, kmh| PlanValue {
            claim: Some(PlanClaim {
                plan_id: plan.into(),
                ..PlanClaim::default()
            }),
            value: Some(Value::SpeedKmh(kmh).into()),
        };
        let mut s1 = device("s1", 60);
        s1.slots = Some(Slots {
            plans: vec![claim("p1", 60), claim("p2", 80)],
            ..Slots::default()
        });
        let mut s2 = device("s2", 40);
        s2.slots = Some(Slots {
            plans: vec![claim("p1", 40)],
            ..Slots::default()
        });
        let mut live = LiveState::default();
        live.on_report(at(0), &report(1, vec![s1, s2]));
        let plans = live.plans();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans["p1"].len(), 2);
        assert_eq!(plans["p1"]["s2"], Value::SpeedKmh(40).into());
        assert_eq!(live.devices_of(&"p2".into()), ["s1".into()].into());
    }
}
