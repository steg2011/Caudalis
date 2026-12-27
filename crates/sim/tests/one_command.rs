//! Spec 001: one operator command from the core to a sign.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use caudalis_core::{Alarm, CommandStatus};
use caudalis_fp_agent::AgentEvent;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, Command, CommandAck, LaneState, SourceClass};
use caudalis_sim::{Event, History, LinkProfile, Report, World, WorldConfig, check, run_seed};

/// A world with no faults, in which a node is already in control.
fn quiet_world() -> World {
    let mut world = World::new(WorldConfig::small(LinkProfile::steady(20)), 1);
    world.run_for(seconds(1));
    assert!(world.holder().is_some());
    world
}

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// What the core believed at the end about each command it sent.
fn statuses(history: &History) -> Vec<CommandStatus> {
    let settled = history.entries.iter().filter_map(|e| match &e.event {
        Event::Settled { status, .. } => Some(status.clone()),
        _ => None,
    });
    settled.collect()
}

/// AC6: every kind of sign, all the way there and back.
#[test]
fn a_command_reaches_each_kind_of_sign_and_is_confirmed() {
    let mut world = quiet_world();
    let wanted = [
        ("speed1", Value::SpeedKmh(60)),
        ("lane2", Value::Lane(LaneState::Closed.into())),
        ("msg1", Value::Text("CONGESTION AHEAD".into())),
    ];
    for (device, value) in &wanted {
        world.operator_command(&(*device).into(), value.clone().into());
    }
    world.run_for(seconds(1));
    for (device, value) in wanted {
        assert_eq!(world.showing(device), Some(value.into()), "{device}");
    }
    let history = world.finish();
    assert_eq!(statuses(&history), vec![CommandStatus::Applied; 3]);
    assert_eq!(check(&history), []);
}

/// Spec 008, AC11: the panel has no face for 55. The operator hears of it, but not when a later
/// command has taken its place.
#[test]
fn inv_14_a_refused_override_is_an_alarm() {
    let refusals = |world: &World| {
        let entries = &world.history().entries;
        let alarms = entries.iter().filter_map(|entry| match &entry.event {
            Event::Alarm { alarm, .. } => Some(alarm),
            _ => None,
        });
        let refused = alarms.filter(|alarm| {
            matches!(alarm, Alarm::OverrideRefused { device, .. } if device.as_str() == "speed1")
        });
        refused.count()
    };
    let mut world = quiet_world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    assert_eq!(refusals(&world), 0);
    world.operator_command(&"speed1".into(), Value::SpeedKmh(55).into());
    world.run_for(seconds(1));
    assert_eq!(refusals(&world), 1);
    world.operator_command(&"speed1".into(), Value::SpeedKmh(65).into());
    world.operator_command(&"speed1".into(), Value::SpeedKmh(70).into());
    world.run_for(seconds(1));
    assert_eq!(refusals(&world), 1);
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(70).into()));
}

/// The panel has no face for 55, which an operator asked for while somebody at the cabinet held the
/// sign. What the algorithm wants meanwhile is not what the sign refuses, so it is taken, and is
/// on the sign once the operator has let go.
#[test]
fn inv_12_14_a_command_is_not_blamed_for_the_value_of_another_claim() {
    let mut world = quiet_world();
    let speed1 = "speed1".into();
    world.set_maintenance(&speed1, Some(Value::SpeedKmh(80).into()));
    world.operator_command(&speed1, Value::SpeedKmh(55).into());
    world.run_for(seconds(1));
    world.set_maintenance(&speed1, None);
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    world.algorithm_command(&speed1, Some(Value::SpeedKmh(70).into()));
    world.run_for(seconds(1));
    let decided = world
        .history()
        .entries
        .iter()
        .filter_map(|e| match &e.event {
            Event::Decided {
                command, result, ..
            } if command.source_class() == SourceClass::Algorithm => Some(*result),
            _ => None,
        });
    let decided: Vec<_> = decided.collect();
    assert_eq!(decided.first(), Some(&AckResult::Applied));
    assert!(!decided.contains(&AckResult::ControllerRejected));
    world.operator_release(&speed1);
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(70).into()));
}

/// AC1: the gateway stops an incomplete command.
#[test]
fn inv_03_incomplete_command_never_reaches_a_field_processor() {
    let mut world = quiet_world();
    world.send_from_core(
        &"a1".into(),
        &Command {
            device_id: "speed1".into(),
            epoch: Some(1),
            sequence: Some(1),
            expires_at_ms: None,
            source_class: Some(SourceClass::Operator.into()),
            value: Some(Value::SpeedKmh(60).into()),
            ..Command::default()
        },
    );
    world.run_for(seconds(1));
    let decided = |e: &caudalis_sim::Entry| matches!(e.event, Event::Decided { .. });
    assert!(!world.history().entries.iter().any(decided));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(100).into()));
}

/// AC2, AC5: a command of the old epoch, still in flight when the new epoch begins.
#[test]
fn inv_05_09_old_epoch_loses_to_the_new_one() {
    let mut world = quiet_world();
    let command = |device: &str, epoch, value: Value| Command {
        device_id: device.into(),
        epoch: Some(epoch),
        sequence: Some(1),
        expires_at_ms: Some(u64::MAX),
        source_class: Some(SourceClass::Operator.into()),
        value: Some(value.into()),
        ..Command::default()
    };
    world.send_from_core(
        &"a1".into(),
        &command("msg1", 9, Value::Text("CLEAR".into())),
    );
    world.run_for(seconds(1));
    // A different sign, so that only the epoch can tell that this one is old.
    world.send_from_core(&"b1".into(), &command("speed1", 8, Value::SpeedKmh(60)));
    world.run_for(seconds(1));
    assert_eq!(
        world.showing("msg1"),
        Some(Value::Text("CLEAR".into()).into())
    );
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(100).into()));
}

/// AC7: the agent comes back showing the same, and with its fence intact.
#[test]
fn inv_15_restart_changes_no_display() {
    let mut world = quiet_world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    world.stop_field(&"fp1".into());
    world.start_field(&"fp1".into());
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(60).into()));
    // Long enough for its sessions to come back.
    world.run_for(seconds(1));
    world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(check(&world.finish()), []);
}

/// AC7, A10: a crash between saving a command and showing it. The restart finishes the job.
#[test]
fn a_command_saved_before_a_crash_is_shown_after_it() {
    let mut world = quiet_world();
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    world.run_for(seconds(1));
    world.crash_field_on_next_command(&"fp1".into(), seconds(2));
    world.operator_command(&"speed1".into(), Value::SpeedKmh(80).into());
    world.run_for(seconds(1));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(60).into()));
    world.run_for(seconds(2));
    assert_eq!(world.showing("speed1"), Some(Value::SpeedKmh(80).into()));
    assert_eq!(check(&world.finish()), []);
}

/// AC10: a field processor cannot confirm a command for a sign that is not its own.
#[test]
fn a_forged_reply_does_not_reach_the_core() {
    let mut world = quiet_world();
    world.stop_field(&"fp1".into());
    world.operator_command(&"speed1".into(), Value::SpeedKmh(60).into());
    let forged = CommandAck {
        device_id: "speed1".into(),
        epoch: 1,
        sequence: 1,
        result: AckResult::Applied.into(),
        ..CommandAck::default()
    };
    world.send_from_field(&"fp2".into(), &forged);
    world.run_for(seconds(11));
    assert_eq!(statuses(&world.finish()), [CommandStatus::Unconfirmed]);
}

/// AC1: the core hears why the gateway refused a command.
#[test]
fn a_gateway_refusal_reaches_the_core() {
    let mut world = quiet_world();
    // An operator cannot even send this, because the sign is on nobody's road.
    assert!(!world.operator_command(&"speed9".into(), Value::SpeedKmh(60).into()));
    world.algorithm_command(&"speed9".into(), Some(Value::SpeedKmh(60).into()));
    world.run_for(seconds(1));
    let refused = CommandStatus::Refused(AckResult::UnknownDevice);
    assert_eq!(statuses(&world.finish()), [refused]);
}

/// AC8: a run is a function of its seed.
#[test]
fn the_same_seed_gives_the_same_bytes() {
    for seed in 0..10 {
        assert_eq!(
            run_seed(seed).history.to_string(),
            run_seed(seed).history.to_string()
        );
    }
    assert_ne!(
        run_seed(1).history.to_string(),
        run_seed(2).history.to_string()
    );
}

/// Runs seeds from 0, several at a time.
fn run_seeds(seeds: u64) -> Vec<Report> {
    let next = AtomicU64::new(0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let work = || {
        let mine = std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)));
        let mine = mine.take_while(|seed| *seed < seeds);
        mine.map(run_seed).collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let reports = workers.into_iter().flat_map(|w| w.join().unwrap());
        reports.collect()
    })
}

/// Those of the first 40,000 random runs that broke a rule once (spec 018, AC5). Gateways that
/// knew different signs refused for each other, and kept reports from each other. Of the last
/// three, two were faults of the simulator, and 28604 is a gap that spec 011 names in A8.
#[test]
fn seeds_that_found_something_stay_clean() {
    for seed in [
        2973, 3306, 4661, 5902, 7060, 7697, 8812, 9845, 10821, 12743, 12819, 13799, 15128, 16174,
        17816, 17910, 18729, 26008, 27289, 28604,
    ] {
        let found = run_seed(seed).violations;
        assert_eq!(found, [], "just sim-replay {seed}");
    }
}

/// The fast tier of the random suite. `just sim` runs many more seeds.
#[test]
fn random_runs_keep_every_invariant() {
    let mut results = BTreeSet::new();
    let mut unconfirmed = 0;
    let mut crashes = 0;
    let mut seen = BTreeSet::new();
    for report in run_seeds(200) {
        let seed = report.seed;
        assert_eq!(report.violations, [], "just sim-replay {seed}");
        let mut behind = BTreeSet::new();
        for entry in &report.history.entries {
            match &entry.event {
                Event::Decided {
                    result, in_doubt, ..
                } => {
                    seen.extend(in_doubt.then_some("in doubt"));
                    results.insert(*result);
                }
                Event::Settled {
                    status: CommandStatus::Unconfirmed,
                    ..
                } => unconfirmed += 1,
                Event::Stopped { crashed: true, .. } => crashes += 1,
                Event::Stopped { field, .. } if behind.contains(field) => {
                    seen.insert("stopped with its disk behind");
                }
                Event::Unsaved { field, unsaved } => {
                    behind.remove(field);
                    behind.extend(unsaved.then_some(field));
                }
                Event::Issued { command, .. } if command.plan.is_some() => {
                    let value = command.value.as_ref().and_then(|v| v.value.as_ref());
                    if let Some(Value::Lane(lane)) = value
                        && let Ok(LaneState::MergeLeft | LaneState::MergeRight) =
                            LaneState::try_from(*lane)
                    {
                        seen.insert("merge arrow");
                    }
                }
                Event::NodeDown {
                    killed_by: Some(_), ..
                } => drop(seen.insert("killed by an event")),
                Event::Compared { counts, .. } if counts.compared > 0 => {
                    seen.insert("steps compared");
                    if counts.with_limits > 0 {
                        seen.insert("queues compared");
                    }
                }
                Event::HandingOver { .. } => drop(seen.insert("handover")),
                Event::Ready { ready: false, .. } => drop(seen.insert("catching up")),
                Event::Confirmed { .. } => drop(seen.insert("confirmed")),
                Event::Cleared { .. } => drop(seen.insert("cleared")),
                Event::Refused { .. } => drop(seen.insert("refused")),
                Event::Maintenance { .. } => drop(seen.insert("maintenance")),
                Event::GaveUp { what, .. } => drop(seen.insert(match what {
                    AgentEvent::AlgorithmTimedOut => "algorithm timed out",
                    AgentEvent::HoldExpired => "hold expired",
                })),
                Event::Alarm { alarm, .. } => drop(seen.insert(match alarm {
                    Alarm::NotAcknowledged { .. } => "not acknowledged",
                    Alarm::Rejected { .. } => "rejected",
                    Alarm::SignLost { .. } => "sign lost",
                    Alarm::EventSetAside { .. } => "event set aside",
                    Alarm::Drift { .. } => "drift",
                    Alarm::ShadowMismatch { .. } => "shadow mismatch",
                    Alarm::BusLost => "bus lost",
                    Alarm::LogDiskFailed => "disk failed",
                    Alarm::WrongInstallation => "wrong installation",
                    Alarm::RoadRefused { .. } => "road refused",
                    Alarm::OverrideDiffers { .. } => "override differs",
                    Alarm::OverrideRefused { .. } => "override refused",
                    Alarm::HandoverFailed { .. } => "handover failed",
                    Alarm::EpochRefused { .. } => "epoch refused",
                    Alarm::WarningsOverridden { .. } => "warnings overridden",
                    Alarm::PlanReplaced { .. } => "plan replaced",
                    Alarm::ChangeIncomplete { .. } => "change incomplete",
                    Alarm::FieldOrdered { .. } => "field ordered",
                    Alarm::SkippedSignReturned { .. } => "returned",
                })),
                _ => {}
            }
        }
    }
    // The faults must be bad enough to reach every branch of the acceptance check.
    use AckResult::{
        AlreadyApplied, Applied, ControllerRejected, Expired, StaleEpoch, StaleSequence,
        StorageFailed,
    };
    let expected = [
        Applied,
        AlreadyApplied,
        StaleEpoch,
        StaleSequence,
        Expired,
        ControllerRejected,
        StorageFailed,
    ];
    assert_eq!(results, BTreeSet::from(expected));
    assert!(unconfirmed > 0 && crashes > 0);
    // One run in a hundred. The scenario `handover-called-off` sees to it.
    seen.remove("handover failed");
    assert_eq!(seen.len(), 26, "{seen:?}");
}
