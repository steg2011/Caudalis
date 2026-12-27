//! Spec 040: the driver against simulated signs, which somebody else wrote from the same document.
#![allow(clippy::unwrap_used)]

mod bench;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bench::{
    Bench, Harm, SIGNS, conformance_signs, controller, lane, serve, sign_config, speed, text,
    values,
};
use caudalis_host::{Clock, Incoming, SystemClock};
use caudalis_ntcip_controller::Colours;
use caudalis_ntcip_dms::{Kind, Station, UdpLine, describe};
use caudalis_plugin_sdk::{Controller as _, Controllers, Wire, check_driver, serve_driver};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use proptest::prelude::*;
use tokio::sync::mpsc;

/// AC2.
#[test]
fn inv_10_33_every_face_is_shown_and_read_back() {
    for sign in SIGNS {
        let mut bench = Bench::new(sign);
        let mut faces = Vec::new();
        for value in values(sign) {
            bench.show(&value).unwrap();
            assert_eq!(bench.said(), (Some(value.clone()), true));
            let face = bench.face();
            assert_eq!(face.blank(), value == OutputValue::blank(), "{value:?}");
            assert!(!faces.contains(&face), "{value:?} looks like another");
            let colours: BTreeSet<u8> = face.pixels.iter().copied().collect();
            if sign != "message1" && !face.blank() {
                // A white number in a red ring, a red cross, arrows in green and white.
                let expected = match &value.value {
                    Some(Value::SpeedKmh(_)) => &[0, 1, 7][..],
                    Some(Value::Lane(state)) if *state == LaneState::Closed as i32 => &[0, 1],
                    Some(Value::Lane(state)) if *state == LaneState::Open as i32 => &[0, 3],
                    _ => &[0, 7],
                };
                assert!(colours.iter().eq(expected), "{value:?} in {colours:?}");
            }
            faces.push(face);

            // One that has just started and has to find out.
            bench = bench.restart_driver(sign_config(sign));
            bench.poll().unwrap();
            assert_eq!(bench.said(), (Some(value), true));
        }
    }
    let mut bench = Bench::new("message1");
    bench.show(&text("COLLISION AHEAD EXIT [2]")).unwrap();
    let lines = bench.face().lines;
    let lines: Vec<_> = lines.iter().map(|line| line.trim()).collect();
    assert_eq!(lines, ["COLLISION AHEAD", "EXIT [2]"]);
}

/// Prints the faces, for people: `cargo test -p caudalis-ntcip-dms faces -- --ignored --nocapture`.
#[test]
#[ignore = "for people to look at"]
#[allow(clippy::print_stdout)]
fn print_the_faces() {
    for sign in SIGNS {
        let mut bench = Bench::new(sign);
        for value in values(sign) {
            bench.show(&value).unwrap();
            println!("{value:?}\n{}\n", bench.face());
        }
    }
}

/// A3: signs of all colours, and with a short pause where the document allows one.
#[test]
fn signs_of_other_colours_and_slower_ones() {
    let busy = Duration::from_millis(30);
    for sign in ["lane1", "speed1"] {
        let mut bench = Bench::with(
            sign,
            controller(sign, Colours::Full, busy),
            sign_config(sign),
        );
        bench.prepare();
        let mut classic = Bench::new(sign);
        for value in values(sign) {
            bench.show(&value).unwrap();
            classic.show(&value).unwrap();
            assert!(
                bench.face() == classic.face(),
                "{value:?} has other colours"
            );
        }
        let one = controller(sign, Colours::One, busy);
        let refused = Bench::with(sign, one, sign_config(sign)).show(&speed(60));
        assert!(refused.unwrap_err().contains("one colour"));
    }
    let one = controller("message1", Colours::One, busy);
    let mut bench = Bench::with("message1", one, sign_config("message1"));
    bench.show(&text("HAZARD")).unwrap();
    assert_eq!(bench.said(), (Some(text("HAZARD")), true));
}

/// A6: only what the sign says that it shows counts.
#[test]
fn inv_10_an_acknowledgement_is_not_a_display() {
    for sign in SIGNS {
        let mut bench = Bench::new(sign);
        let [first, second] = [1, 2].map(|n: usize| values(sign)[n].clone());
        bench.show(&first).unwrap();
        bench.station.line().lies = true;
        bench.show(&second).unwrap_err();
        bench.poll().unwrap();
        assert_eq!(bench.said(), (Some(first), true));
        bench.station.line().lies = false;
        bench.show(&second).unwrap();
        assert_eq!(bench.said(), (Some(second), true));
    }
}

/// Two texts that look the same are not the same to the platform, which would go on correcting one of them.
#[test]
fn a_text_is_reported_as_it_was_asked_for() {
    let mut bench = Bench::new("message1");
    for words in ["QUEUE  AHEAD", "QUEUE AHEAD", "QUEUE AHEAD ", ""] {
        bench.show(&text(words)).unwrap();
        bench.poll().unwrap();
        assert_eq!(bench.said().0, Some(text(words)));
    }
}

/// AC3.
#[test]
fn inv_15_a_start_changes_no_display() {
    for sign in SIGNS {
        let value = values(sign)[2].clone();
        let mut bench = Bench::new(sign);
        bench.show(&value).unwrap();
        let before = bench.face();
        let mut bench = bench.restart_driver(sign_config(sign));
        bench.poll().unwrap();
        for _ in 0..100 {
            let until = bench.until();
            if !bench.station.prepare(until) {
                break;
            }
            assert!(bench.face() == before);
        }
        assert_eq!(bench.said(), (Some(value.clone()), true));
        // INV-15: nor does showing the same again send a command.
        let sent = bench.sent();
        bench.show(&value).unwrap();
        assert_eq!(bench.sent(), sent + 1, "only a question");
        // What is prepared takes a question, a command and a question. A text takes six more.
        let sent = bench.sent();
        bench.show(&values(sign)[3]).unwrap();
        let more = if sign == "message1" { 8 } else { 0 };
        assert!(bench.sent() <= sent + 3 + more, "{}", bench.sent() - sent);
    }
}

/// AC4.
#[test]
fn inv_14_a_refusal_has_a_reason() {
    let mut speeds = Bench::new("speed1");
    speeds.show(&speed(60)).unwrap();
    let mut messages = Bench::new("message1");
    messages.show(&text("HAZARD")).unwrap();
    let before = (speeds.face(), messages.face());
    for (value, reason) in [
        (speed(55), "no face for 55 km/h"),
        (lane(LaneState::Closed), "cannot show that"),
    ] {
        let refused = speeds.show(&value).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    let long = "FAR TOO MANY WORDS FOR A SIGN WITH ONLY THREE LINES OF TEXT";
    for (value, reason) in [(text(long), "does not fit"), (text("CAFÉ"), "no letters")] {
        let refused = messages.show(&value).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    // Somebody works at the sign.
    speeds.controller().set_local(true);
    let refused = speeds.show(&speed(80)).unwrap_err();
    assert!(refused.contains("taken it over"), "{refused}");
    assert_eq!(speeds.said(), (Some(speed(60)), false));
    speeds.controller().set_local(false);
    assert_eq!((speeds.face(), messages.face()), before);
    speeds.show(&speed(80)).unwrap();
    assert_eq!(speeds.said(), (Some(speed(80)), true));
}

/// AC4: the sign itself finds that a text does not fit.
#[test]
fn inv_14_the_sign_refuses_a_text() {
    let mut config = sign_config("message1");
    // The configuration has more lines than the sign.
    config.kind = Kind::Message {
        lines: 9,
        columns: 18,
    };
    let sign = controller("message1", Colours::Classic, Duration::ZERO);
    let mut bench = Bench::with("message1", sign, config);
    bench.show(&text("HAZARD")).unwrap();
    let before = bench.face();
    let refused = bench.show(&text("1\n2\n3\n4\n5\n6")).unwrap_err();
    assert_eq!(refused, "it does not fit on the sign");
    assert!(bench.face() == before);
    bench.show(&text("1\n2\n3")).unwrap();
}

/// AC4: mistakes in the configuration.
#[test]
fn a_wrong_configuration_is_told() {
    let sign = || controller("speed1", Colours::Classic, Duration::ZERO);
    let mut config = sign_config("speed1");
    config.community = "wrong".into();
    // SNMP does not tell a wrong name from no sign.
    let refused = Bench::with("speed1", sign(), config).show(&speed(80));
    assert_eq!(refused, Err("the sign does not answer".into()));

    let mut config = sign_config("speed1");
    config.kind = Kind::Speed {
        rows: 48,
        columns: 48,
    };
    let mut bench = Bench::with("speed1", sign(), config);
    let refused = bench.show(&speed(80)).unwrap_err();
    assert!(refused.contains("32 by 40 pixels, and not 48"), "{refused}");
    assert_eq!(bench.said(), (None, false));

    for change in [
        |config: &mut caudalis_ntcip_dms::SignConfig| config.graphics = 20..=40,
        |config: &mut caudalis_ntcip_dms::SignConfig| config.messages = 30..=60,
    ] {
        let mut config = sign_config("speed1");
        change(&mut config);
        config.check().unwrap();
        let refused = Bench::with("speed1", sign(), config).show(&speed(80));
        assert!(refused.is_err(), "more rows than the sign has");
    }
}

/// AC6.
#[test]
fn a_sign_that_restarts() {
    for sign in SIGNS {
        let value = values(sign)[1].clone();
        let mut bench = Bench::new(sign);
        bench.show(&value).unwrap();
        bench.clock.pass(Duration::from_secs(3));
        assert_eq!(bench.said(), (None, false), "nobody has asked for long");
        bench.station.line().gone = true;
        assert_eq!(bench.poll(), Err("the sign does not answer".to_owned()));
        assert_eq!(bench.said(), (None, false));

        bench.station.line().gone = false;
        let now = bench.clock.now();
        bench.controller().restart(now);
        // The platform hears that the sign is dark, and asks again.
        bench.poll().unwrap();
        assert_eq!(bench.said(), (Some(OutputValue::blank()), true));
        bench.prepare();
        bench.show(&value).unwrap();
        assert_eq!(bench.said(), (Some(value.clone()), true));

        // It restarts, and loses its messages, while the driver believes in them.
        let now = bench.clock.now();
        bench.controller().restart(now);
        bench.show(&value).unwrap();
        assert_eq!(bench.said(), (Some(value), true));
    }
}

/// A7: somebody at the sign shows something else, and the driver says so.
#[test]
fn inv_10_a_message_from_somebody_else() {
    let mut bench = Bench::new("message1");
    bench.show(&text("HAZARD")).unwrap();
    let now = bench.clock.now();
    bench.controller().set_local(true);
    let shown = bench.controller().show_locally("[jl3]ROADWORK", 200, now);
    assert!(shown.is_ok());
    bench.poll().unwrap();
    assert_eq!(bench.said(), (None, false));
    bench.controller().set_local(false);
    bench.show(&text("HAZARD")).unwrap();
    assert_eq!(bench.said(), (Some(text("HAZARD")), true));
}

/// A10.
#[test]
fn faults_of_a_sign() {
    let mut bench = Bench::new("speed1");
    bench.show(&speed(60)).unwrap();
    for (bit, works) in [
        (2, false),
        (8, false),
        (11, false),
        (6, true),
        (7, true),
        (13, true),
    ] {
        bench.controller().set_error(bit, true);
        bench.poll().unwrap();
        assert_eq!(bench.said().1, works, "bit {bit}");
        bench.controller().set_error(bit, false);
        bench.poll().unwrap();
        assert!(bench.said().1, "bit {bit} is gone");
    }
    // One in a hundred of 1,280 pixels.
    for (failed, works) in [(12, true), (13, false), (0, true)] {
        bench.controller().set_failed_pixels(failed);
        bench.poll().unwrap();
        assert_eq!(bench.said().1, works, "{failed} pixels");
    }
}

/// How many of the datagrams that the driver has sent since then would change something on the sign.
fn commands_since(bench: &mut Bench, sent: usize) -> usize {
    let is_set =
        |datagram: &&Vec<u8>| describe(datagram).is_some_and(|words| words.starts_with("Set"));
    bench.station.line().sent[sent..]
        .iter()
        .filter(is_set)
        .count()
}

/// A10, and A4 of spec 043: a sign with a fault may not show what it is told, so it shows nothing. The driver makes it
/// blank without being asked, takes no value for it but blank, and says of none that it is shown.
#[test]
fn inv_14_a_faulty_sign_is_blank_and_takes_nothing_else() {
    for sign in SIGNS {
        let [first, second] = [1, 2].map(|n: usize| values(sign)[n].clone());
        let mut bench = Bench::new(sign);
        // None of these leaves the sign dark by itself, so its face tells what the driver did.
        for (bit, fault) in [
            (4, "lamps"),
            (8, "controller"),
            (12, "rotor"),
            (5, "pixels"),
            (2, "power"),
        ] {
            bench.show(&first).unwrap();
            assert!(!bench.face().blank(), "{fault}");
            bench.controller().set_error(bit, true);
            if bit == 5 {
                bench.controller().set_failed_pixels(1_000);
            }
            // Nobody asks for anything, and the sign goes blank.
            bench.poll().unwrap();
            assert!(bench.face().blank(), "{fault}");
            assert_eq!(bench.said(), (Some(OutputValue::blank()), false));
            // Nor is it said to show what it showed before the fault (A15 of spec 007). It stays blank, and
            // nothing more is sent that changes it.
            let sent = bench.sent();
            for value in [&second, &first] {
                let refused = bench.show(value).unwrap_err();
                assert!(refused.contains("fault"), "{refused}");
                assert!(refused.contains(fault), "{refused}");
                assert!(refused.contains("it is blank"), "{refused}");
            }
            bench.poll().unwrap();
            bench.show(&OutputValue::blank()).unwrap();
            assert_eq!(commands_since(&mut bench, sent), 0, "{fault}");
            assert!(bench.face().blank(), "{fault}");
            // The fault has just gone, and nobody has asked the sign since. That is no reason to refuse.
            bench.controller().set_error(bit, false);
            bench.show(&first).unwrap();
            assert_eq!(bench.said(), (Some(first.clone()), true));
        }
        // A value that comes before the driver has looked makes the sign blank too.
        bench.controller().set_error(2, true);
        let refused = bench.show(&second).unwrap_err();
        assert!(
            refused.contains("power") && refused.contains("made blank"),
            "{refused}"
        );
        assert!(bench.face().blank());
        assert_eq!(bench.said(), (Some(OutputValue::blank()), false));
        bench.controller().set_error(2, false);
        bench.show(&second).unwrap();
        assert_eq!(bench.said(), (Some(second), true));
    }
}

/// A9 with A4 of spec 043: the driver does not make a sign blank that somebody at the sign has taken over.
#[test]
fn a_faulty_sign_in_local_control_is_left_alone() {
    let mut bench = Bench::new("speed1");
    let first = values("speed1")[1].clone();
    bench.show(&first).unwrap();
    let before = bench.face();
    bench.controller().set_local(true);
    bench.controller().set_error(4, true);
    let sent = bench.sent();
    bench.poll().unwrap();
    let refused = bench.show(&values("speed1")[2]).unwrap_err();
    assert!(refused.contains("taken it over"), "{refused}");
    assert_eq!(commands_since(&mut bench, sent), 0);
    assert!(bench.face() == before);
}

/// A15: faces are stored a step at a time, so a value that is to be shown now waits for one exchange and no longer.
#[test]
fn preparation_holds_up_a_value_for_one_exchange_only() {
    for sign in ["lane1", "speed1"] {
        let config = sign_config(sign);
        let answer_within = config.answer_within;
        let empty = controller(sign, Colours::Classic, Duration::ZERO);
        let mut bench = Bench::with(sign, empty, config);
        bench.station.line().takes = Duration::from_millis(10);
        // As the thread of a controller does while nobody asks for anything. It looks for a request after each round.
        let mut rounds = 0;
        loop {
            bench.station.poll(bench.until()).unwrap();
            let (began, sent) = (bench.clock.now().uptime, bench.sent());
            let more = bench.station.prepare(began + Duration::from_millis(400));
            assert!(bench.sent() <= sent + 1, "more than one request");
            assert!(bench.clock.now().uptime.since(began) <= answer_within);
            if !more {
                break;
            }
            rounds += 1;
            assert!(rounds < 2_000, "the driver is never ready");
        }
        // And it gets there: a question, a command and a question.
        let sent = bench.sent();
        bench.show(&values(sign)[3]).unwrap();
        assert_eq!(bench.sent(), sent + 3);
    }
}

/// A16: answers that did not come before the time was up say nothing about the sign, and the driver forgets nothing.
#[test]
fn one_missed_answer_is_not_a_silent_sign() {
    for sign in SIGNS {
        let [first, second] = [1, 2].map(|n: usize| values(sign)[n].clone());
        let mut config = sign_config(sign);
        config.answer_within = Duration::from_millis(100);
        let empty = controller(sign, Colours::Classic, Duration::ZERO);
        let mut bench = Bench::with(sign, empty, config);
        bench.prepare();
        bench.show(&second).unwrap();
        bench.show(&first).unwrap();
        // There is time for two requests, and both are lost.
        bench.station.line().harm = vec![Harm::Lost; 2];
        assert_eq!(
            bench.show(&second),
            Err("the sign needs more time".to_owned())
        );
        assert_eq!(bench.said(), (Some(first.clone()), true));
        // What is stored on the sign is still known: a question, a command and a question.
        let sent = bench.sent();
        bench.show(&second).unwrap();
        assert_eq!(bench.sent(), sent + 3);
        assert_eq!(bench.said(), (Some(second), true));
    }
}

/// A16: a sign that is gone is found silent by the regular questions, also if it is given a long time for each answer.
#[test]
fn a_sign_that_is_gone_is_silent_after_two_questions() {
    let mut config = sign_config("speed1");
    config.answer_within = Duration::from_millis(150);
    let empty = controller("speed1", Colours::Classic, Duration::ZERO);
    let mut bench = Bench::with("speed1", empty, config);
    bench.prepare();
    bench.show(&speed(60)).unwrap();
    // It takes what it is sent, and says nothing.
    bench.station.line().harm = vec![Harm::Lost; 100];
    let poll = |bench: &mut Bench| {
        let until = bench.clock.now().uptime + Duration::from_millis(400);
        let answer = bench.station.poll(until).map_err(|refused| refused.0);
        bench.clock.pass(Duration::from_millis(500));
        answer
    };
    // Two requests and a part of the third have room in the time for one question.
    assert_eq!(poll(&mut bench), Err("the sign needs more time".to_owned()));
    assert_eq!(poll(&mut bench), Err("the sign does not answer".to_owned()));
    assert_eq!(bench.said(), (None, false));
    // The operator is told so, though one request is all that the time for a value has room for.
    let refused = bench.show(&speed(80));
    assert_eq!(refused, Err("the sign does not answer".to_owned()));
    bench.station.line().harm.clear();
    bench.prepare();
    bench.show(&speed(80)).unwrap();
    assert_eq!(bench.said(), (Some(speed(80)), true));
}

/// A message sign has no fixed faces, so its rows are used again and again.
#[test]
fn rows_are_used_again() {
    let mut config = sign_config("message1");
    config.messages = 4..=5;
    let sign = controller("message1", Colours::Classic, Duration::ZERO);
    let mut bench = Bench::with("message1", sign, config);
    for round in 0..100 {
        let value = text(&format!("EXIT {round}"));
        bench.show(&value).unwrap();
        assert_eq!(bench.said(), (Some(value.clone()), true));
        // The one before is still there, so the way back is short.
        bench.show(&text("HAZARD")).unwrap();
        let sent = bench.sent();
        bench.show(&value).unwrap();
        assert_eq!(bench.sent(), sent + 3);
    }
}

/// A4 of spec 039 may change with an upgrade. Then the sign shows an old picture, which nobody can change as long as it is
/// on the sign.
#[test]
fn an_old_picture_is_replaced_while_it_is_shown() {
    let mut bench = Bench::new("speed1");
    let now = bench.clock.now();
    // Row 6 has 60, and the driver that comes next has another face in that row.
    bench.show(&speed(60)).unwrap();
    bench.controller().set_local(true);
    let shown = bench.controller().show_locally("[g6]", 200, now);
    assert!(shown.is_ok());
    bench.controller().set_local(false);
    let mut config = sign_config("speed1");
    config.graphics = 2..=19;
    let mut bench = bench.restart_driver(config);
    // Its own row is the one with the old picture.
    bench.show(&speed(50)).unwrap();
    assert_eq!(bench.said(), (Some(speed(50)), true));
    // The next driver knows it where it is, and leaves it there.
    let mut config = sign_config("speed1");
    config.graphics = 2..=19;
    let mut bench = bench.restart_driver(config);
    bench.show(&speed(50)).unwrap();
    assert_eq!(bench.said(), (Some(speed(50)), true));
    let sets = |datagram: &&Vec<u8>| datagram.contains(&0xA3);
    assert_eq!(bench.station.line().sent.iter().filter(sets).count(), 0);
    bench.prepare();
    for value in values("speed1") {
        bench.show(&value).unwrap();
        assert_eq!(bench.said(), (Some(value), true));
        bench.prepare();
    }
}

/// A12: a sign that is too slow for a new text at once has it a moment later, because the driver goes on.
#[test]
fn a_slow_sign_gets_there() {
    let mut config = sign_config("message1");
    config.answer_within = Duration::from_millis(100);
    let sign = controller("message1", Colours::Classic, Duration::ZERO);
    let mut bench = Bench::with("message1", sign, config);
    bench.station.line().takes = Duration::from_millis(40);
    bench.poll().unwrap();
    let mut tries = 0;
    while bench.show(&text("HAZARD")).is_err() {
        bench.prepare();
        tries += 1;
        assert!(tries < 5, "it never gets there");
    }
    assert_eq!(bench.said(), (Some(text("HAZARD")), true));
}

fn harm() -> impl Strategy<Value = Harm> {
    prop_oneof![
        4 => Just(Harm::None),
        2 => Just(Harm::Lost),
        2 => any::<u8>().prop_map(Harm::Damaged),
        1 => Just(Harm::Twice),
        1 => Just(Harm::Late),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// AC5.
    #[test]
    fn inv_10_a_bad_line_tells_no_lie(
        sign in prop::sample::select(&SIGNS[..]),
        ready in any::<bool>(),
        steps in prop::collection::vec((any::<prop::sample::Index>(), prop::collection::vec(harm(), 0..30), 0..20u8), 1..10),
    ) {
        let mut bench = if ready {
            Bench::new(sign)
        } else {
            let controller = controller(sign, Colours::Classic, Duration::ZERO);
            Bench::with(sign, controller, sign_config(sign))
        };
        // What each value looks like, from a good line.
        let mut good = Bench::new(sign);
        let mut looks = |value: &OutputValue| {
            good.show(value).unwrap();
            good.face()
        };
        // It has restarted, and the driver has not heard from it since.
        let mut unheard = false;
        for (value, harm, restart) in steps {
            let value = value.get(&values(sign)).clone();
            bench.station.line().harm = harm;
            if restart == 0 {
                let now = bench.clock.now();
                bench.controller().restart(now);
                unheard = true;
            }
            if bench.show(&value).is_ok() {
                unheard = false;
                prop_assert!(bench.face() == looks(&value), "{value:?} is not on the sign");
            }
            if let (Some(said), true, false) = (bench.said().0, bench.said().1, unheard) {
                prop_assert!(bench.face() == looks(&said), "says {said:?}");
            }
            let until = bench.until();
            bench.station.prepare(until);
        }
        bench.station.line().harm.clear();
        bench.prepare();
        for value in values(sign).into_iter().take(4) {
            prop_assert_eq!(bench.show(&value), Ok(()));
            prop_assert_eq!(bench.said(), (Some(value), true));
        }
    }
}

/// AC7, with the driver in this process. `process.rs` has it in one of its own, with all signs at once.
#[test]
fn the_driver_keeps_to_the_contract_with_a_message_sign() {
    the_driver_keeps_to_the_contract("message1");
}

#[test]
fn the_driver_keeps_to_the_contract_with_a_lane_sign() {
    the_driver_keeps_to_the_contract("lane1");
}

#[test]
fn the_driver_keeps_to_the_contract_with_a_speed_sign() {
    the_driver_keeps_to_the_contract("speed1");
}

fn the_driver_keeps_to_the_contract(sign: &str) {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new().unwrap());
    let line = UdpLine::new(serve(sign));
    let station = Station::new(sign_config(sign), line, clock.clone(), 7);
    let signs = Controllers::start(vec![station], clock).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let to = |to: mpsc::Sender<Incoming>| {
        move |subject: String, payload: Vec<u8>| {
            let _ = to.try_send(Incoming {
                link: 0,
                subject,
                payload: payload.into(),
            });
        }
    };
    let (to_driver, driver_inbox) = mpsc::channel(256);
    let (to_check, check_inbox) = mpsc::channel(256);
    let driver = Wire::new(to(to_check), driver_inbox);
    let check = Wire::new(to(to_driver), check_inbox);
    let broken = runtime.block_on(async {
        let mut signs_to_test = conformance_signs();
        signs_to_test.retain(|test| test.device.as_str() == sign);
        tokio::select! {
            () = serve_driver("ntcip", driver, signs) => panic!("the driver has stopped"),
            broken = check_driver("ntcip", check, &signs_to_test) => broken,
        }
    });
    assert_eq!(broken, Vec::<String>::new());
}
