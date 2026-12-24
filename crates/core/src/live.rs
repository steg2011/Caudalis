use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::PlanValues;
use caudalis_proto::field::{DeviceReport, StateReport};
use caudalis_proto::{DeviceId, PlanId, Uptime};

/// How long a device may go unreported before it counts as unavailable. Field processors
/// report everything every 5 s, so this allows for two lost reports.
pub const STALE_AFTER: Duration = Duration::from_secs(12);

#[derive(Clone, Debug)]
struct Live {
    /// Revision and serial number of the report.
    version: (u64, u64),
    boot: u64,
    heard_at: Uptime,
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
    /// Counts the times that something changed.
    changes: u64,
}

impl LiveState {
    /// Takes a report. Reports may arrive twice or out of order.
    pub fn on_report(&mut self, now: Uptime, report: &StateReport) {
        let version = (report.revision, report.serial);
        for device in &report.devices {
            let id = DeviceId::new(&device.device_id);
            let old = self.devices.get(&id).is_some_and(|live| {
                // After a long silence, another start may be of a new field processor, which
                // counts from the beginning again.
                let same = report.boot != 0 && report.boot == live.boot;
                let believed = same || now.since(live.heard_at) < STALE_AFTER;
                version < live.version && believed
            });
            if !old {
                let same = self.devices.get(&id).filter(|live| {
                    live.report == *device && now.since(live.heard_at) < STALE_AFTER
                });
                let changed = same.map_or_else(
                    || {
                        self.changes += 1;
                        self.changes
                    },
                    |live| live.changed,
                );
                let live = Live {
                    changed,
                    version,
                    boot: report.boot,
                    heard_at: now,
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
            let silent = |at: Uptime| at.since(live.heard_at) >= STALE_AFTER;
            let changed = live.changed > changes || silent(now) != silent(then);
            changed.then(|| (&live.report, silent(now)))
        })
    }

    /// The last report on a device, however old.
    pub fn device(&self, device: &DeviceId) -> Option<&DeviceReport> {
        self.devices.get(device).map(|live| &live.report)
    }

    /// Has this device been reported on lately?
    pub fn heard(&self, now: Uptime, device: &DeviceId) -> bool {
        let live = self.devices.get(device);
        live.is_some_and(|live| now.since(live.heard_at) < STALE_AFTER)
    }

    /// Has this device been reported on lately, and later than the given moment?
    pub fn heard_since(&self, now: Uptime, device: &DeviceId, moment: Uptime) -> bool {
        let live = self.devices.get(device);
        self.heard(now, device) && live.is_some_and(|live| live.heard_at >= moment)
    }

    /// Every device ever reported on.
    pub fn devices(&self) -> impl Iterator<Item = (&DeviceId, &DeviceReport)> {
        self.devices.iter().map(|(id, live)| (id, &live.report))
    }

    /// Can a plan count on this device? Not if it is silent, faulty, or in the hands of
    /// somebody at the cabinet, since no command from here would show on it (ADR 0006).
    pub fn available(&self, now: Uptime, device: &DeviceId) -> bool {
        self.devices.get(device).is_some_and(|live| {
            let slots = live.report.slots.as_ref();
            now.since(live.heard_at) < STALE_AFTER
                && !live.report.faulty
                && slots.is_none_or(|slots| slots.local_maintenance.is_none())
        })
    }

    /// The plans that have a claim on some device, with what each claims.
    pub fn plans(&self) -> BTreeMap<PlanId, PlanValues> {
        let mut plans: BTreeMap<PlanId, PlanValues> = BTreeMap::new();
        for (device, live) in &self.devices {
            for plan in live.report.slots.iter().flat_map(|slots| &slots.plans) {
                if let (Some(claim), Some(value)) = (&plan.claim, &plan.value) {
                    let values = plans.entry(PlanId::new(&claim.plan_id)).or_default();
                    values.insert(device.clone(), value.clone());
                }
            }
        }
        plans
    }

    /// The devices on which a plan has a claim.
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

    #[test]
    fn a_replaced_field_processor_is_believed_in_the_end() {
        let mut live = LiveState::default();
        live.on_report(at(0), &report(900, vec![device("s1", 80)]));
        live.on_report(at(5_000), &report(1, vec![device("s1", 100)]));
        assert_eq!(shows(&live, "s1"), Some(Value::SpeedKmh(80)));
        live.on_report(at(12_000), &report(2, vec![device("s1", 100)]));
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
