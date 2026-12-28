//! Says which field processor may drive a device that several could drive (ADR 0022).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::field::{DeviceReport, Slots};
use caudalis_proto::log::Placement;
use caudalis_proto::log::event::Change;
use caudalis_proto::share::{HoldAnswer, HoldRequest};
use caudalis_proto::sign::{FieldSigns, SignLink};
use caudalis_proto::{DeviceId, FieldProcessorId, Now, PlanId, Uptime};
use tracing::{info, warn};

use super::{Alarm, SiteCore};
use crate::holders::{About, Holders};
use crate::projection::{placement_entity, plan_entity};
use crate::{LiveState, LogStore, NotInControl, PlaceError, Projection};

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

/// What came of moving devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placed {
    /// Those that go there, also those that were not asked for but share a controller.
    pub moved: BTreeSet<DeviceId>,
    /// Those that cannot, and why.
    pub refused: BTreeMap<DeviceId, PlaceError>,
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

    /// What the signs of the installation are, as the field processors have told, each with who told it last.
    pub fn sign_links(&self) -> &BTreeMap<DeviceId, (FieldProcessorId, SignLink)> {
        &self.links
    }

    /// Takes what a field processor says of the signs that it drives.
    pub fn on_field_signs(&mut self, now: Uptime, signs: FieldSigns) {
        let field = FieldProcessorId::new(signs.field_processor_id);
        for link in signs.signs {
            let device = DeviceId::new(&link.device_id);
            if self.holders.is_shared(&device) && self.holders.holder(now, &device) != Some(&field)
            {
                // It has let go of it, or this node does not know yet that it has it.
                continue;
            }
            self.holders.on_answers(now, &field, &device, link.answers);
            self.holders.set_controller(&device, &link.controller);
            self.links.insert(device, (field.clone(), link));
        }
    }

    /// An administrator wants these devices on a field processor, or each on its own if none is named. They go there
    /// at once, and whenever it can drive them from now on (ADR 0024). Signs on the same controller go along.
    pub fn place_devices(
        &mut self,
        now: Now,
        devices: &BTreeSet<DeviceId>,
        to: Option<&FieldProcessorId>,
    ) -> Result<Placed, NotInControl> {
        let epoch = self.authority(now.uptime)?;
        self.look_at_placements();
        let mut placed = Placed::default();
        let mut may = BTreeSet::new();
        for device in devices {
            if may.contains(device) {
                continue;
            }
            // All of a controller, or none.
            let unit = self.holders.unit(device);
            let check = |device: &DeviceId| {
                let about = about(&self.live, &BTreeSet::new(), now.uptime, device);
                self.holders.check_place(now.uptime, device, to, &about)
            };
            if let Err(why) = unit.iter().try_for_each(check) {
                let asked = unit.into_iter().filter(|device| devices.contains(device));
                placed.refused.extend(asked.map(|id| (id, why.clone())));
                continue;
            }
            // Counts for the room that the next ones find.
            for device in &unit {
                let own = self.holders.homes().get(device);
                let to = to.filter(|to| own != Some(*to));
                self.holders.order(device, to);
            }
            may.extend(unit);
        }
        for device in may {
            let device = &device;
            let own = self.holders.homes().get(device);
            // The one of the installation is no choice, so that it changes with the installation.
            let to = to.filter(|to| own != Some(*to));
            let chosen = self.replica.projection().placements();
            if chosen.get(device) != to {
                let corridor = self.corridor_of(device);
                let placement = Placement {
                    device_id: device.as_str().to_owned(),
                    field_processor_id: to.map_or("", |to| to.as_str()).to_owned(),
                };
                let entity = placement_entity(device);
                self.write(now, epoch, &corridor, entity, Change::Placement(placement));
            }
            info!(%device, epoch, field_processor = to.map_or("its own", |to| to.as_str()), "an administrator moves a device");
            placed.moved.insert(device.clone());
        }
        Ok(placed)
    }

    fn look_at_placements(&mut self) {
        let chosen = self.replica.projection().placements();
        self.holders.set_chosen(chosen);
    }

    /// Whether a plan can count on a device now.
    pub(super) fn available(&self, now: Uptime, device: &DeviceId) -> bool {
        self.live.available(now, device) && !self.holders.moves(device)
    }

    /// A field processor asks what it may drive. Every node hears it, and the one in control answers.
    pub fn on_hold_request(&mut self, now: Now, request: &HoldRequest) {
        let epoch = self.commander.authority(now.uptime);
        self.look_at_placements();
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
        self.look_at_placements();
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
