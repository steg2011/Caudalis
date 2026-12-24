use std::collections::BTreeMap;
use std::fmt;

use caudalis_core::CommandStatus;
use caudalis_proto::field::{AckResult, OutputValue};
use caudalis_proto::{DeviceId, Timestamp};

use crate::{Endpoint, Entry, Event, History};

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
    displays(history, &mut found);
    beliefs(history, &mut found);
    found
}

/// INV-01, INV-02 and INV-04: who held the lease, who thought so, and who commanded.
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
            Event::Issued { node, id, .. } => {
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

/// INV-05, INV-06, INV-07 and INV-09 over what each field processor applied, and the
/// converse: a command that was current must not be refused.
fn decisions(history: &History, found: &mut Vec<Violation>) {
    let mut highest_seen: BTreeMap<&Endpoint, u64> = BTreeMap::new();
    let mut last_epoch_applied: BTreeMap<&Endpoint, u64> = BTreeMap::new();
    // Position of the last command accepted, and how it was answered.
    let mut last_used: BTreeMap<&DeviceId, (Position, AckResult)> = BTreeMap::new();

    for Entry { at, event } in &history.entries {
        let Event::Decided {
            field,
            clock,
            id,
            expires_at,
            result,
            ..
        } = event
        else {
            continue;
        };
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
        let expired = clock >= expires_at;
        // The answer a repeat of the last command must get.
        let repeat_answer = match first_answer {
            Some(AckResult::ControllerRejected) => AckResult::ControllerRejected,
            _ => AckResult::AlreadyApplied,
        };
        if last == Some(this) && !stale_epoch {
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
            last_used.insert(&id.device, (this, *result));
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

/// A sign shows the last value applied to it, and changes for no other reason. A restart
/// changes nothing (INV-15), except that it finishes a command the agent had accepted and
/// saved when it crashed.
fn displays(history: &History, found: &mut Vec<Violation>) {
    let mut expected: BTreeMap<&DeviceId, &OutputValue> = BTreeMap::new();
    let mut showing: BTreeMap<&DeviceId, &OutputValue> = BTreeMap::new();
    let mut unfinished: BTreeMap<&Endpoint, &DeviceId> = BTreeMap::new();
    let mut starting = false;
    for Entry { at, event } in &history.entries {
        let mut report = |rule, detail| {
            found.push(Violation {
                rule,
                at: *at,
                detail,
            })
        };
        match event {
            Event::Decided {
                id, value, result, ..
            } => {
                starting = false;
                if *result == AckResult::Applied {
                    expected.insert(&id.device, value);
                }
            }
            Event::Stopped {
                field,
                during: Some(device),
            } => {
                unfinished.insert(field, device);
            }
            Event::Starting { .. } => starting = true,
            Event::StartFailed { field, reason } => {
                report("start-failed", format!("{field}: {reason}"));
            }
            Event::Showed {
                field,
                device,
                value,
            } => {
                let finishing = unfinished.get(field) == Some(&device);
                if starting && !finishing {
                    report("INV-15", format!("{device} changed on a restart"));
                } else if expected.get(device) != Some(&value) {
                    report(
                        "display",
                        format!("{device} shows a value that was not applied"),
                    );
                }
                if starting {
                    unfinished.remove(field);
                }
                showing.insert(device, value);
            }
            _ => {}
        }
    }
    let at = history.entries.last().map_or(history.start, |e| e.at);
    for (device, value) in expected {
        if showing.get(device) != Some(&value) {
            let detail = format!("{device} does not show what was applied to it");
            found.push(Violation {
                rule: "display",
                at,
                detail,
            });
        }
    }
}

/// The core never believes that a command was applied when it was not, or refused when it
/// was applied.
fn beliefs(history: &History, found: &mut Vec<Violation>) {
    let mut applied = std::collections::BTreeSet::new();
    for Entry { at, event } in &history.entries {
        match event {
            Event::Decided {
                id,
                result: AckResult::Applied,
                ..
            } => {
                applied.insert(id);
            }
            Event::Settled { id, status } => {
                let rule = match status {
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
