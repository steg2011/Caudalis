//! The checkers must catch what they claim to: each gets a history with one fault in it.

use std::time::Duration;

use caudalis_control::{Corridor, Gantry, Join, RoadModel};
use caudalis_core::{Alarm, CommandId, CommandStatus};
use caudalis_fp_agent::{AgentConfig, AgentEvent, DeviceConfig, DeviceKind};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, Command, CommandAction, LaneState, OutputValue, PlanClaim, SourceClass,
};
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{Deletion, Event as LogEvent, LogRecord, Override};
use caudalis_proto::{DeviceId, EventId, Message, Timestamp};
use caudalis_sim::{Event, History, Release, check};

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

fn blank() -> Event {
    Event::Showed {
        field: "fp1".into(),
        device: "s1".into(),
        value: OutputValue::blank(),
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
        shared: Default::default(),
        most: caudalis_fp_agent::MOST_DEVICES,
    })
}

fn ran_before(field: &str) -> Event {
    Event::RanBefore {
        field: field.into(),
    }
}

fn ready(node: &str, ready: bool) -> Event {
    Event::Ready {
        node: node.into(),
        ready,
    }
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
    let start = [(0, configured()), (0, ran_before("fp1")), (0, showed(100))];
    let ready = ["a1", "a2", "b1"].map(|node| (0, ready(node, true)));
    for (at, event) in ready.into_iter().chain(start).chain(events) {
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
        settles_unknown: true,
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
            (61_000, blank()),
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
    // Once it has given up everything it stops counting, so a restart begins anew (seed 26008).
    let mut again = good();
    let (field, crashed) = ("fp1".into(), false);
    again.extend([
        (200_000, Event::Stopped { field, crashed }),
        (
            201_000,
            Event::Starting {
                field: "fp1".into(),
            },
        ),
        (202_000, session(true)),
    ]);
    assert_eq!(run(again), Vec::<&str>::new());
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
    // Signs that it does not know may be told later that they are blank, and no longer.
    let mut blank = plan_command(2, "p1", 0, 0);
    blank.value = Some(OutputValue::blank());
    let later = [
        (5, confirmed.clone()),
        (6, send(blank.clone())),
        (7, send(release(blank.clone()))),
    ];
    assert_eq!(
        rules_at(start().into_iter().chain(later)),
        Vec::<&str>::new()
    );
    // Another node cleared it, and this one has not heard of that.
    let cleared = Event::Cleared {
        node: "b1".into(),
        plan: "p1".into(),
    };
    let heard = logged("a1", 1, 2, delete("plan/p1"));
    let drop_it = send(release(plan_command(3, "p1", 60, 0)));
    // Once it has heard, it may tell a sign again to drop its part (spec 047).
    let again = [
        (5, confirmed.clone()),
        (6, cleared.clone()),
        (7, heard.clone()),
        (30, drop_it.clone()),
    ];
    assert_eq!(
        rules_at(start().into_iter().chain(again)),
        Vec::<&str>::new()
    );
    let unheard = [
        (5, confirmed.clone()),
        (6, cleared.clone()),
        (7, send(blank.clone())),
    ];
    assert_eq!(
        rules_at(start().into_iter().chain(unheard)),
        Vec::<&str>::new()
    );
    for bad in [
        vec![(5, sent.clone())],
        vec![(5, send(blank.clone()))],
        // This node knew that it was cleared.
        vec![
            (5, confirmed.clone()),
            (6, logged("a1", 1, 2, delete("plan/p1"))),
            (7, send(blank)),
        ],
        // It has not heard of the end, or no operator ended it.
        vec![
            (5, confirmed.clone()),
            (6, cleared.clone()),
            (7, drop_it.clone()),
        ],
        vec![(5, confirmed.clone()), (6, heard.clone()), (7, drop_it)],
        // Only to drop it, never to show it.
        vec![
            (5, confirmed.clone()),
            (6, cleared),
            (7, heard),
            (8, sent.clone()),
        ],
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
        plans: [].into(),
    };
    assert_eq!(rules([known(Some(speed(100)))]), Vec::<&str>::new());
    let ghost = Event::Known {
        node: "a1".into(),
        device: "s1".into(),
        value: Some(speed(100)),
        plans: ["p1".into()].into(),
    };
    assert_eq!(rules([ghost]), ["INV-21"]);
    assert_eq!(rules([known(Some(speed(60)))]), ["INV-21"]);
    assert_eq!(rules([known(None)]), ["INV-21"]);
}

fn refused(kmh: u32) -> Event {
    Event::Refused {
        device: "s1".into(),
        value: speed(kmh),
    }
}

#[test]
fn catches_an_agent_that_stops_asking_a_controller_that_refuses() {
    let released = || {
        let release = release(command(1, 2, speed(60)));
        let [set, shown] = applied(1, 1, 60);
        let release = Event::Decided {
            field: "fp1".into(),
            clock: Timestamp::from_millis(0),
            command: release,
            result: AckResult::ControllerRejected,
            in_doubt: false,
        };
        [(0, set), (0, shown), (1, release), (1, refused(100))]
    };
    let asked = (1..10).map(|n| (1 + n * 1_000, refused(100)));
    let good = released().into_iter().chain(asked);
    assert_eq!(rules_at(good), Vec::<&str>::new());
    let given_up = released().into_iter().chain([(9_000, starting())]);
    assert!(rules_at(given_up).contains(&"display"));
}

#[test]
fn a_command_is_no_longer_in_doubt_once_a_restart_has_settled_it() {
    let doubtful = Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::from_millis(0),
        command: command(1, 1, speed(60)),
        result: AckResult::StorageFailed,
        in_doubt: true,
    };
    let unsaved = |unsaved| Event::Unsaved {
        field: "fp1".into(),
        unsaved,
    };
    let start = [
        refused(60),
        doubtful,
        unsaved(true),
        stopped(false),
        starting(),
    ];
    let restart = [stopped(false), starting(), showed(60)];
    // Refused again and saved. The next restart has nothing to finish.
    let settled = [refused(60), unsaved(false)];
    let bad = start
        .clone()
        .into_iter()
        .chain(settled)
        .chain(restart.clone());
    assert_eq!(rules(bad), ["INV-15", "display"]);
    // Refused again, but the disk is still behind.
    let open = [refused(60), unsaved(true)];
    let good = start.into_iter().chain(open).chain(restart);
    assert_eq!(rules(good), Vec::<&str>::new());
}

/// Found by seed 33: the power failed while the controller was asked about a command that a plan
/// hid. The restart carried it out, and it showed when the plan was gone.
#[test]
fn a_hidden_command_in_doubt_is_carried_out_by_a_restart() {
    let doubtful = Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::from_millis(0),
        command: Command {
            source_class: Some(SourceClass::Algorithm.into()),
            ..command(1, 2, speed(80))
        },
        result: AckResult::StorageFailed,
        in_doubt: true,
    };
    let unsaved = |unsaved| Event::Unsaved {
        field: "fp1".into(),
        unsaved,
    };
    let release = |then| {
        let mut release = plan_command(3, "p1", 0, 0);
        (release.value, release.action) = (None, CommandAction::Release.into());
        [
            obeyed(plan_command(1, "p1", 60, 0)),
            showed(60),
            doubtful.clone(),
            unsaved(true),
            stopped(true),
            starting(),
            unsaved(false),
            obeyed(release),
            showed(then),
        ]
    };
    assert_eq!(rules(release(80)), Vec::<&str>::new());
    assert!(!rules(release(100)).is_empty());
}

/// A plan of node a1 on s1, and then twenty quiet seconds.
fn planned(obeyed: bool, more: impl IntoIterator<Item = Event>) -> Vec<&'static str> {
    let command = plan_command(1, "p1", 60, 0);
    let mut events = vec![
        (0, granted("a1", 1)),
        (0, authority("a1", 1, 60_000)),
        (5, confirmed("p1")),
        (
            5,
            Event::Issued {
                node: "a1".into(),
                command: command.clone(),
            },
        ),
    ];
    if obeyed {
        events.extend([(6, self::obeyed(command)), (6, showed(60))]);
    }
    events.extend(more.into_iter().map(|event| (7, event)));
    events.push((20_100, Event::Note("the end".into())));
    rules_at([(0, session(true))].into_iter().chain(events))
}

fn confirmed(plan: &str) -> Event {
    Event::Confirmed {
        node: "a1".into(),
        plan: plan.into(),
    }
}

fn alarm(alarm: Alarm) -> Event {
    Event::Alarm {
        node: "a1".into(),
        alarm,
    }
}

#[test]
fn catches_a_sign_that_silently_fails_to_follow_its_plan() {
    let dark = || Event::Dark {
        device: "s1".into(),
        dark: true,
    };
    let none = Vec::<&str>::new;
    assert_eq!(planned(true, []), none());
    assert_eq!(planned(false, []), ["INV-14"]);
    assert_eq!(planned(true, [dark()]), ["INV-14"]);
    let missing = alarm(Alarm::NotAcknowledged {
        plan: "p1".into(),
        devices: ["s1".into()].into(),
    });
    assert_eq!(planned(false, [missing]), none());
    let lost = |plan: &str| {
        alarm(Alarm::SignLost {
            plan: plan.into(),
            device: "s1".into(),
        })
    };
    assert_eq!(planned(true, [dark(), lost("p1")]), none());
    assert_eq!(planned(true, [dark(), lost("p2")]), ["INV-14"]);
    // Cleared, but the claim is still there.
    let cleared = Event::Cleared {
        node: "a1".into(),
        plan: "p1".into(),
    };
    assert_eq!(planned(true, [cleared]), ["INV-14"]);
}

#[test]
fn catches_a_step_that_is_too_steep() {
    // On one corridor, or with the first sign on a ramp that joins before the second.
    let road = |max_step_kmh, ramp| {
        let gantry = |position_m, sign: &str| Gantry {
            position_m,
            speed: vec![sign.into()],
            ..Gantry::default()
        };
        let corridor = |gantries| Corridor {
            gantries,
            stations: std::collections::BTreeMap::new(),
            normal_kmh: 100,
            max_step_kmh,
            lanes: 1,
            limits: std::collections::BTreeMap::new(),
            max_distance_m: None,
            joins: None,
            lane_changes: [].into(),
            exits: [].into(),
            static_signs: Vec::new(),
        };
        let first = gantry(100, "s0");
        let after = [gantry(150, "gap"), gantry(200, "s1")];
        let corridors = if ramp {
            let mut ramp = corridor(vec![first]);
            ramp.joins = Some(Join {
                length_m: 100,
                corridor: "c".into(),
                position_m: 120,
            });
            let onto = corridor(after.to_vec());
            [("c".into(), onto), ("r".into(), ramp)].into()
        } else {
            [("c".into(), corridor([&[first][..], &after].concat()))].into()
        };
        Event::Road(RoadModel {
            version: 1,
            corridors,
            canary: None,
        })
    };
    let other = || {
        let Event::Configured(mut config) = configured() else {
            return Vec::new();
        };
        config.id = "fp2".into();
        config.algorithm_timeout = Duration::from_secs(90);
        config.claim_hold = Duration::from_secs(90);
        let device = config.devices.remove(&DeviceId::new("s1"));
        for sign in ["s0", "gap"] {
            config
                .devices
                .extend(device.clone().map(|d| (sign.into(), d)));
        }
        let showed = |device: &str, value| Event::Showed {
            field: "fp2".into(),
            device: device.into(),
            value,
        };
        let (first, gap) = (showed("s0", speed(100)), showed("gap", speed(100)));
        let settled = ran_before("fp2");
        vec![Event::Configured(config), settled, gap, first]
    };
    let run = |road| planned(true, other().into_iter().chain([road]));
    for ramp in [false, true] {
        assert_eq!(run(road(40, ramp)), Vec::<&str>::new());
        assert_eq!(run(road(30, ramp)), ["INV-13"]);
        // If the second shows what is normal there, no plan is to blame.
        let Event::Road(mut zones) = road(30, ramp) else {
            return;
        };
        let onto = zones.corridors.get_mut("c").unwrap();
        onto.limits = [(200, 60)].into();
        assert_eq!(run(Event::Road(zones)), Vec::<&str>::new());
    }
    // That a sign came back is no excuse, for it should be blank then.
    let returned = |device: &str| {
        alarm(Alarm::SkippedSignReturned {
            plan: "p1".into(),
            device: device.into(),
        })
    };
    let events = other().into_iter().chain([road(30, false), returned("s0")]);
    assert_eq!(planned(true, events), ["INV-13"]);
    // Blank is not a speed: the step is the one between the lit signs on both sides of it. Only a
    // sign that lost its part of a plan excuses it, because that plan is not in force as confirmed.
    let blank = |device: &str| Event::Showed {
        field: "fp2".into(),
        device: device.into(),
        value: OutputValue::blank(),
    };
    let with_gap = |more: Vec<Event>| {
        let mut events = other();
        events.retain(|e| !matches!(e, Event::RanBefore { .. }));
        let gap = |e: &Event| matches!(e, Event::Showed { device, .. } if *device == "gap".into());
        for event in events.iter_mut().filter(|e| gap(e)) {
            *event = blank("gap");
        }
        let mut found = planned(
            true,
            events.into_iter().chain([road(30, false)]).chain(more),
        );
        // The other sign should be blank as well, but that is another rule.
        found.retain(|rule| *rule == "INV-13");
        found
    };
    assert_eq!(with_gap(vec![]), ["INV-13"]);
    assert_eq!(with_gap(vec![returned("gap")]), ["INV-13"]);
    let lost = alarm(Alarm::SignLost {
        plan: "p1".into(),
        device: "gap".into(),
    });
    assert_eq!(with_gap(vec![lost]), Vec::<&str>::new());
    assert_eq!(with_gap(vec![blank("s0")]), Vec::<&str>::new());
    // A known gap: a sign still follows a plan, and a later one skipped it. Only if the operator
    // was told, and not if it is the earlier one that skipped it.
    let on_gap = |sequence, plan: &str, value: OutputValue| {
        let mut command = plan_command(sequence, plan, 0, 0);
        command.device_id = "gap".into();
        command.value = Some(value);
        let Event::Decided {
            clock,
            command,
            result,
            in_doubt,
            ..
        } = obeyed(command)
        else {
            unreachable!()
        };
        Event::Decided {
            field: "fp2".into(),
            clock,
            command,
            result,
            in_doubt,
        }
    };
    let skipped_by = |knows: &str, skipped: &str, told: bool| {
        let claims = [
            confirmed(knows),
            confirmed(skipped),
            on_gap(1, knows, speed(100)),
            on_gap(2, skipped, OutputValue::blank()),
        ];
        let events = other().into_iter().chain([road(30, false)]).chain(claims);
        let mut found = planned(true, events.chain(told.then(|| returned("gap"))));
        found.retain(|rule| *rule == "INV-13");
        found
    };
    assert_eq!(skipped_by("1-9", "1-10", true), Vec::<&str>::new());
    assert_eq!(skipped_by("1-9", "1-10", false), ["INV-13"]);
    assert_eq!(skipped_by("1-10", "1-9", true), ["INV-13"]);

    // Over the lanes (spec 033, A6): 100 km/h, then a cross over some lane, then 60.
    let over_lanes = |crossed: u8, operator: bool| {
        let Event::Road(mut lanes) = road(30, false) else {
            unreachable!()
        };
        let corridor = lanes.corridors.get_mut("c").unwrap();
        corridor.lanes = crossed;
        for gantry in &mut corridor.gantries {
            let lane = if gantry.position_m == 150 { crossed } else { 1 };
            let sign = std::mem::take(&mut gantry.speed);
            gantry.lanes = sign.into_iter().map(|sign| (lane, sign)).collect();
        }
        let closed: OutputValue = Value::Lane(LaneState::Closed.into()).into();
        let mut claim = on_gap(1, "p1", closed.clone());
        if let (true, Event::Decided { command, .. }) = (operator, &mut claim) {
            command.source_class = Some(SourceClass::Operator.into());
            command.plan = None;
        }
        let shows = Event::Showed {
            field: "fp2".into(),
            device: "gap".into(),
            value: closed,
        };
        let events = other()
            .into_iter()
            .chain([Event::Road(lanes), claim, shows]);
        let mut found = planned(true, events);
        found.retain(|rule| *rule == "INV-13");
        found
    };
    // The lane is to be empty behind the cross.
    assert_eq!(over_lanes(1, false), Vec::<&str>::new());
    // A cross over the other lane is nothing to the traffic in lane 1.
    assert_eq!(over_lanes(2, false), ["INV-13"]);
    // But an operator's cross hides the speed that a plan has there.
    assert_eq!(over_lanes(2, true), Vec::<&str>::new());
}

/// Spec 019, A9: a node of the release before takes a blank claim for the part of the plan that the
/// sign has lost. One of this release has to say that it is lost.
#[test]
fn a_blank_claim_misleads_only_the_release_before() {
    let mut command = plan_command(2, "p1", 0, 0);
    command.value = Some(OutputValue::blank());
    let blank = Event::Showed {
        field: "fp1".into(),
        device: "s1".into(),
        value: OutputValue::blank(),
    };
    let lost = |release| {
        let runs = Event::Runs {
            machine: "a1".into(),
            release,
        };
        planned(true, [runs, obeyed(command.clone()), blank.clone()])
    };
    assert_eq!(lost(Release::Previous), Vec::<&str>::new());
    assert_eq!(lost(Release::Current), ["INV-14"]);
}

/// INV-33: the three cases of ADR 0013.
#[test]
fn catches_a_sign_that_shows_its_default_when_nobody_knows() {
    let none = Vec::<&str>::new;
    // The hold has run out.
    let after = |shown: Event| {
        rules_at([
            (0, session(true)),
            (0, session(false)),
            (20_000, gave_up(AgentEvent::AlgorithmTimedOut)),
            (60_000, gave_up(AgentEvent::HoldExpired)),
            (60_000, shown),
            (60_001, Event::Note("the end".into())),
        ])
    };
    assert_eq!(after(blank()), none());
    assert!(after(showed(100)).contains(&"display"));
    // Nothing was saved.
    let new = |shown: Event| {
        let mut history = History::default();
        for event in [configured(), shown, Event::Note("the end".into())] {
            history.record(Timestamp::from_millis(0), event);
        }
        let found = check(&history);
        found.into_iter().map(|v| v.rule).collect::<Vec<_>>()
    };
    assert_eq!(new(blank()), none());
    assert!(!new(showed(100)).is_empty());
    // A plan does not know the sign.
    let mut command = plan_command(1, "p1", 0, 0);
    command.value = Some(OutputValue::blank());
    let skipped = |shown: Event| rules([obeyed(command.clone()), shown]);
    assert_eq!(skipped(blank()), none());
    assert!(skipped(showed(100)).contains(&"display"));
}

fn node_up(node: &str) -> Event {
    Event::NodeUp { node: node.into() }
}

fn logged(node: &str, epoch: u64, index: u64, event: LogEvent) -> Event {
    let record = LogRecord {
        id: Some(EventId { epoch, index }.into()),
        event: event.encode_to_vec().into(),
    };
    Event::Logged {
        node: node.into(),
        record,
    }
}

fn edit(entity: &str) -> LogEvent {
    LogEvent {
        entity_id: entity.into(),
        ..LogEvent::default()
    }
}

fn delete(entity: &str) -> LogEvent {
    LogEvent {
        change: Some(Change::Deletion(Deletion::default())),
        ..edit(entity)
    }
}

fn entities(node: &str, live: &[&str]) -> Event {
    Event::Entities {
        node: node.into(),
        live: live.iter().map(|e| (*e).to_owned()).collect(),
    }
}

/// The end of a run. The hash stands for whatever the node has.
fn projected(node: &str, hash: u64) -> Event {
    Event::Projected {
        node: node.into(),
        hashes: [("c".to_owned(), hash)].into(),
    }
}

#[test]
fn catches_copies_of_the_event_log_that_differ() {
    // a1 closes an incident. b1 edits it later without knowing.
    let both = |node| {
        [
            logged(node, 1, 1, edit("e")),
            logged(node, 1, 2, delete("e")),
            logged(node, 2, 1, edit("e")),
            logged(node, 2, 2, edit("f")),
        ]
    };
    let logs = || both("a1").into_iter().chain(both("b1"));
    let end = |a: &[&str], b: &[&str], hash| {
        let seen = [entities("a1", a), entities("b1", b)];
        let hashes = [projected("a1", 1), projected("b1", hash)];
        logs().chain(seen).chain(hashes)
    };
    assert_eq!(rules(end(&["f"], &["f"], 1)), Vec::<&str>::new());
    assert_eq!(rules(end(&["f"], &["f"], 2)), ["INV-23"]);
    assert_eq!(rules(end(&["f"], &[], 1)), ["INV-23"]);
    assert_eq!(rules(end(&["f"], &["e", "f"], 1)), ["INV-22"]);
    // They agree with each other, and both are wrong.
    assert_eq!(rules(end(&["e", "f"], &["e", "f"], 1)), ["INV-22"; 2]);
    // One has an event more.
    let more = [logged("b1", 2, 3, edit("f"))];
    let more = more.into_iter().chain(end(&["f"], &["f"], 1));
    assert_eq!(rules(more), ["INV-23"]);
    // Two events with one name.
    let fork = [logged("b1", 2, 1, edit("g"))];
    let fork = both("a1").into_iter().chain(fork);
    assert_eq!(rules(fork), ["event-log"]);
}

#[test]
fn catches_an_entity_that_comes_back() {
    let seen = [&["e"][..], &[], &["e"]].map(|live| entities("a1", live));
    assert_eq!(rules(seen.clone()), ["INV-22"]);
    // The node itself lost it, and it was repaired.
    let damaged = Event::Damaged {
        node: "a1".into(),
        entity: "e".into(),
    };
    let repaired = [damaged].into_iter().chain(seen);
    assert_eq!(rules(repaired), Vec::<&str>::new());
    // A restart begins from nothing.
    let restart = [
        entities("a1", &["e"]),
        node_up("a1"),
        entities("a1", &["e"]),
    ];
    assert_eq!(rules(restart), Vec::<&str>::new());
}

#[test]
fn catches_a_shadow_mismatch() {
    let mismatch = alarm(Alarm::ShadowMismatch {
        corridor: "c".into(),
        round: 7,
    });
    assert_eq!(rules([mismatch.clone()]), ["INV-30"]);
    let Event::Alarm { node, .. } = &mismatch else {
        unreachable!()
    };
    let node = node.clone();
    let expected = [Event::OtherRules { node }, mismatch];
    assert_eq!(rules(expected), Vec::<&str>::new());
}

#[test]
fn catches_a_false_alarm_about_drift() {
    let drift = alarm(Alarm::Drift {
        corridor: "c".into(),
    });
    assert_eq!(rules([drift.clone()]), ["INV-23"]);
    let damaged = Event::Damaged {
        node: "b1".into(),
        entity: "e".into(),
    };
    assert_eq!(rules([damaged, drift]), Vec::<&str>::new());
}

#[test]
fn catches_a_node_that_is_ready_too_soon() {
    let start = || [(0, logged("b1", 1, 1, edit("e"))), (5, node_up("a1"))];
    let run = |more: Vec<(u64, Event)>| rules_at(start().into_iter().chain(more));
    assert_eq!(run(vec![(100, ready("a1", true))]), ["INV-24"]);
    let caught_up = (90, logged("a1", 1, 1, edit("e")));
    let good = vec![caught_up, (100, ready("a1", true))];
    assert_eq!(run(good), Vec::<&str>::new());
    // It waited long enough for an answer.
    assert_eq!(run(vec![(10_005, ready("a1", true))]), Vec::<&str>::new());
    // It takes the lease before it is ready.
    let lease = vec![(100, granted("a1", 2)), (101, authority("a1", 2, 900))];
    assert_eq!(run(lease), ["INV-24"]);
    // It was away, though it never stopped.
    let away = |at| {
        [
            (0, ready("a1", false)),
            (at, granted("a1", 2)),
            (at + 1, authority("a1", 2, 900)),
        ]
    };
    assert_eq!(rules_at(away(400)), ["INV-24"]);
    // This is the answer to a request from before.
    assert_eq!(rules_at(away(100)), Vec::<&str>::new());
}

#[test]
fn catches_bad_events_handled_wrongly() {
    let event = EventId { epoch: 0, index: 1 };
    let killed = || Event::NodeDown {
        node: "a1".into(),
        killed_by: Some(event),
    };
    let deaths = |n| (0..n).flat_map(|_| [killed(), node_up("a1")]);
    assert_eq!(rules(deaths(3)), Vec::<&str>::new());
    assert_eq!(rules(deaths(4)), ["INV-25"]);

    let set_aside = || {
        alarm(Alarm::EventSetAside {
            event,
            reason: "bad".into(),
        })
    };
    let bad = || LogRecord {
        id: Some(event.into()),
        event: vec![0xff].into(),
    };
    let injected = || Event::Injected { record: bad() };
    assert_eq!(rules([injected(), set_aside()]), Vec::<&str>::new());
    assert_eq!(rules([set_aside()]), ["INV-25"]);
    let held = Event::Logged {
        node: "a1".into(),
        record: bad(),
    };
    let missed = [injected(), held, projected("a1", 1)];
    assert_eq!(rules(missed), ["INV-25"]);
}

/// The road and the log at the end, 25 quiet seconds after the last command.
#[test]
fn catches_a_log_that_does_not_say_what_the_road_does() {
    let held = |kmh| LogEvent {
        change: Some(Change::Override(Override {
            device_id: "s1".into(),
            value: Some(speed(kmh)),
        })),
        ..edit("override/s1/1.1")
    };
    let run = |event: Option<LogEvent>| {
        let [set, shown] = applied(1, 1, 60);
        let live: &[&str] = if event.is_some() {
            &["override/s1/1.1"]
        } else {
            &[]
        };
        let log = event.map(|e| (1, logged("a1", 1, 1, e)));
        let end = [entities("a1", live), projected("a1", 1)];
        let end = end.map(|event| (25_000, event));
        let events = [(0, session(true)), (0, set), (0, shown)];
        rules_at(events.into_iter().chain(log).chain(end))
    };
    assert_eq!(run(Some(held(60))), Vec::<&str>::new());
    assert_eq!(run(Some(held(80))), ["log-and-road"]);
    assert_eq!(run(None), ["log-and-road"]);
}

#[test]
fn an_epoch_counts_as_seen_once_a_command_in_doubt_is_saved() {
    let doubtful = Event::Decided {
        field: "fp1".into(),
        clock: Timestamp::from_millis(0),
        command: command(2, 1, speed(60)),
        result: AckResult::StorageFailed,
        in_doubt: true,
    };
    let old = |result| decided(1, 1, 0, 80, result);
    let stale = [doubtful.clone(), old(AckResult::StaleEpoch)];
    assert_eq!(rules(stale), Vec::<&str>::new());
    let applied = [doubtful, old(AckResult::Applied), showed(80)];
    assert!(rules(applied).contains(&"INV-05"));
}

/// Spec 004, A16: the release before cannot report a refusal that comes later.
#[test]
fn a_late_refusal_at_the_previous_release_is_excused() {
    let run = |release: Option<Release>| {
        let runs = release.map(|release| Event::Runs {
            machine: "fp1".into(),
            release,
        });
        let mut history = History::default();
        let mut record = |at, event| history.record(Timestamp::from_millis(at), event);
        if let Some(runs) = runs {
            record(0, runs);
        }
        record(0, configured());
        record(0, ran_before("fp1"));
        record(0, showed(100));
        record(0, ready("a1", true));
        record(0, session(true));
        record(0, granted("a1", 1));
        record(0, authority("a1", 1, 60_000));
        record(5, confirmed("p1"));
        let command = plan_command(1, "p1", 60, 0);
        let issued = Event::Issued {
            node: "a1".into(),
            command: command.clone(),
        };
        record(5, issued);
        record(6, obeyed(command));
        for n in 0..21 {
            record(6 + n * 1_000, refused(60));
        }
        let found = check(&history);
        found.into_iter().map(|v| v.rule).collect::<Vec<_>>()
    };
    assert_eq!(run(None), ["INV-14"]);
    assert_eq!(run(Some(Release::Previous)), Vec::<&str>::new());
}
