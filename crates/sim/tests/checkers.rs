//! The checkers must catch what they claim to: each gets a history with one fault in it.

use caudalis_core::{CommandId, CommandStatus};
use caudalis_proto::Timestamp;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, OutputValue};
use caudalis_sim::{Event, History, check};

fn speed(kmh: u32) -> OutputValue {
    Value::SpeedKmh(kmh).into()
}

fn id(epoch: u64, sequence: u64) -> CommandId {
    CommandId {
        device: "s1".into(),
        epoch,
        sequence,
    }
}

fn decided(epoch: u64, sequence: u64, clock: u64, kmh: u32, result: AckResult) -> Event {
    Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::from_millis(clock),
        id: id(epoch, sequence),
        expires_at: Timestamp::from_millis(100),
        value: speed(kmh),
        result,
    }
}

fn applied(epoch: u64, sequence: u64, kmh: u32) -> [Event; 2] {
    [
        decided(epoch, sequence, 0, kmh, AckResult::Applied),
        showed(kmh),
    ]
}

fn showed(kmh: u32) -> Event {
    Event::Showed {
        field: "fp1".into(),
        device: "s1".into(),
        value: speed(kmh),
    }
}

fn stopped(during: Option<&str>) -> Event {
    Event::Stopped {
        field: "fp1".into(),
        during: during.map(Into::into),
    }
}

fn starting() -> Event {
    Event::Starting {
        field: "fp1".into(),
    }
}

fn rules(events: impl IntoIterator<Item = Event>) -> Vec<&'static str> {
    let mut history = History::default();
    for event in events {
        history.record(Timestamp::default(), event);
    }
    check(&history).into_iter().map(|v| v.rule).collect()
}

#[test]
fn a_good_history_passes() {
    let events = applied(1, 1, 60)
        .into_iter()
        .chain(applied(1, 2, 80))
        .chain([
            decided(1, 2, 0, 80, AckResult::AlreadyApplied),
            decided(1, 1, 0, 60, AckResult::StaleSequence),
            decided(1, 3, 100, 60, AckResult::Expired),
            stopped(None),
            starting(),
            Event::Settled {
                id: id(1, 2),
                status: CommandStatus::Applied,
            },
        ]);
    assert!(rules(events).is_empty());
}

#[test]
fn catches_an_old_epoch_applied() {
    let events = applied(2, 1, 60).into_iter().chain(applied(1, 9, 80));
    let found = rules(events);
    assert!(
        found.contains(&"INV-05") && found.contains(&"INV-09"),
        "{found:?}"
    );
}

#[test]
fn catches_an_old_sequence_applied() {
    assert_eq!(
        rules(applied(1, 2, 60).into_iter().chain(applied(1, 1, 80))),
        ["INV-06"]
    );
}

#[test]
fn catches_a_duplicate_misreported() {
    let again = decided(1, 1, 0, 60, AckResult::StaleSequence);
    assert_eq!(
        rules(applied(1, 1, 60).into_iter().chain([again])),
        ["INV-06"]
    );
    let never = decided(1, 1, 0, 60, AckResult::AlreadyApplied);
    assert_eq!(rules([never]), ["refused-current", "INV-06"]);
}

#[test]
fn catches_a_refused_command_reported_as_applied() {
    let refused = decided(1, 1, 0, 55, AckResult::ControllerRejected);
    let again = decided(1, 1, 0, 55, AckResult::AlreadyApplied);
    assert_eq!(
        rules([refused.clone(), refused.clone()]),
        Vec::<&str>::new()
    );
    assert_eq!(rules([refused, again]), ["INV-06"]);
}

#[test]
fn catches_an_expired_command_applied() {
    assert_eq!(
        rules([decided(1, 1, 100, 60, AckResult::Applied), showed(60)]),
        ["INV-07"]
    );
}

#[test]
fn catches_a_current_command_refused() {
    assert_eq!(
        rules([decided(1, 1, 0, 60, AckResult::Expired)]),
        ["refused-current"]
    );
}

#[test]
fn catches_a_display_change_on_restart() {
    let restart = [stopped(None), starting(), showed(80), showed(60)];
    let found = rules(applied(1, 1, 60).into_iter().chain(restart));
    assert_eq!(found, ["INV-15", "INV-15"]);
}

#[test]
fn catches_a_display_that_does_not_match() {
    assert_eq!(rules([showed(60)]), ["display"]);
    assert_eq!(
        rules([decided(1, 1, 0, 60, AckResult::Applied)]),
        ["display"]
    );
}

#[test]
fn catches_a_false_confirmation() {
    let settled = Event::Settled {
        id: id(1, 1),
        status: CommandStatus::Applied,
    };
    assert_eq!(rules([settled]), ["false-confirmation"]);
}

#[test]
fn catches_a_false_refusal() {
    let status = CommandStatus::Refused(AckResult::StaleSequence);
    let settled = Event::Settled {
        id: id(1, 1),
        status,
    };
    let events = applied(1, 1, 60).into_iter().chain([settled]);
    assert_eq!(rules(events), ["false-refusal"]);
}

#[test]
fn a_restart_may_only_finish_what_a_crash_interrupted() {
    let crash = || {
        [
            decided(1, 1, 0, 60, AckResult::Applied),
            stopped(Some("s1")),
            starting(),
        ]
    };
    assert_eq!(
        rules(crash().into_iter().chain([showed(60)])),
        Vec::<&str>::new()
    );
    assert_eq!(rules(crash()), ["display"]);
    let twice = crash()
        .into_iter()
        .chain([showed(60), stopped(None), starting(), showed(80)]);
    assert_eq!(rules(twice), ["INV-15", "display"]);
}

#[test]
fn catches_an_agent_that_does_not_start() {
    let failed = Event::StartFailed {
        field: "fp1".into(),
        reason: "corrupt".into(),
    };
    assert_eq!(rules([stopped(None), starting(), failed]), ["start-failed"]);
}

fn granted(node: &str, epoch: u64) -> Event {
    Event::Granted {
        node: node.into(),
        epoch,
    }
}

fn authority(node: &str, epoch: u64, until: u64) -> Event {
    Event::Authority {
        node: node.into(),
        epoch,
        until: Timestamp::from_millis(until),
    }
}

fn issued(node: &str, epoch: u64) -> Event {
    Event::Issued {
        node: node.into(),
        id: id(epoch, 1),
        value: speed(60),
    }
}

/// Runs the checkers over events at given times.
fn rules_at(events: impl IntoIterator<Item = (u64, Event)>) -> Vec<&'static str> {
    let mut history = History::default();
    for (at, event) in events {
        history.record(Timestamp::from_millis(at), event);
    }
    check(&history).into_iter().map(|v| v.rule).collect()
}

#[test]
fn a_clean_takeover_passes() {
    let events = [
        (0, granted("a1", 1)),
        (1, authority("a1", 1, 100)),
        (50, issued("a1", 1)),
        (110, granted("b1", 2)),
        (111, authority("b1", 2, 210)),
        (112, issued("b1", 2)),
    ];
    assert_eq!(rules_at(events), Vec::<&str>::new());
}

#[test]
fn catches_two_nodes_with_authority() {
    let events = [(0, authority("a1", 1, 100)), (99, authority("b1", 1, 200))];
    assert_eq!(rules_at(events), ["INV-01"]);
}

#[test]
fn catches_a_lease_granted_before_the_last_holders_fence() {
    let events = [
        (0, granted("a1", 1)),
        (0, authority("a1", 1, 100)),
        (99, granted("b1", 2)),
    ];
    assert_eq!(rules_at(events), ["INV-02"]);
}

#[test]
fn catches_commands_from_a_node_without_a_valid_lease() {
    assert_eq!(rules_at([(0, issued("a1", 1))]), ["INV-02"]);
    let late = [
        (0, granted("a1", 1)),
        (0, authority("a1", 1, 100)),
        (101, issued("a1", 1)),
    ];
    assert_eq!(rules_at(late), ["INV-02"]);
    let superseded = [
        (0, granted("a1", 1)),
        (200, granted("b1", 2)),
        (200, authority("a1", 1, 300)),
        (250, issued("a1", 1)),
    ];
    assert_eq!(rules_at(superseded), ["INV-02"]);
}

#[test]
fn catches_an_epoch_that_does_not_increase() {
    assert_eq!(
        rules_at([(0, granted("a1", 2)), (1, granted("b1", 2))]),
        ["INV-04"]
    );
}
