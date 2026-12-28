use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use caudalis_core::{CommandId, CommandStatus};
use caudalis_proto::field::{AckResult, CommandAction, OutputValue};
use caudalis_proto::log::event::Change;
use caudalis_proto::{DeviceId, Timestamp};

use crate::displays::displays;
use crate::outcome::outcome;
use crate::replication::replication;
use crate::{Endpoint, Entry, Event, History, Release};

/// A history broke a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The invariant's ID in `docs/invariants.md`, or a short name for another property.
    pub rule: &'static str,
    /// When, in true time.
    pub at: Timestamp,
    /// What happened.
    pub detail: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}: {}", self.rule, self.at, self.detail)
    }
}

/// Runs every checker over a history.
///
/// The checkers work from the history alone, never from the services' own state, so a bug
/// in a service cannot hide itself.
pub fn check(history: &History) -> Vec<Violation> {
    let mut found = Vec::new();
    authority(history, &mut found);
    decisions(history, &mut found);
    holdings(history, &mut found);
    plans(history, &mut found);
    let signs = displays(history, &mut found);
    let log = replication(history, &mut found);
    outcome(history, &signs, log.as_ref(), &mut found);
    knowledge(history, &mut found);
    beliefs(history, &mut found);
    found
}

/// INV-01, INV-02, INV-04 and INV-05: who held the lease, who thought so, and who commanded.
fn authority(history: &History, found: &mut Vec<Violation>) {
    let mut newest = 0;
    let mut fences: BTreeMap<&Endpoint, (u64, Timestamp)> = BTreeMap::new();
    for Entry { at, event } in &history.entries {
        let mut report = |rule, detail| {
            found.push(Violation {
                rule,
                at: *at,
                detail,
            })
        };
        match event {
            Event::Granted { node, epoch } => {
                if *epoch <= newest {
                    report(
                        "INV-04",
                        format!("epoch {epoch} for {node} follows {newest}"),
                    );
                }
                newest = *epoch;
                for (other, (old, fence)) in &fences {
                    if old != epoch && fence > at {
                        report(
                            "INV-02",
                            format!("{node} got the lease before {other}'s fence"),
                        );
                    }
                }
            }
            Event::Authority { node, epoch, until } => {
                for (other, (_, fence)) in &fences {
                    if *other != node && fence > at {
                        report("INV-01", format!("{node} and {other} both have authority"));
                    }
                }
                fences.insert(node, (*epoch, *until));
            }
            // It gave the lease up, or was told that it is gone.
            Event::TenureEnded { node } => {
                fences.remove(node);
            }
            Event::Issued { node, command } => {
                let id = CommandId::of(command);
                if id.epoch < newest {
                    report(
                        "INV-02",
                        format!("{node} commanded under {} after {newest}", id.epoch),
                    );
                }
                if fences.get(node).is_none_or(|(_, fence)| at > fence) {
                    report("INV-02", format!("{node} commanded without a valid lease"));
                }
            }
            _ => {}
        }
    }
}

type Position = (u64, u64);

/// ADR 0022: a device that several field processors could drive is driven by one at most, each later one
/// comes later in the order of its commands, and nobody has more than it can carry.
fn holdings(history: &History, found: &mut Vec<Violation>) {
    let mut configs = BTreeMap::new();
    let mut holders: BTreeMap<&DeviceId, &Endpoint> = BTreeMap::new();
    let mut terms: BTreeMap<&DeviceId, Position> = BTreeMap::new();
    for Entry { at, event } in &history.entries {
        let mut report = |detail| {
            found.push(Violation {
                rule: "ADR-0022",
                at: *at,
                detail,
            })
        };
        match event {
            Event::Configured(config) => {
                configs.insert(config.id.as_str(), config);
            }
            Event::Took {
                field,
                device,
                term,
                slots,
            } => {
                if let Some(other) = holders.insert(device, field) {
                    report(format!("{field} took {device}, which {other} has"));
                }
                let last = terms.insert(device, *term).unwrap_or_default();
                let later = if slots.is_some() {
                    *term > last
                } else {
                    *term >= last
                };
                if !later {
                    report(format!(
                        "{field} took {device} under {term:?} after {last:?}"
                    ));
                }
                if let Some(config) = configs.get(field.as_str()) {
                    let has = holders.values().filter(|holder| **holder == field).count();
                    let all = config.devices.len() - config.shared.len() + has;
                    if all > config.most as usize {
                        report(format!("{field} has {all} devices"));
                    }
                }
            }
            Event::Left { field, device } => {
                if holders.get(device) == Some(&field) {
                    holders.remove(device);
                }
            }
            Event::Trespassed { field, device } => {
                report(format!("{field} touched {device} without a right"));
            }
            Event::Shared {
                device,
                holder: None,
            } => report(format!("nobody drives {device} though nothing is broken")),
            _ => {}
        }
    }
}

/// INV-05, INV-06, INV-07 and INV-09 over what each field processor applied, and the
/// converse: a command that was current must not be refused.
fn decisions(history: &History, found: &mut Vec<Violation>) {
    let mut highest_seen: BTreeMap<&Endpoint, u64> = BTreeMap::new();
    let mut last_epoch_applied: BTreeMap<&Endpoint, u64> = BTreeMap::new();
    // Position of the last command accepted, and how it was answered.
    let mut last_used: BTreeMap<DeviceId, (Position, AckResult)> = BTreeMap::new();

    for Entry { at, event } in &history.entries {
        match event {
            // Nothing sent before counts any more, and no command has this number.
            Event::Took {
                device,
                term,
                slots: Some(_),
                ..
            } => {
                last_used.insert(device.clone(), (*term, AckResult::Applied));
            }
            Event::HeardEpoch { field, epoch } => {
                let seen = highest_seen.entry(field).or_default();
                *seen = (*epoch).max(*seen);
            }
            _ => {}
        }
        let Event::Decided {
            field,
            clock,
            command,
            result,
            in_doubt,
        } = event
        else {
            continue;
        };
        let id = CommandId::of(command);
        let expires_at = Timestamp::from_millis(command.expires_at_ms());
        let mut report = |rule, detail: String| {
            let detail = format!(
                "{field} {} {}.{}: {detail}",
                id.device, id.epoch, id.sequence
            );
            found.push(Violation {
                rule,
                at: *at,
                detail,
            });
        };
        if *in_doubt {
            // It was saved before it was refused, and its epoch with it.
            let seen = highest_seen.entry(field).or_default();
            *seen = id.epoch.max(*seen);
            last_used.insert(id.device.clone(), ((id.epoch, id.sequence), *result));
        }
        // These are refused before they count as seen.
        // One that could not be saved leaves no trace, by design.
        if matches!(
            result,
            AckResult::Malformed | AckResult::UnknownDevice | AckResult::StorageFailed
        ) {
            continue;
        }
        let seen = highest_seen.entry(field).or_default();
        *seen = id.epoch.max(*seen);
        let this = (id.epoch, id.sequence);
        let (last, first_answer) = last_used.get(&id.device).copied().unzip();

        let stale_epoch = id.epoch < *seen;
        let used = last.is_some_and(|last| this <= last);
        let expired = *clock >= expires_at;
        // The answer a repeat of the last command must get.
        let repeat_answer = match first_answer {
            Some(AckResult::ControllerRejected) => AckResult::ControllerRejected,
            _ => AckResult::AlreadyApplied,
        };
        if last == Some(this) && !stale_epoch {
            // Either way, if a restart decided. It answers the same from then on.
            let settled = matches!(
                result,
                AckResult::AlreadyApplied | AckResult::ControllerRejected
            );
            if first_answer == Some(AckResult::StorageFailed) && settled {
                last_used.insert(id.device.clone(), (this, *result));
                continue;
            }
            if *result != repeat_answer {
                report("INV-06", format!("duplicate acknowledged as {result:?}"));
            }
            continue;
        }
        // The controller only sees a command that the agent accepted.
        let accepted = matches!(result, AckResult::Applied | AckResult::ControllerRejected);

        if accepted {
            if stale_epoch {
                report("INV-05", format!("applied below highest epoch {seen}"));
            }
            if used {
                report("INV-06", format!("applied at or below {last:?}"));
            }
            if expired {
                report(
                    "INV-07",
                    format!("applied at {clock}, after expiry {expires_at}"),
                );
            }
            let previous = last_epoch_applied.entry(field).or_default();
            if id.epoch < *previous {
                report("INV-09", format!("applied after epoch {previous}"));
            }
            *previous = id.epoch.max(*previous);
            last_used.insert(id.device.clone(), (this, *result));
        } else if !(stale_epoch || used || expired) {
            report("refused-current", format!("{result:?}"));
        }
        if *result == AckResult::AlreadyApplied {
            report(
                "INV-06",
                "acknowledged as a duplicate, but was never applied".into(),
            );
        }
    }
}

/// INV-18, INV-19 and INV-32: a plan command leaves only at the moment an operator confirms
/// or clears that plan on that node.
///
/// Blank for a sign that the plan does not know may come later (INV-33), and may go later. It
/// comes from any node that is not yet told that the plan was cleared.
///
/// Once an operator has cleared a plan, a node that knows it may tell a sign to drop its part again (spec 047). That never
/// puts anything on the road.
fn plans(history: &History, found: &mut Vec<Violation>) {
    let mut confirmed = None;
    let mut cleared = None;
    let mut ever = BTreeSet::new();
    let mut ended = BTreeSet::new();
    let mut over = BTreeSet::new();
    let mut blank = BTreeSet::new();
    for Entry { at, event } in &history.entries {
        match event {
            Event::Confirmed { node, plan } => {
                confirmed = Some((*at, node, plan.as_str()));
                ever.insert(plan.as_str());
            }
            Event::Cleared { node, plan } => {
                cleared = Some((*at, node, plan.as_str()));
                ended.insert(plan.as_str());
                over.insert((node, plan.to_string()));
            }
            Event::Logged { node, record } => {
                let event = record.read().ok();
                let deleted = event.filter(|e| matches!(e.change, Some(Change::Deletion(_))));
                if let Some(plan) =
                    deleted.and_then(|e| e.entity_id.strip_prefix("plan/").map(str::to_owned))
                {
                    over.insert((node, plan));
                }
            }
            Event::Issued { node, command } => {
                let Some(plan) = &command.plan else { continue };
                let release = command.action() == CommandAction::Release;
                let decision = if release { cleared } else { confirmed };
                let part = (plan.plan_id.as_str(), command.device_id.as_str());
                let of_blank = if command.value.as_ref().is_some_and(OutputValue::is_blank) {
                    blank.insert(part);
                    ever.contains(part.0) && !over.contains(&(node, plan.plan_id.clone()))
                } else {
                    release && blank.contains(&part)
                };
                let known = over.contains(&(node, plan.plan_id.clone()));
                let again = release && known && ended.contains(part.0);
                if decision != Some((*at, node, part.0)) && !of_blank && !again {
                    found.push(Violation {
                        rule: "INV-32",
                        at: *at,
                        detail: format!("{node} sent a command of plan {} unasked", plan.plan_id),
                    });
                }
            }
            _ => {}
        }
    }
}

/// The core never believes that a command was applied when it was not, or refused when it
/// was applied.
fn beliefs(history: &History, found: &mut Vec<Violation>) {
    let mut applied = BTreeSet::new();
    let mut in_doubt = BTreeSet::new();
    // On the way through a gateway of the release before, blank becomes no value at all, and that
    // copy is refused.
    let mut previous = false;
    let mut blank = BTreeSet::new();
    for Entry { at, event } in &history.entries {
        match event {
            Event::Decided {
                command,
                result: AckResult::Applied,
                ..
            } => {
                applied.insert(CommandId::of(command));
            }
            // Applied by a restart, if it was in doubt before.
            Event::Decided {
                command,
                result: AckResult::AlreadyApplied,
                ..
            } if in_doubt.contains(&CommandId::of(command)) => {
                applied.insert(CommandId::of(command));
            }
            Event::Decided {
                command,
                in_doubt: true,
                ..
            } => {
                in_doubt.insert(CommandId::of(command));
            }
            Event::Runs { release, .. } => previous |= *release == Release::Previous,
            Event::Issued { command, .. }
                if command.value.as_ref().is_some_and(OutputValue::is_blank) =>
            {
                blank.insert(CommandId::of(command));
            }
            Event::Settled { id, status } => {
                let rule = match status {
                    CommandStatus::Refused(AckResult::Malformed)
                        if previous && blank.contains(id) =>
                    {
                        continue;
                    }
                    CommandStatus::Applied if !applied.contains(id) => "false-confirmation",
                    CommandStatus::Refused(_) if applied.contains(id) => "false-refusal",
                    _ => continue,
                };
                let detail = format!("{} {}.{}: {status:?}", id.device, id.epoch, id.sequence);
                found.push(Violation {
                    rule,
                    at: *at,
                    detail,
                });
            }
            _ => {}
        }
    }
}

/// INV-21: what a node knows at the end is what the signs show.
fn knowledge(history: &History, found: &mut Vec<Violation>) {
    let mut showing = BTreeMap::new();
    // Nobody has seen these since another field processor took them over.
    let mut unseen = BTreeSet::new();
    for Entry { at, event } in &history.entries {
        match event {
            Event::Showed { device, value, .. } => {
                showing.insert(device, value);
                unseen.remove(device);
            }
            Event::Took {
                device,
                slots: Some(_),
                ..
            } => drop(unseen.insert(device)),
            Event::Known {
                device,
                value: None,
                ..
            } if unseen.contains(device) => {}
            Event::OutOfReach { node, device } => found.push(Violation {
                rule: "reach",
                at: *at,
                detail: format!("{node} is in control and has no way to {device}, which is set"),
            }),
            Event::Known {
                node,
                device,
                value,
                ..
            } if value.as_ref() != showing.get(device).copied()
                // One of the release before does not know blank.
                && !(value == &Some(OutputValue::default())
                    && showing.get(device).is_some_and(|shown| shown.is_blank())) =>
            {
                found.push(Violation {
                    rule: "INV-21",
                    at: *at,
                    detail: format!("{node} is wrong about {device}"),
                });
            }
            _ => {}
        }
    }
}
