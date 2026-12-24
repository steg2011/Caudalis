//! The checkers must catch what they claim to: each gets a history with one fault in it.

use std::time::Duration;

use caudalis_core::{CommandId, CommandStatus};
use caudalis_fp_agent::{AgentConfig, AgentEvent, DeviceConfig, DeviceKind};
use caudalis_proto::Timestamp;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, CommandAction, OutputValue, PlanClaim, SourceClass,
};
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

/// An operator command that expires at 0.1 s.
fn command(epoch: u64, sequence: u64, value: OutputValue) -> Command {
    Command {
        device_id: "s1".into(),
        epoch: Some(epoch),
        sequence: Some(sequence),
        expires_at_ms: Some(100),
        source_class: Some(SourceClass::Operator.into()),
        value: Some(value),
        ..Command::default()
    }
}

fn decided(epoch: u64, sequence: u64, clock: u64, kmh: u32, result: AckResult) -> Event {
    Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::from_millis(clock),
        command: command(epoch, sequence, speed(kmh)),
        result,
        in_doubt: false,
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

fn stopped(crashed: bool) -> Event {
    Event::Stopped {
        field: "fp1".into(),
        crashed,
    }
}

fn starting() -> Event {
    Event::Starting {
        field: "fp1".into(),
    }
}

/// A field processor with one speed sign, which shows 100 by default.
fn configured() -> Event {
    let device = DeviceConfig {
        kind: DeviceKind::Speed,
        default: speed(100),
        fallback: Some(speed(90)),
    };
    Event::Configured(AgentConfig {
        id: "fp1".into(),
        devices: [("s1".into(), device)].into(),
        expiry_tolerance: Duration::ZERO,
        algorithm_timeout: Duration::from_secs(20),
        claim_hold: Duration::from_secs(60),
        snapshot_every: Duration::from_secs(5),
    })
}

/// Runs the checkers over events that follow the start of a field processor.
fn rules(events: impl IntoIterator<Item = Event>) -> Vec<&'static str> {
    rules_at(events.into_iter().map(|event| (0, event)))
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
            stopped(false),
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
    let restart = [stopped(false), starting(), showed(80), showed(60)];
    let found = rules(applied(1, 1, 60).into_iter().chain(restart));
    assert_eq!(found, ["INV-15"]);
}

#[test]
fn catches_a_display_that_does_not_match() {
    // When it changes, and again because it stays so.
    assert_eq!(rules([showed(60)]), ["display"; 2]);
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
            stopped(true),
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
        .chain([showed(60), stopped(false), starting(), showed(80)]);
    assert_eq!(rules(twice), ["INV-15", "display"]);
}

#[test]
fn catches_an_agent_that_does_not_start() {
    let failed = Event::StartFailed {
        field: "fp1".into(),
        reason: "corrupt".into(),
    };
    assert_eq!(
        rules([stopped(false), starting(), failed]),
        ["start-failed"]
    );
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
        command: command(epoch, 1, speed(60)),
    }
}

/// Runs the checkers over events at given times.
fn rules_at(events: impl IntoIterator<Item = (u64, Event)>) -> Vec<&'static str> {
    let mut history = History::default();
    let start = [(0, configured()), (0, showed(100))];
    for (at, event) in start.into_iter().chain(events) {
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

fn plan_command(sequence: u64, plan: &str, kmh: u32, priority: u32) -> Command {
    Command {
        source_class: Some(SourceClass::ResponsePlan.into()),
        plan: Some(PlanClaim {
            plan_id: plan.into(),
            priority,
            distance_m: 0,
        }),
        ..command(1, sequence, speed(kmh))
    }
}

fn obeyed(command: Command) -> Event {
    Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::default(),
        command,
        result: AckResult::Applied,
        in_doubt: false,
    }
}

fn release(command: Command) -> Command {
    Command {
        value: None,
        action: CommandAction::Release.into(),
        ..command
    }
}

#[test]
fn catches_claims_combined_wrongly() {
    let two = || {
        [
            obeyed(plan_command(1, "p1", 60, 0)),
            showed(60),
            obeyed(plan_command(2, "p2", 80, 9)),
        ]
    };
    // The lower speed stays, whatever the priority.
    assert_eq!(rules(two()), Vec::<&str>::new());
    let wrong = rules(two().into_iter().chain([showed(80)]));
    assert_eq!(wrong, ["display"; 2]);
    // Removing one claim leaves the other, not the default.
    let removed = obeyed(release(plan_command(3, "p1", 60, 0)));
    let after = |kmh| two().into_iter().chain([removed.clone(), showed(kmh)]);
    assert_eq!(rules(after(80)), Vec::<&str>::new());
    assert_eq!(rules(after(100)), ["display"; 2]);
}

#[test]
fn catches_a_command_that_outranks_the_cabinet() {
    let maintenance = |value| Event::Maintenance {
        device: "s1".into(),
        value,
    };
    let start = [maintenance(Some(speed(30))), showed(30)];
    let command = decided(1, 1, 0, 60, AckResult::Applied);
    let ignored = start.clone().into_iter().chain([command.clone()]);
    assert_eq!(rules(ignored), Vec::<&str>::new());
    let obeyed = start.into_iter().chain([command, showed(60)]);
    assert_eq!(rules(obeyed), ["display"; 2]);
}

fn session(up: bool) -> Event {
    Event::Session {
        field: "fp1".into(),
        site: "a".into(),
        up,
    }
}

fn gave_up(what: AgentEvent) -> Event {
    Event::GaveUp {
        field: "fp1".into(),
        what,
    }
}

#[test]
fn catches_a_field_processor_that_gives_up_too_early_or_too_late() {
    use AgentEvent::{AlgorithmTimedOut, HoldExpired};
    let claim = || {
        [
            (0, decided(1, 1, 0, 60, AckResult::Applied)),
            (0, showed(60)),
        ]
    };
    let run = |outage: Vec<(u64, Event)>| {
        let start = [(0, session(true)), (1_000, session(false))];
        rules_at(claim().into_iter().chain(start).chain(outage))
    };
    let good = || {
        vec![
            (21_000, gave_up(AlgorithmTimedOut)),
            (61_000, gave_up(HoldExpired)),
            (61_000, showed(100)),
        ]
    };
    assert_eq!(run(good()), Vec::<&str>::new());
    let mut early = good();
    early[0].0 = 15_000;
    assert_eq!(run(early), ["INV-16"]);
    let mut late = good();
    late[1].0 = 63_000;
    late[2].0 = 63_000;
    assert_eq!(run(late), ["INV-16"]);
    let note = Event::Note("much later".into());
    let never = vec![(21_000, gave_up(AlgorithmTimedOut)), (70_000, note.clone())];
    assert_eq!(run(never), ["INV-16"]);
    // It gave up, but the sign still shows the claim.
    let mut stuck = good();
    stuck[2] = (62_000, note.clone());
    assert_eq!(run(stuck), ["display"]);
    // With a site there is nothing to give up.
    let connected = vec![(5_000, session(true)), (90_000, note)];
    assert_eq!(run(connected), Vec::<&str>::new());
}

#[test]
fn catches_plan_commands_that_nobody_confirmed() {
    let start = || [(0, granted("a1", 1)), (0, authority("a1", 1, 100))];
    let confirmed = Event::Confirmed {
        node: "a1".into(),
        plan: "p1".into(),
    };
    let send = |command: Command| Event::Issued {
        node: "a1".into(),
        command,
    };
    let sent = send(plan_command(1, "p1", 60, 0));
    let good = [(5, confirmed.clone()), (5, sent.clone())];
    assert_eq!(
        rules_at(start().into_iter().chain(good)),
        Vec::<&str>::new()
    );
    for bad in [
        vec![(5, sent.clone())],
        // Later than the confirmation: not one dispatch.
        vec![(5, confirmed.clone()), (6, sent)],
        vec![
            (5, confirmed.clone()),
            (5, send(plan_command(1, "p2", 60, 0))),
        ],
        vec![
            (5, confirmed),
            (5, send(release(plan_command(1, "p1", 60, 0)))),
        ],
    ] {
        assert_eq!(rules_at(start().into_iter().chain(bad)), ["INV-32"]);
    }
}

#[test]
fn catches_a_node_with_the_wrong_picture() {
    let known = |value| Event::Known {
        node: "a1".into(),
        device: "s1".into(),
        value,
    };
    assert_eq!(rules([known(Some(speed(100)))]), Vec::<&str>::new());
    assert_eq!(rules([known(Some(speed(60)))]), ["INV-21"]);
    assert_eq!(rules([known(None)]), ["INV-21"]);
}
