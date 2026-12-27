use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_control::{Corridor, Gantry};
use caudalis_core::Alarm;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{Command, CommandAction, OutputValue};
use caudalis_proto::log::event::Change;
use caudalis_proto::{DeviceId, PlanId, Timestamp};

use crate::displays::Sign;
use crate::replication::Log;
use crate::{Endpoint, Entry, Event, History, Release, Violation};

/// How long the road must have been left alone before a run is judged. By then the core has
/// had every report, and has stopped waiting for more.
const SETTLED: Duration = Duration::from_secs(14);

/// How long until the active node has compared the event log with the road as well.
const RECONCILED: Duration = Duration::from_secs(20);

/// Checks that the operator was told of whatever is not as they decided (INV-13, INV-14,
/// INV-19).
///
/// It looks at the end of the run only: at the plans that the last holder of the lease
/// confirmed or cleared, and at those that the event log tells it of. The plans of earlier
/// holders must be in force too, or some holder must have said that they are not.
pub fn outcome(
    history: &History,
    signs: &BTreeMap<&DeviceId, Sign>,
    log: Option<&Log>,
    found: &mut Vec<Violation>,
) {
    let mut plans: BTreeMap<&PlanId, (bool, BTreeSet<DeviceId>)> = BTreeMap::new();
    let mut told: BTreeSet<(&PlanId, &DeviceId)> = BTreeSet::new();
    let mut returned: BTreeSet<(&PlanId, &DeviceId)> = BTreeSet::new();
    // The same for all holders so far.
    let mut ever: BTreeMap<&PlanId, Decision> = BTreeMap::new();
    let mut ever_told: BTreeSet<(&PlanId, &DeviceId)> = BTreeSet::new();
    let mut forgetful = BTreeSet::new();
    let mut holder = None;
    let mut road = None;
    let mut last_change = history.start;
    let mut previous = BTreeSet::new();
    let mut unreported = BTreeSet::new();
    let mut off_road = BTreeSet::new();
    // Plans that others were to replace.
    let mut replaced: BTreeSet<&PlanId> = BTreeSet::new();
    for Entry { at, event } in &history.entries {
        match event {
            Event::Decided { .. }
            | Event::Session { .. }
            | Event::GaveUp { .. }
            | Event::Maintenance { .. }
            | Event::Dark { .. }
            | Event::Showed { .. }
            | Event::Confirmed { .. }
            | Event::Cleared { .. }
            | Event::Granted { .. } => last_change = *at,
            _ => {}
        }
        match event {
            Event::Confirmed { node, plan } => {
                let devices = BTreeSet::new();
                ever.insert(plan, Decision { node, devices });
            }
            // What is still on a sign after this is looked at below.
            Event::Cleared { plan, .. } => drop(ever.remove(plan)),
            Event::Issued { command, .. } if asks_for_plan(command) => {
                let plan = command.plan.as_ref().map(|p| PlanId::new(&p.plan_id));
                if let Some(decision) = plan.and_then(|plan| ever.get_mut(&plan)) {
                    let device = DeviceId::new(&command.device_id);
                    decision.devices.insert(device);
                }
            }
            Event::Alarm { node, alarm } => {
                ever_told.extend(named(alarm));
                if *alarm == Alarm::LogDiskFailed {
                    forgetful.insert(node);
                }
            }
            _ => {}
        }
        match event {
            Event::Road(model) => road = Some(model),
            Event::Replaces { before, .. } => drop(replaced.insert(before)),
            Event::OffRoad { device, .. } => drop(off_road.insert(device)),
            // It cannot report a refusal that comes after its answer.
            Event::Runs {
                machine,
                release: Release::Previous,
            } => drop(previous.insert(machine.as_str())),
            Event::Configured(config) if previous.contains(config.id.as_str()) => {
                unreported.extend(config.devices.keys());
            }
            Event::Granted { node, .. } => {
                holder = Some(node);
                plans.clear();
                told.clear();
            }
            Event::Confirmed { node, plan } if holder == Some(node) => {
                plans.insert(plan, (true, BTreeSet::new()));
            }
            Event::Cleared { node, plan } if holder == Some(node) => {
                plans.insert(plan, (false, BTreeSet::new()));
            }
            Event::Issued { node, command } if holder == Some(node) && asks_for_plan(command) => {
                let plan = command.plan.as_ref().map(|p| PlanId::new(&p.plan_id));
                if let Some((_, devices)) = plan.and_then(|plan| plans.get_mut(&plan)) {
                    devices.insert(DeviceId::new(&command.device_id));
                }
            }
            Event::Alarm { node, alarm } if holder == Some(node) => {
                told.extend(named(alarm));
                if let Alarm::SkippedSignReturned { plan, device } = alarm {
                    returned.insert((plan, device));
                }
            }
            _ => {}
        }
    }
    let end = history.entries.last().map_or(history.start, |e| e.at);
    if end.since(last_change) < SETTLED {
        return;
    }
    let from_log = log.filter(|_| end.since(last_change) >= RECONCILED);
    let logged = from_log.map(plans_in).unwrap_or_default();
    for (plan, state) in &logged {
        plans.entry(plan).or_insert_with(|| state.clone());
    }
    // One of the release before takes a blank claim for the plan's own (spec 019, A9).
    let misled = holder.is_some_and(|node| previous.contains(node.as_str()));
    let seems = |plan: &PlanId, sign: &Sign| misled && sign.blank_for.contains(plan.as_str());
    silence(&plans, &told, &unreported, signs, seems, end, found);
    if let Some(log) = from_log {
        agrees_with_road(log, &logged, signs, seems, end, found);
        // The operator knew that this node could lose what they did.
        ever.retain(|plan, d| logged.contains_key(*plan) || !forgetful.contains(d.node));
        forgotten(&ever, &ever_told, log, signs, end, found);
        if previous.is_empty() && holder.is_some() {
            blanks(log, &logged, signs, &off_road, end, found);
        }
    }

    // A sign that has come back is blank until the operator has dealt with it, so that alarm is no
    // excuse. The previous release did not do that.
    let told_of = told
        .iter()
        .filter(|part| !previous.is_empty() || !returned.contains(part));
    let told_of: BTreeSet<_> = told_of.map(|(_, device)| *device).collect();
    let own = |sign: &Sign| {
        sign.plans
            .iter()
            .all(|p| plans.contains_key(&PlanId::new(p)))
    };
    let Some(road) = road.filter(|_| signs.values().all(own)) else {
        return;
    };
    let unfinished = |sign: &Sign| {
        let mut plans = sign.plans.iter().map(PlanId::new);
        plans.any(|plan| replaced.contains(&plan))
    };
    // What the traffic in a lane reads, in the direction of travel. `None` is an arrow or a cross: the
    // lane is to be empty behind it, so the limits begin anew (spec 033, A6).
    let limits_on = |corridor: &Corridor, way: (u32, u8)| {
        let mut gantries: Vec<_> = corridor.gantries.iter().collect();
        gantries.sort_by_key(|gantry| gantry.position_m);
        let mut limits: Vec<(u32, Option<Limit>)> = Vec::new();
        for gantry in gantries {
            let at = gantry.position_m;
            let lane = lane_in(corridor, way, gantry);
            for device in signs_for(gantry, lane) {
                let Some(sign) = signs.get(device).filter(|sign| !sign.dark) else {
                    continue;
                };
                match sign.shown.and_then(|shown| shown.value.as_ref()) {
                    Some(Value::SpeedKmh(kmh)) => {
                        let limit = Limit {
                            normal: corridor.normal_at(at),
                            device: device.clone(),
                            // An operator or somebody at the cabinet may want a step that no plan
                            // would make.
                            // Nor may a plan fit one that it was to replace, if that is still there
                            // because the change was not finished (spec 034, A5).
                            planned: sign.by_plan_or_default
                                && !told_of.contains(device)
                                && !unfinished(sign),
                            skipped_later: ever_told.iter().any(|(_, told)| *told == device)
                                && skipped_later(sign),
                            kmh: *kmh,
                        };
                        limits.push((at, Some(limit)));
                    }
                    Some(Value::Lane(_)) if gantry.lanes.get(&lane) == Some(device) => {
                        limits.push((at, None));
                    }
                    _ => {}
                }
            }
        }
        limits
    };
    // A sign that lost its part of a plan is blank, and the operator was told that the plan is not in
    // force as confirmed. The hole that it leaves is no fault of the plan.
    let lost = |device: &DeviceId| {
        let shown = signs.get(device).and_then(|sign| sign.shown);
        told_of.contains(device) && shown.is_some_and(OutputValue::is_blank)
    };
    // Where a lane has no sign, an operator may have hidden the limit on those beside it.
    let hidden = |gantry: &Gantry, lane: u8| {
        let hides = |sign: &Sign| {
            let shown = sign.shown.and_then(|shown| shown.value.as_ref());
            !sign.by_plan_or_default && matches!(shown, Some(Value::Lane(_)))
        };
        let mut beside = gantry.lanes.values().filter_map(|sign| signs.get(sign));
        !gantry.lanes.contains_key(&lane) && beside.any(hides)
    };
    let mut steep = BTreeSet::new();
    for corridor in road.corridors.values() {
        let onto = corridor.joins.as_ref();
        let onto = onto.and_then(|join| Some((road.corridors.get(&join.corridor)?, join)));
        // Traffic on a ramp comes to the first sign after its end (spec 031, A8), in any lane.
        // It keeps to its lane, which has another number where lanes begin or end (spec 036, A1).
        let ways = corridor.ways().into_iter().flat_map(|way| {
            let after = onto.map(|(onto, _)| onto.ways().into_iter().collect());
            let after: Vec<_> = after.unwrap_or_else(|| vec![(0, 1)]);
            after.into_iter().map(move |other| (way, other))
        });
        for (lane, other) in ways {
            let mut limits = limits_on(corridor, lane);
            let mut passed: Vec<_> = corridor
                .gantries
                .iter()
                .map(|g| (g, lane_in(corridor, lane, g)))
                .collect();
            if let Some((onto, join)) = onto {
                let mut after = limits_on(onto, other).into_iter();
                limits.extend(after.find(|(at, _)| *at >= join.position_m));
                passed.extend(onto.gantries.iter().map(|g| (g, lane_in(onto, other, g))));
            }
            let planned = |(_, limit): &(u32, Option<Limit>)| {
                limit.as_ref().is_none_or(|limit| limit.planned)
            };
            let unknown = |(gantry, lane): (&Gantry, u8)| {
                hidden(gantry, lane) || signs_for(gantry, lane).any(lost)
            };
            if !limits.iter().all(planned) || passed.into_iter().any(unknown) {
                continue;
            }
            for pair in limits.windows(2) {
                let [(_, Some(first)), (_, Some(second))] = pair else {
                    continue;
                };
                // Over a dark sign, the normal limits may differ by more. No plan did that.
                let most = second.kmh + corridor.max_step_kmh;
                let idle = second.kmh == second.normal && first.normal > most;
                if first.kmh > most && !idle && !first.skipped_later {
                    steep.insert(format!(
                        "{} km/h at {}, then {} at {}, and no alarm",
                        first.kmh, first.device, second.kmh, second.device
                    ));
                }
            }
        }
    }
    found.extend(steep.into_iter().map(|detail| Violation {
        rule: "INV-13",
        at: end,
        detail,
    }));
}

/// The lane at a gantry of somebody who is in a lane at a place and keeps to it.
fn lane_in(corridor: &Corridor, (from_m, lane): (u32, u8), gantry: &Gantry) -> u8 {
    corridor.lane_at(lane, from_m, gantry.position_m)
}

/// The signs at a gantry that traffic in a lane reads: the speed signs and the one over the lane, or
/// those beside it if there is none.
fn signs_for(gantry: &Gantry, lane: u8) -> impl Iterator<Item = &DeviceId> {
    let own = gantry.lanes.get(&lane);
    let beside = gantry.lanes.values().filter(move |_| own.is_none());
    gantry.speed.iter().chain(own).chain(beside)
}

/// Whether the latest plan with a say on a sign is one that skipped it, so that it shows what an
/// earlier one made of the road. A known gap, of which the operator is told (spec 019, A11).
fn skipped_later(sign: &Sign) -> bool {
    let number = |plan: &String| {
        let (epoch, count) = plan.split_once('-')?;
        Some((epoch.parse::<u64>().ok()?, count.parse::<u64>().ok()?))
    };
    let latest = |plans: &BTreeSet<String>| plans.iter().filter_map(number).max();
    latest(&sign.blank_for) > latest(&sign.plans)
}

/// Whether a command gives a sign its part of a plan. Blank says that it has none, and a release of
/// blank says nothing either.
fn asks_for_plan(command: &Command) -> bool {
    let value = command.value.as_ref();
    command.action() != CommandAction::Release && value.is_some_and(|value| !value.is_blank())
}

/// INV-33: signs that a plan does not know are blank for as long as it is in force and no longer,
/// and in the end somebody knows what every sign should show. One that has left the road can only be
/// released (spec 011, A8), so nobody can blank it any more.
fn blanks(
    log: &Log,
    logged: &BTreeMap<PlanId, (bool, BTreeSet<DeviceId>)>,
    signs: &BTreeMap<&DeviceId, Sign>,
    off_road: &BTreeSet<&DeviceId>,
    end: Timestamp,
    found: &mut Vec<Violation>,
) {
    let mut report = |detail| {
        found.push(Violation {
            rule: "INV-33",
            at: end,
            detail,
        })
    };
    let in_force = |plan: &str| logged.get(&PlanId::new(plan)).is_some_and(|(on, _)| *on);
    for (device, sign) in signs {
        for plan in sign.blank_for.iter().filter(|plan| !in_force(plan)) {
            report(format!("{device} is still blank for plan {plan}"));
        }
        if sign.unknown && !off_road.contains(device) {
            report(format!("nobody has told {device} what to show"));
        }
    }
    for event in log.entities.values().flatten() {
        let Some(Change::Plan(plan)) = &event.change else {
            continue;
        };
        for device in &plan.skipped {
            let blank = |sign: &Sign| sign.blank_for.contains(&plan.plan_id);
            let device = DeviceId::new(device);
            let sign = signs.get(&device).filter(|_| !off_road.contains(&device));
            if sign.is_some_and(|sign| !blank(sign)) {
                report(format!("{device} is not blank for plan {}", plan.plan_id));
            }
        }
    }
}

/// The limit that a sign shows.
struct Limit {
    normal: u32,
    device: DeviceId,
    planned: bool,
    /// The operator knows that a later plan skipped it (spec 019, A11).
    skipped_later: bool,
    kmh: u32,
}

/// A plan that an operator confirmed and nobody cleared.
struct Decision<'a> {
    node: &'a Endpoint,
    devices: BTreeSet<DeviceId>,
}

/// The parts of plans that an alarm says something about.
fn named(alarm: &Alarm) -> Vec<(&PlanId, &DeviceId)> {
    match alarm {
        Alarm::NotAcknowledged { plan, devices } => devices.iter().map(|d| (plan, d)).collect(),
        Alarm::Rejected { plan, device, .. }
        | Alarm::SignLost { plan, device }
        | Alarm::SkippedSignReturned { plan, device } => vec![(plan, device)],
        Alarm::EventSetAside { .. }
        | Alarm::Drift { .. }
        | Alarm::ShadowMismatch { .. }
        | Alarm::BusLost
        | Alarm::LogDiskFailed
        | Alarm::WrongInstallation
        | Alarm::RoadRefused { .. }
        | Alarm::OverrideDiffers { .. }
        | Alarm::OverrideRefused { .. }
        | Alarm::HandoverFailed { .. }
        | Alarm::EpochRefused { .. }
        | Alarm::WarningsOverridden { .. }
        | Alarm::PlanReplaced { .. }
        | Alarm::ChangeIncomplete { .. }
        | Alarm::FieldOrdered { .. }
        | Alarm::DevicesMoved { .. }
        | Alarm::NoHolder { .. }
        | Alarm::Began { .. }
        | Alarm::Ended { .. }
        | Alarm::Acknowledged { .. } => Vec::new(),
    }
}

/// INV-19: a plan does not shrink or disappear without a word, whoever holds the lease.
fn forgotten(
    plans: &BTreeMap<&PlanId, Decision>,
    told: &BTreeSet<(&PlanId, &DeviceId)>,
    log: &Log,
    signs: &BTreeMap<&DeviceId, Sign>,
    end: Timestamp,
    found: &mut Vec<Violation>,
) {
    let mut report = |detail| {
        found.push(Violation {
            rule: "INV-19",
            at: end,
            detail,
        })
    };
    for (plan, Decision { devices, .. }) in plans {
        let event = log.entities.get(&format!("plan/{plan}"));
        let change = event.and_then(|event| event.as_ref()?.change.as_ref());
        for device in devices {
            let holds = signs.get(device);
            let holds = holds.is_some_and(|sign| sign.plans.contains(plan.as_str()));
            if !holds && !told.contains(&(*plan, device)) {
                report(format!("{device} dropped plan {plan}, and nobody was told"));
            }
            if holds && matches!(event, Some(None)) {
                report(format!(
                    "the log dropped plan {plan}, which {device} follows"
                ));
            }
            if let Some(Change::Plan(logged)) = change
                && !logged.recovered
                && !logged.signs.iter().any(|s| s.device_id == device.as_str())
            {
                report(format!("the log lost the part of {device} in plan {plan}"));
            }
        }
    }
}

/// The plans in the log. For each, whether it is in force, and its signs if it is.
fn plans_in(log: &Log) -> BTreeMap<PlanId, (bool, BTreeSet<DeviceId>)> {
    let plans = log.entities.iter().filter_map(|(entity, event)| {
        let id = PlanId::new(entity.strip_prefix("plan/")?);
        let Some(Change::Plan(plan)) = event.as_ref().and_then(|e| e.change.as_ref()) else {
            return Some((id, (false, BTreeSet::new())));
        };
        let signs = plan.signs.iter().map(|s| DeviceId::new(&s.device_id));
        Some((id, (true, signs.collect())))
    });
    plans.collect()
}

/// ADR 0005 and ADR 0008: the road is right, and the log says the same in the end.
fn agrees_with_road(
    log: &Log,
    logged: &BTreeMap<PlanId, (bool, BTreeSet<DeviceId>)>,
    signs: &BTreeMap<&DeviceId, Sign>,
    seems: impl Fn(&PlanId, &Sign) -> bool,
    end: Timestamp,
    found: &mut Vec<Violation>,
) {
    let mut report = |detail| {
        found.push(Violation {
            rule: "log-and-road",
            at: end,
            detail,
        })
    };
    let mut overrides: BTreeMap<DeviceId, Vec<&OutputValue>> = BTreeMap::new();
    for event in log.entities.values().flatten() {
        if let Some(Change::Override(set)) = &event.change {
            let values = overrides.entry(DeviceId::new(&set.device_id));
            values.or_default().extend(&set.value);
        }
    }
    for (device, sign) in signs {
        let in_log = overrides.remove(*device).unwrap_or_default();
        let held = &sign.operator;
        if !in_log.iter().copied().eq(held) {
            report(format!(
                "{device} is held at {held:?}, but the log has {in_log:?}"
            ));
        }
        for plan in &sign.plans {
            if !logged.contains_key(&PlanId::new(plan)) {
                report(format!(
                    "{device} follows plan {plan}, which is not in the log"
                ));
            }
        }
    }
    for (plan, _) in logged.iter().filter(|(_, (in_force, _))| *in_force) {
        let follows = |s: &Sign| s.plans.contains(plan.as_str()) || seems(plan, s);
        if !signs.values().any(follows) {
            report(format!("the log has plan {plan}, which no sign follows"));
        }
    }
}

/// INV-14 and INV-19: every sign does its part of every plan, or an alarm named it.
fn silence(
    plans: &BTreeMap<&PlanId, (bool, BTreeSet<DeviceId>)>,
    told: &BTreeSet<(&PlanId, &DeviceId)>,
    unreported: &BTreeSet<&DeviceId>,
    signs: &BTreeMap<&DeviceId, Sign>,
    seems: impl Fn(&PlanId, &Sign) -> bool,
    end: Timestamp,
    found: &mut Vec<Violation>,
) {
    for (plan, (in_force, devices)) in plans {
        for (device, sign) in signs {
            let holds = sign.plans.contains(plan.as_str());
            let wrong = if *in_force {
                let refused = sign.by_plan_or_default && !sign.as_wanted;
                let refused = refused && !unreported.contains(device);
                devices.contains(*device) && (!(holds || seems(plan, sign)) || refused || sign.dark)
            } else {
                holds
            };
            if wrong && !told.contains(&(*plan, *device)) {
                found.push(Violation {
                    rule: "INV-14",
                    at: end,
                    detail: format!("{device} does not follow plan {plan}, and no alarm says so"),
                });
            }
        }
    }
}
