//! A node runs for months. What it does fifty times a second must not take longer with everything that
//! has ever happened (spec 018, AC7).
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::time::{Duration, Instant};

use caudalis_core::CommandStatus;
use caudalis_proto::field::{AckResult, output_value::Value};
use common::{Bench, at, up};

/// The shortest of many ticks, so that a busy machine does not count.
fn tick(bench: &mut Bench) -> Duration {
    let ticks = (0..200).map(|_| {
        bench.now += 1;
        let begun = Instant::now();
        std::hint::black_box(bench.core.on_tick(at(bench.now)));
        begun.elapsed()
    });
    ticks.min().unwrap()
}

/// The algorithm sets limits all day long.
#[test]
fn commands_of_the_algorithm_are_forgotten_once_they_are_settled() {
    let mut bench = Bench::new();
    let limit = |turn: u32| Some(Value::SpeedKmh(60 + 20 * (turn % 2)).into());
    let operators = bench.core.command(at(bench.now), &"s2".into(), limit(0));
    let operators = operators.unwrap().command;
    bench
        .core
        .on_ack(up(bench.now), &operators.ack(AckResult::Applied, ""));
    let send = |bench: &mut Bench, turn, answered| {
        let now = at(bench.now);
        let sent = bench.core.algorithm_command(now, &"s1".into(), limit(turn));
        let ack = sent.unwrap().command.ack(AckResult::Applied, "");
        if answered {
            bench.core.on_ack(now.uptime, &ack);
        }
    };
    // Nobody has answered these yet, however many there are.
    for turn in 0..3_000 {
        send(&mut bench, turn, false);
    }
    let sent = |bench: &Bench| bench.core.commander().desk().unwrap().sent().clone();
    assert_eq!(sent(&bench).len(), 3_001);
    bench.wait(10_001);
    for turn in 0..5_000 {
        send(&mut bench, turn, true);
    }
    let left = sent(&bench);
    assert!(left.len() <= 1_001, "{}", left.len());
    // The latest are there, and so is that of the operator.
    assert!(left.keys().any(|id| id.sequence == 8_000));
    assert!(left.keys().any(|id| id.device.as_str() == "s2"));
    assert!(left.values().all(|s| *s == CommandStatus::Applied));
    let tally = bench.core.commander().desk().unwrap().tally();
    assert_eq!((tally.issued, tally.applied), (8_001, 5_001));
    assert_eq!(tally.unconfirmed, 3_000);
}

/// What was deleted stays in the log for ever.
#[test]
fn a_tick_does_not_look_at_what_was_deleted() {
    let after = |overrides: u32| {
        let mut bench = Bench::new();
        for turn in 0..overrides {
            for value in [Some(Value::SpeedKmh(60).into()), None] {
                let now = at(bench.now);
                let sent = bench.core.command(now, &"s1".into(), value).unwrap();
                let ack = sent.command.ack(AckResult::Applied, "");
                bench.core.on_ack(now.uptime, &ack);
            }
            if turn % 100 == 0 {
                bench.now += 1;
                bench.tick();
            }
        }
        bench.wait(1);
        tick(&mut bench)
    };
    let (few, many) = (after(100), after(10_000));
    let limit = few.max(Duration::from_micros(1)) * 10;
    assert!(many < limit, "{few:?} after 100, {many:?} after 10,000");
}
