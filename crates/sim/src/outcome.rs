use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_core::Alarm;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, PlanId, Timestamp};

use crate::displays::Sign;
use crate::{Entry, Event, History, Violation};

/// How long the road must have been left alone before a run is judged. By then the core has
/// had every report, and has stopped waiting for more.
const SETTLED: Duration = Duration::from_secs(14);

/// Checks that the operator was told of whatever is not as they decided (INV-13, INV-14,
/// INV-19).
///
/// It looks at the end of the run only, and at the plans that the last holder of the lease
/// confirmed or cleared. Another node's plans are not known to it as they were meant.
pub fn outcome(history: &History, signs: &BTreeMap<&DeviceId, Sign>, found: &mut Vec<Violation>) {
    let mut plans: BTreeMap<&PlanId, (bool, BTreeSet<DeviceId>)> = BTreeMap::new();
    let mut told: BTreeSet<(&PlanId, &DeviceId)> = BTreeSet::new();
    let mut holder = None;
    let mut road = None;
    let mut last_change = history.start;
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
            Event::Road(model) => road = Some(model),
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
            Event::Issued { node, command } if holder == Some(node) => {
                let plan = command.plan.as_ref().map(|p| PlanId::new(&p.plan_id));
                if let Some((_, devices)) = plan.and_then(|plan| plans.get_mut(&plan)) {
                    devices.insert(DeviceId::new(&command.device_id));
                }
            }
            Event::Alarm { node, alarm } if holder == Some(node) => match alarm {
                Alarm::NotAcknowledged { plan, devices } => {
                    told.extend(devices.iter().map(|device| (plan, device)));
                }
                Alarm::Rejected { plan, device, .. }
                | Alarm::SignLost { plan, device }
                | Alarm::SkippedSignReturned { plan, device } => {
                    told.insert((plan, device));
                }
            },
            _ => {}
        }
    }
    let end = history.entries.last().map_or(history.start, |e| e.at);
    if end.since(last_change) < SETTLED {
        return;
    }
    silence(&plans, &told, signs, end, found);

    let told_of: BTreeSet<_> = told.iter().map(|(_, device)| *device).collect();
    let own = |sign: &Sign| {
        sign.plans
            .iter()
            .all(|p| plans.contains_key(&PlanId::new(p)))
    };
    let Some(road) = road.filter(|_| signs.values().all(own)) else {
        return;
    };
    for corridor in road.corridors.values() {
        let limits = corridor.gantries.iter().filter_map(|gantry| {
            let device = gantry.speed.as_ref()?;
            let sign = signs.get(device).filter(|sign| !sign.dark)?;
            match sign.shown?.value {
                Some(Value::SpeedKmh(kmh)) => Some((device, sign, kmh)),
                _ => None,
            }
        });
        let limits: Vec<_> = limits.collect();
        // An operator or somebody at the cabinet may want a step that no plan would make.
        let planned = |(device, sign, _): &(&DeviceId, &Sign, u32)| {
            sign.by_plan_or_default && !told_of.contains(device)
        };
        if !limits.iter().all(planned) {
            continue;
        }
        for pair in limits.windows(2) {
            if let [(first, _, from), (second, _, to)] = pair
                && *from > to + corridor.max_step_kmh
            {
                found.push(Violation {
                    rule: "INV-13",
                    at: end,
                    detail: format!("{from} km/h at {first}, then {to} at {second}, and no alarm"),
                });
            }
        }
    }
}

/// INV-14 and INV-19: every sign does its part of every plan, or an alarm named it.
fn silence(
    plans: &BTreeMap<&PlanId, (bool, BTreeSet<DeviceId>)>,
    told: &BTreeSet<(&PlanId, &DeviceId)>,
    signs: &BTreeMap<&DeviceId, Sign>,
    end: Timestamp,
    found: &mut Vec<Violation>,
) {
    for (plan, (in_force, devices)) in plans {
        for (device, sign) in signs {
            let holds = sign.plans.contains(plan.as_str());
            let wrong = if *in_force {
                let refused = sign.by_plan_or_default && !sign.as_wanted;
                devices.contains(*device) && (!holds || refused || sign.dark)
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
