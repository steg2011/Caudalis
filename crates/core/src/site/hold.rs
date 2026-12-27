//! Says which field processor may drive a device that several could drive (ADR 0022).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::field::{DeviceReport, Slots};
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::{DeviceId, FieldProcessorId, Now, PlanId, Uptime};
use tracing::{info, warn};

use super::{Alarm, SiteCore};
use crate::holders::{About, Holders};
use crate::projection::plan_entity;
use crate::{LiveState, LogStore, Projection};

/// How often to look for devices that nobody drives.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The devices of which a plan or an operator wants something, as the event log has it.
fn wanted(logged: &Projection) -> BTreeSet<DeviceId> {
    let mut wanted: BTreeSet<_> = logged.overrides().into_keys().collect();
    for plan in logged.plans().values() {
        let signs = plan.signs.iter().map(|sign| &sign.device_id);
        wanted.extend(signs.chain(&plan.skipped).map(DeviceId::new));
    }
    wanted
}

fn about(live: &LiveState, wanted: &BTreeSet<DeviceId>, now: Uptime, device: &DeviceId) -> About {
    let slots = live.device(device).and_then(|report| report.slots.as_ref());
    let reporter = || live.reporter(device).cloned();
    let in_hand = slots.is_some_and(|slots| slots.local_maintenance.is_some());
    About {
        wanted: wanted.contains(device)
            || slots.is_some_and(|slots| slots.operator.is_some() || !slots.plans.is_empty()),
        in_hand: reporter().filter(|_| in_hand),
        reported_by: reporter().filter(|_| live.heard(now, device)),
    }
}

/// What a device is to show on another field processor: what it showed before, without what is over since.
fn inherited(
    live: &LiveState,
    logged: &Projection,
    device: &DeviceId,
    left: Option<&DeviceReport>,
) -> Slots {
    let report = left.or_else(|| live.device(device));
    let Some(slots) = report.and_then(|report| report.slots.clone()) else {
        // Nobody knows, so it is blank until somebody does (INV-33).
        return Slots {
            unknown: true,
            ..Slots::default()
        };
    };
    let mut slots = slots;
    slots.local_maintenance = None;
    if !logged.overrides().contains_key(device) {
        slots.operator = None;
    }
    slots.plans.retain(|plan| {
        let claim = plan.claim.as_ref();
        claim.is_some_and(|claim| !logged.is_deleted(&plan_entity(&PlanId::new(&claim.plan_id))))
    });
    slots
}

impl<S: LogStore> SiteCore<S> {
    /// Who drives what.
    pub fn holders(&self) -> &Holders {
        &self.holders
    }

    /// Says which field processor each device belongs to, as the gateway has it.
    pub fn set_homes(&mut self, homes: BTreeMap<DeviceId, FieldProcessorId>) {
        self.holders.set_homes(homes);
    }

    /// Whether a plan can count on a device now.
    pub(super) fn available(&self, now: Uptime, device: &DeviceId) -> bool {
        self.live.available(now, device) && !self.holders.moves(device)
    }

    /// A field processor asks what it may drive. Every node hears it, and the one in control answers.
    pub fn on_hold_request(&mut self, now: Now, request: &HoldRequest) {
        let epoch = self.commander.authority(now.uptime);
        self.holders.in_control(now.uptime, epoch);
        if !self.holders.on_request(now.uptime, request) || epoch.is_none() {
            return;
        }
        let field = FieldProcessorId::new(&request.field_processor_id);
        let (live, logged) = (&self.live, self.replica.projection());
        let wanted = wanted(logged);
        let commander = &mut self.commander;
        let answer = self.holders.answer(
            now.uptime,
            &field,
            |device| about(live, &wanted, now.uptime, device),
            |device, left| {
                let term = commander.reserve(now, device).ok()?;
                Some((term, inherited(live, logged, device, left)))
            },
        );
        if let Some((answer, moved)) = answer {
            if !moved.is_empty() {
                info!(field_processor = %field, epoch, devices = ?moved, "devices move here");
                let (to, devices) = (field, moved);
                self.alarms.push(Alarm::DevicesMoved { to, devices });
            }
            self.answers.push(answer);
        }
    }

    /// Takes the answers for field processors. They go out through every gateway.
    pub fn take_hold_answers(&mut self) -> Vec<HoldAnswer> {
        std::mem::take(&mut self.answers)
    }

    pub(super) fn look_for_unplaced(&mut self, now: Uptime) {
        if now < self.unplaced_at {
            return;
        }
        self.unplaced_at = now + LOOK_EVERY;
        let epoch = self.commander.authority(now);
        self.holders.in_control(now, epoch);
        let wanted = BTreeSet::new();
        let live = &self.live;
        let unplaced = self
            .holders
            .unplaced(now, |device| about(live, &wanted, now, device));
        if let Some(devices) = unplaced {
            warn!(?devices, "no field processor drives these devices");
            self.alarms.push(Alarm::NoHolder { devices });
        }
    }
}
