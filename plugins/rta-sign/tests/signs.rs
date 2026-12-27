//! Spec 039: the driver against simulated controllers, which somebody else wrote from the same document.
#![allow(clippy::unwrap_used)]

mod bench;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bench::{
    Bench, Harm, SIGNS, conformance_signs, controller, lane, serve, speed, station_config, text,
    values,
};
use caudalis_host::{Clock, Incoming, SystemClock};
use caudalis_plugin_sdk::{Controller, Controllers, Wire, check_driver, serve_driver};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_rta_controller::Annulus;
use caudalis_rta_sign::{Kind, Station, TcpLine};
use proptest::prelude::*;
use tokio::sync::mpsc;

/// A line on which something always comes, and never an answer: noise, or packets for somebody else.
struct Chatter {
    clock: Arc<bench::TestClock>,
    read: u32,
}

impl caudalis_rta_sign::Line for Chatter {
    fn send(&mut self, _: &[u8], _: Duration) -> std::io::Result<()> {
        Ok(())
    }

    fn receive(&mut self, within: Duration) -> std::io::Result<Vec<u8>> {
        self.read += 1;
        assert!(self.read < 10_000, "the driver waits for ever");
        // Sooner than the driver gives up on an answer.
        let gap = Duration::from_millis(5);
        self.clock
            .pass(gap.min(within).max(Duration::from_millis(1)));
        Ok(b"\x15noise".to_vec())
    }

    fn reset(&mut self) {}
}

/// The thread of a controller that waited for ever would say for ever that its signs are well.
#[test]
fn inv_10_a_line_that_never_falls_silent_does_not_hold_the_driver() {
    let clock = Arc::new(bench::TestClock::default());
    let line = Chatter {
        clock: clock.clone(),
        read: 0,
    };
    let mut station = Station::new(station_config(), line, clock.clone());
    let begun = clock.now().uptime;
    let until = begun + Duration::from_millis(180);
    assert!(station.poll(until).is_err());
    let took = clock.now().uptime.since(begun);
    assert!(took <= Duration::from_millis(200), "{took:?}");
    let said = station.signs();
    assert!(
        said.iter()
            .all(|sign| !sign.healthy && sign.shows.is_none())
    );
}

/// AC2.
#[test]
fn inv_10_33_every_face_is_shown_and_read_back() {
    let mut bench = Bench::new();
    for sign in SIGNS {
        let mut faces = Vec::new();
        for value in values(sign) {
            bench.show(sign, &value).unwrap();
            assert_eq!(bench.said(sign), (Some(value.clone()), true));
            let face = bench.face(sign);
            assert_eq!(face.blank(), value == OutputValue::blank(), "{value:?}");
            let ring = matches!(face.annulus, Annulus::On);
            assert_eq!(
                ring,
                matches!(value.value, Some(Value::SpeedKmh(_))),
                "{value:?}"
            );
            assert!(
                !faces.contains(&face),
                "{value:?} looks like something else"
            );
            faces.push(face);

            // One that has just started and has to find out.
            bench = bench.restart_driver();
            bench.poll().unwrap();
            assert_eq!(bench.said(sign), (Some(value), true));
        }
    }
    bench
        .show("message1", &text("COLLISION AHEAD EXIT NOW"))
        .unwrap();
    let lines = bench.face("message1").lines;
    assert_eq!(
        lines,
        [
            " COLLISION AHEAD  ",
            "     EXIT NOW     ",
            "                  "
        ]
    );
    // A cross is red.
    bench.show("lane1", &lane(LaneState::Closed)).unwrap();
    let colours: BTreeSet<u8> = bench.face("lane1").pixels.into_iter().collect();
    assert_eq!(colours, [0, 1].into());
}

/// Prints the faces, for people: `cargo test -p caudalis-rta-sign faces -- --ignored --nocapture`.
#[test]
#[ignore = "for people to look at"]
#[allow(clippy::print_stdout)]
fn print_the_faces() {
    let mut bench = Bench::new();
    for sign in ["speed1", "lane1"] {
        for value in values(sign) {
            bench.show(sign, &value).unwrap();
            println!("{value:?}\n{}\n", bench.face(sign));
        }
    }
}

/// A7: only what the controller says that it shows counts.
#[test]
fn inv_10_an_acknowledgement_is_not_a_display() {
    let mut bench = Bench::new();
    bench.show("message1", &text("ONE")).unwrap();
    bench.show("message1", &text("TWO")).unwrap();
    // The first frame that the driver has stored.
    bench.station.line().shows_instead = Some(1);
    bench.show("message1", &text("THREE")).unwrap_err();
    bench.poll().unwrap();
    assert_eq!(bench.said("message1"), (Some(text("ONE")), true));
    bench.station.line().shows_instead = None;
    bench.show("message1", &text("THREE")).unwrap();
}

/// The controller stores a frame, and its answers are lost. Nobody knows then what is in the frame.
#[test]
fn inv_10_a_frame_without_an_answer_is_unknown() {
    let mut config = station_config();
    config
        .signs
        .retain(|device, _| device.as_str() == "message1");
    config.frames = 1..=3;
    config.check().unwrap();
    let mut bench = Bench::with(controller(), config);
    for words in ["ONE", "TWO", "THREE"] {
        bench.show("message1", &text(words)).unwrap();
    }
    // A question and its answer, and then a frame in the place of the first, sent four times.
    let mut harm = vec![Harm::None; 2];
    harm.extend([Harm::None, Harm::Lost].repeat(4));
    harm.reverse();
    bench.station.line().harm = harm;
    bench.show("message1", &text("FOUR")).unwrap_err();
    assert!(bench.station.line().harm.is_empty());
    bench.show("message1", &text("ONE")).unwrap();
    assert_eq!(bench.face("message1").lines[1].trim(), "ONE");
}

/// Two texts that look the same are not the same to the platform, which would go on correcting one of them.
#[test]
fn a_text_is_reported_as_it_was_asked_for() {
    let mut bench = Bench::new();
    for words in ["QUEUE  AHEAD", "QUEUE AHEAD", "QUEUE AHEAD ", ""] {
        bench.show("message1", &text(words)).unwrap();
        bench.poll().unwrap();
        assert_eq!(bench.said("message1").0, Some(text(words)));
    }
}

/// AC3.
#[test]
fn inv_15_a_start_changes_no_display() {
    let mut bench = Bench::new();
    let shown = [text("HAZARD"), lane(LaneState::Closed), speed(40)];
    for (sign, value) in SIGNS.iter().zip(&shown) {
        bench.show(sign, value).unwrap();
    }
    let before = SIGNS.map(|sign| bench.face(sign));
    let mut bench = bench.restart_driver();
    bench.poll().unwrap();
    loop {
        let until = bench.until();
        if !bench.station.prepare(until) {
            break;
        }
        assert_eq!(SIGNS.map(|sign| bench.face(sign)), before);
    }
    for (sign, value) in SIGNS.iter().zip(shown) {
        assert_eq!(bench.said(sign), (Some(value.clone()), true));
        // INV-15: nor does showing the same again send a command.
        let sent = bench.station.line().sent.len();
        bench.show(sign, &value).unwrap();
        assert_eq!(bench.station.line().sent.len(), sent + 1, "only a question");
    }
    // The faces are there, so a change takes a question, a command and a question.
    let sent = bench.station.line().sent.len();
    bench.show("speed1", &speed(110)).unwrap();
    assert_eq!(bench.station.line().sent.len(), sent + 3);
}

/// AC4.
#[test]
fn inv_14_a_refusal_has_a_reason() {
    let mut bench = Bench::new();
    bench.show("speed1", &speed(60)).unwrap();
    bench.show("message1", &text("HAZARD")).unwrap();
    let before = SIGNS.map(|sign| bench.face(sign));
    for (sign, value, reason) in [
        ("speed1", speed(55), "no face for 55 km/h"),
        ("speed1", lane(LaneState::Closed), "cannot show that"),
        (
            "message1",
            text("FAR TOO MANY WORDS FOR A SIGN WITH ONLY THREE LINES OF TEXT"),
            "does not fit",
        ),
        ("message1", text("CAFÉ"), "no letters"),
        ("other", speed(60), "no such sign"),
    ] {
        let refused = bench.show(sign, &value).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    // Somebody works at the cabinet.
    bench.station.line().controller.set_facility_switch(true);
    let refused = bench.show("speed1", &speed(80)).unwrap_err();
    assert!(refused.contains("taken over"), "{refused}");
    bench.station.line().controller.set_facility_switch(false);
    assert_eq!(SIGNS.map(|sign| bench.face(sign)), before);
    bench.show("speed1", &speed(80)).unwrap();
}

/// AC4: mistakes in the configuration.
#[test]
fn a_wrong_configuration_is_told() {
    let mut config = station_config();
    config.password_offset = 1;
    let mut bench = Bench::with(controller(), config);
    let refused = bench.show("speed1", &speed(80)).unwrap_err();
    assert!(refused.contains("password"), "{refused}");
    assert_eq!(bench.said("speed1"), (None, false));

    let mut config = station_config();
    if let Some(sign) = config.signs.get_mut("speed1") {
        sign.kind = Kind::Speed {
            rows: 48,
            columns: 48,
        };
    }
    let mut bench = Bench::with(controller(), config);
    let refused = bench.show("speed1", &speed(80));
    // The controller cannot tell for which of its signs a frame is, so it may find out only now.
    assert!(refused.is_err(), "a face of another size is shown");
}

/// AC6.
#[test]
fn a_controller_that_restarts() {
    let mut bench = Bench::new();
    bench.show("speed1", &speed(60)).unwrap();
    bench.station.line().gone = true;
    assert_eq!(
        bench.poll(),
        Err("the controller does not answer".to_owned())
    );
    bench.clock.pass(Duration::from_secs(3));
    assert_eq!(bench.said("speed1"), (None, false));

    bench.station.line().gone = false;
    bench.station.line().controller.restart();
    // The platform hears that the sign is dark, and asks again.
    bench.poll().unwrap();
    assert_eq!(bench.said("speed1"), (None, true));
    bench.show("speed1", &speed(60)).unwrap();
    assert_eq!(bench.said("speed1"), (Some(speed(60)), true));

    // The controller restarts while the driver believes in its session.
    bench.station.line().controller.restart();
    if bench.poll().is_err() {
        bench.poll().unwrap();
    }
    assert_eq!(bench.said("speed1"), (None, true));
    bench.show("speed1", &speed(60)).unwrap();
}

/// Spec 039, A8.
#[test]
fn faults_of_a_sign() {
    let mut bench = Bench::new();
    bench.show("speed1", &speed(60)).unwrap();
    // Several LEDs, one LED.
    for (code, works) in [(0x08, false), (0x07, true), (0x00, true)] {
        let now = bench.clock.now();
        bench.station.line().controller.set_fault(3, code, now);
        bench.poll().unwrap();
        assert_eq!(bench.said("speed1").1, works, "{code}");
        assert!(bench.said("lane1").1, "{code}");
    }
}

/// A message sign has no fixed faces, so its frames are used again and again.
#[test]
fn frames_are_used_again() {
    let mut config = station_config();
    // The faces, one for each sign, and one more.
    config.frames = 1..=37;
    config.check().unwrap();
    let mut bench = Bench::with(controller(), config);
    for round in 0..300 {
        let value = text(&format!("EXIT {round}"));
        bench.show("message1", &value).unwrap();
        assert_eq!(bench.said("message1"), (Some(value), true));
    }
    bench.show("lane1", &lane(LaneState::Closed)).unwrap();
}

/// The line repeats the question for a seed, so the controller sends two and waits for the password of the second. The
/// driver must not stay one seed behind for ever.
#[test]
fn a_seed_too_many_does_not_lock_the_driver_out() {
    let mut bench = Bench::new();
    bench.station.line().harm = vec![Harm::Twice];
    for kmh in [60, 80] {
        assert_eq!(bench.show("speed1", &speed(kmh)), Ok(()));
    }
}

/// Longer than the 255 numbers of a session (TSI-SP-003 5.0, 3.3.2.1).
#[test]
fn a_session_goes_round_the_numbers() {
    let mut bench = Bench::new();
    for _ in 0..600 {
        bench.poll().unwrap();
    }
    let starts = bench.station.line().sent.iter();
    let starts = starts.filter(|packet| packet[7..].starts_with(b"\x0202"));
    assert_eq!(starts.count(), 1);
}

fn harm() -> impl Strategy<Value = Harm> {
    prop_oneof![
        4 => Just(Harm::None),
        2 => Just(Harm::Lost),
        2 => any::<u8>().prop_map(Harm::Damaged),
        1 => any::<u8>().prop_map(Harm::Cut),
        1 => Just(Harm::Twice),
        1 => Just(Harm::Late),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// AC5.
    #[test]
    fn inv_10_a_bad_line_tells_no_lie(
        steps in prop::collection::vec((0..3usize, any::<prop::sample::Index>(), prop::collection::vec(harm(), 0..12), 0..20u8), 1..14),
    ) {
        let mut bench = Bench::new();
        // What each value looks like, from a good line.
        let mut good = Bench::new();
        let mut looks = |sign: &str, value: &OutputValue| {
            good.show(sign, value).unwrap();
            good.face(sign)
        };
        // It has restarted, and the driver has not heard from it since.
        let mut unheard = false;
        for (sign, value, harm, restart) in steps {
            let sign = SIGNS[sign];
            let value = value.get(&values(sign)).clone();
            bench.station.line().harm = harm;
            if restart == 0 {
                bench.station.line().controller.restart();
                unheard = true;
            }
            if bench.show(sign, &value).is_ok() {
                unheard = false;
                prop_assert_eq!(bench.face(sign), looks(sign, &value));
            }
            for sign in SIGNS.iter().filter(|_| !unheard) {
                if let (Some(said), true) = bench.said(sign) {
                    prop_assert_eq!(bench.face(sign), looks(sign, &said), "{} says {:?}", sign, said);
                }
            }
        }
        bench.station.line().harm.clear();
        // The first may still end a session in which nobody knows the numbers.
        let _ = bench.poll();
        for sign in SIGNS {
            for value in values(sign).into_iter().take(3) {
                prop_assert_eq!(bench.show(sign, &value), Ok(()));
                prop_assert_eq!(bench.said(sign), (Some(value), true));
            }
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
    let (at, _controller) = serve();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new().unwrap());
    let station = Station::new(station_config(), TcpLine::new(at), clock.clone());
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
            () = serve_driver("rta", driver, signs) => panic!("the driver has stopped"),
            broken = check_driver("rta", check, &signs_to_test) => broken,
        }
    });
    assert_eq!(broken, Vec::<String>::new());
}
