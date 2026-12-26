use caudalis_ntcip_controller::Colours;

use crate::station::*;

/// A sign with the message A of priority 100 on it, for 10 minutes.
fn showing() -> Station {
    let mut station = Station::new(VMS, Colours::Classic);
    assert_eq!(station.define(4, 1, "A", 100), 4);
    assert_eq!(station.activate(10, 100, (4, 1), message_crc("A")), 0);
    station
}

fn error(station: &mut Station) -> i64 {
    station.number("6.17.0")
}

#[test]
fn what_is_on_the_sign() {
    let mut station = showing();
    let crc = message_crc("A");
    assert_eq!(station.text("6.3.0"), code(10, 100, (4, 1), crc));
    assert_eq!(station.text("6.5.0"), id((4, 1), crc));
    assert_eq!(station.get("6.6.0"), Data::Other(0x40, vec![10, 1, 2, 3]));
    assert_eq!(station.number("6.7.0"), 8);
    assert_eq!(station.number("5.8.1.8.5.1"), 100);
    assert_eq!(station.text("5.8.1.3.5.1"), b"A");
    assert_eq!(station.number("5.8.1.5.5.1"), i64::from(crc));
    assert_eq!((station.number("6.4.0"), error(&mut station)), (10, 2));
    station.wait(1);
    assert_eq!(station.number("6.4.0"), 10);
    station.wait(59);
    assert_eq!(station.number("6.4.0"), 9);
    // A change of the row does not change the sign.
    assert_eq!(station.define(4, 1, "B", 1), 4);
    assert_eq!(station.lines(), ["A"]);
}

#[test]
fn the_checks_in_their_order() {
    let mut station = showing();
    station.define(4, 2, "B", 1);
    station.set_one("5.8.1.9.4.3", 6);
    let (b, wrong) = (message_crc("B"), 0x1234);
    for (place, crc, priority, expected) in [
        // Each has every fault that is looked for later.
        ((1, 0), wrong, 1, 5),
        ((5, 1), wrong, 1, 5),
        ((9, 1), wrong, 1, 5),
        ((4, 0), wrong, 1, 6),
        ((4, 5), wrong, 1, 6),
        ((4, 3), wrong, 1, 4),
        ((4, 4), wrong, 1, 4),
        ((4, 2), wrong, 1, 7),
        ((7, 9), wrong, 1, 7),
        ((6, 1), wrong, 1, 7),
        ((4, 2), b, 99, 3),
    ] {
        let before = station.text("6.3.0");
        assert_eq!(station.activate(5, priority, place, crc), GEN_ERR);
        assert_eq!(error(&mut station), expected, "{place:?} with {crc:x}");
        assert_eq!(station.text("6.24.0"), code(5, priority, place, crc));
        assert_eq!(station.syntax(), (2, 0));
        assert_eq!(station.number("9.7.1.0"), 1 << 7);
        assert_eq!(station.text("6.3.0"), before);
        assert_eq!(
            (station.lines(), station.number("6.4.0")),
            (vec!["A".into()], 10)
        );
    }
    // The same priority is enough.
    assert_eq!(station.activate(5, 100, (4, 2), b), 0);
    assert_eq!((error(&mut station), station.number("9.7.1.0")), (2, 0));
    assert_eq!(station.lines(), ["B"]);
    assert_eq!(station.set_one("6.3.0", &[0; 11][..]), BAD_VALUE);
}

#[test]
fn the_text_is_checked_last() {
    let mut station = Station::new(VMS, Colours::Classic);
    // The X is where the default says. Text at its right cannot come before text at the left.
    let multi = "X[jl2]LEFT";
    assert_eq!(station.set_one("4.6.0", 2), 0);
    assert_eq!(station.define(4, 1, multi, 1), 4);
    assert_eq!(station.set_one("4.6.0", 4), 0);
    let crc = message_crc(multi);
    assert_eq!(station.activate(5, 1, (4, 1), crc), GEN_ERR);
    assert_eq!((error(&mut station), station.syntax()), (8, (11, 1)));
    assert!(station.face().blank());
}

#[test]
fn blank_messages() {
    let mut station = showing();
    assert_eq!(station.activate(5, 200, (7, 50), 0), 0);
    assert!(station.face().blank());
    assert_eq!(station.number("5.8.1.8.5.1"), 50);
    assert_eq!(station.text("6.5.0"), id((7, 50), 0));
    // The schedule has nothing else to show.
    assert_eq!(station.activate(5, 200, (6, 1), 0), 0);
    assert_eq!(station.number("6.7.0"), 9);
    assert_eq!(station.text("6.5.0"), id((7, 1), 0));
}

#[test]
fn a_message_ends() {
    let mut station = showing();
    station.define(3, 1, "END", 7);
    let end = id((3, 1), message_crc("END"));
    assert_eq!(station.set_one("6.15.0", &end[..]), 0);
    station.wait(599);
    assert_eq!(
        (station.lines(), station.number("6.4.0")),
        (vec!["A".into()], 1)
    );
    station.wait(1);
    // Nobody has to ask first.
    assert_eq!(station.lines(), ["END"]);
    assert_eq!(station.number("6.7.0"), 14);
    assert_eq!(station.number("6.4.0"), 65_535);
    assert_eq!(station.get("6.6.0"), Data::Other(0x40, vec![0; 4]));
    let mut own = code(65_535, 255, (3, 1), message_crc("END"));
    own[8..].copy_from_slice(&[127, 0, 0, 1]);
    assert_eq!(station.text("6.3.0"), own);
}

#[test]
fn the_time_that_remains_can_be_set() {
    let mut station = showing();
    assert_eq!(station.set_one("6.4.0", 65_535), 0);
    station.wait(1_000_000);
    assert_eq!(
        (station.lines(), station.number("6.4.0")),
        (vec!["A".into()], 65_535)
    );
    assert_eq!(station.set_one("6.4.0", 2), 0);
    station.wait(119);
    assert_eq!(station.lines(), ["A"]);
    station.wait(1);
    assert!(station.face().blank());
    assert_eq!(station.set_one("6.4.0", 65_536), BAD_VALUE);

    let mut station = showing();
    assert_eq!(station.set_one("6.4.0", 0), 0);
    assert!(station.face().blank());
}

#[test]
fn an_end_that_cannot_be_shown_leaves_the_sign_dark() {
    let mut station = showing();
    let end = id((4, 3), 0x1111);
    station.set_one("6.15.0", &end[..]);
    station.set_one("6.4.0", 0);
    assert!(station.face().blank());
    assert_eq!((error(&mut station), station.number("6.7.0")), (4, 14));
    assert_eq!(station.text("6.24.0")[3..8], end);
    assert_eq!(station.text("6.5.0"), id((7, 1), 0));
    assert_eq!(station.number("9.7.1.0"), 1 << 7);
}

#[test]
fn an_end_that_is_the_message_itself() {
    let mut station = showing();
    station.set_one("6.15.0", &id((5, 1), 0)[..]);
    station.wait(3_600);
    assert_eq!(
        (station.lines(), station.number("6.4.0")),
        (vec!["A".into()], 0)
    );
    assert_eq!(station.number("6.7.0"), 14);
}

#[test]
fn silence() {
    let mut station = Station::new(VMS, Colours::Classic);
    station.define(3, 1, "LOST", 1);
    station.define(4, 1, "A", 100);
    station.set_one("6.12.0", &id((3, 1), message_crc("LOST"))[..]);
    station.activate(65_535, 100, (4, 1), message_crc("A"));
    station.wait(100_000);
    assert_eq!(station.lines(), ["A"]);
    assert_eq!(station.set_one("6.13.0", 5), 0);
    station.wait(300);
    // Exactly the time that is allowed. Somebody else does not count.
    assert_eq!(station.lines(), ["A"]);
    let other = message("private", 0xA0, 1, &[]);
    assert!(station.controller.receive(station.now(), &other).is_none());
    station.millis += 1;
    assert_eq!(station.lines(), ["LOST"]);
    assert_eq!(station.number("6.7.0"), 12);
    assert_eq!(station.number("9.7.1.0"), 1 << 1);
    assert_eq!(station.number("9.7.1.0"), 1 << 1);
    // Its own message has the priority of its row, not 255.
    assert_eq!(station.activate(9, 1, (4, 1), message_crc("A")), 0);
    assert_eq!(station.number("9.7.1.0"), 0);
}

#[test]
fn the_switch_in_the_cabinet() {
    let mut station = showing();
    let now = station.now();
    let refused = station
        .controller
        .show_locally("HERE", 255, now)
        .unwrap_err();
    assert_eq!((refused.error, error(&mut station)), (10, 10));
    assert_eq!(station.set_one("6.1.0", 5), BAD_VALUE);

    station.controller.set_local(true);
    assert_eq!(station.number("6.1.0"), 2);
    assert_eq!(station.set_one("4.5.0", 1), GEN_ERR);
    let crc = message_crc("A");
    assert_eq!(station.activate(9, 255, (4, 1), crc), GEN_ERR);
    assert_eq!((error(&mut station), station.syntax()), (9, (2, 0)));
    assert_eq!(station.text("6.24.0"), code(9, 255, (4, 1), crc));
    let refused = station
        .controller
        .show_locally("HERE", 99, now)
        .unwrap_err();
    assert_eq!(refused.error, 3);
    station.controller.show_locally("HERE", 101, now).unwrap();
    assert_eq!(
        (station.lines(), station.number("6.7.0")),
        (vec!["HERE".into()], 2)
    );
    assert_eq!(station.text("6.5.0")[..3], [4, 0, 4]);
    let refused = station
        .controller
        .show_locally("[oops]", 255, now)
        .unwrap_err();
    assert_eq!((refused.error, refused.syntax, refused.position), (8, 3, 0));

    assert_eq!(station.set_one("6.1.0", 4), BAD_VALUE);
    assert_eq!(station.set_one("6.1.0", 5), 0);
    assert_eq!(station.number("6.1.0"), 5);
    assert_eq!(station.activate(9, 255, (4, 1), crc), 0);
    assert_eq!(station.lines(), ["A"]);
    let refused = station
        .controller
        .show_locally("HERE", 255, now)
        .unwrap_err();
    assert_eq!(refused.error, 11);
    station.controller.set_local(false);
    assert_eq!(station.number("6.1.0"), 4);
}

#[test]
fn nobody_is_lost_in_local_control() {
    let mut station = showing();
    station.set_one("6.4.0", 65_535);
    station.set_one("6.13.0", 1);
    station.controller.set_local(true);
    station.wait(3_600);
    assert_eq!(station.lines(), ["A"]);
    // The timer starts again from the last moment that the controller knows of.
    assert_eq!(station.number("6.1.0"), 2);
    station.controller.set_local(false);
    station.wait(60);
    assert_eq!(station.lines(), ["A"]);
    station.wait(1);
    assert!(station.face().blank());
}

#[test]
fn power_and_reset() {
    let mut station = Station::new(VMS, Colours::Classic);
    station.define(3, 1, "SHORT", 1);
    station.define(3, 2, "RESET", 1);
    station.define(4, 1, "A", 1);
    station.set_one("6.8.0", &id((3, 1), message_crc("SHORT"))[..]);
    station.set_one("6.11.0", &id((3, 2), message_crc("RESET"))[..]);
    station.activate(9, 9, (4, 1), message_crc("A"));
    // All outages are long, and the message for them is blank.
    station.controller.restart(station.now());
    assert!(station.face().blank());
    assert_eq!(station.number("6.7.0"), 10);
    assert_eq!(
        (station.number("5.8.1.9.4.1"), station.number("5.8.1.9.3.1")),
        (1, 4)
    );
    station.set_one("6.10.0", 60);
    station.controller.restart(station.now());
    assert_eq!(station.lines(), ["SHORT"]);
    assert_eq!(station.set_one("6.2.0", 1), 0);
    assert_eq!(
        (station.lines(), station.number("6.7.0")),
        (vec!["RESET".into()], 11)
    );
    assert_eq!(station.number("6.2.0"), 0);
    // What was on the sign can stay.
    station.set_one("6.8.0", &id((5, 1), 0)[..]);
    station.controller.restart(station.now());
    assert_eq!(
        (station.lines(), station.number("6.7.0")),
        (vec!["RESET".into()], 10)
    );
}

#[test]
fn broken_things() {
    let mut station = showing();
    for bit in [2, 11] {
        station.controller.set_error(bit, true);
        assert!(station.face().blank());
        assert_eq!(station.number("9.7.1.0"), 1 << bit);
        // The message is there all the same.
        assert_eq!(station.text("5.8.1.3.5.1"), b"A");
        station.controller.set_error(bit, false);
        assert_eq!(station.lines(), ["A"]);
    }
    station.controller.set_error(8, true);
    assert_eq!(station.number("9.7.10.0"), 1);
    station.controller.set_failed_pixels(3);
    assert_eq!(station.number("9.7.1.0"), 1 << 8 | 1 << 5);
    assert_eq!(station.number("9.7.2.0"), 3);
    station.controller.set_failed_pixels(0);
    station.controller.set_error(0, true);
    station.controller.set_error(200, true);
    assert_eq!(station.number("9.7.1.0"), 1 << 8);
}

#[test]
fn defaults_are_those_of_the_moment_of_activation() {
    let mut station = showing();
    assert_eq!(station.set_one("4.8.0", 77), 0);
    assert_eq!(station.set_one("4.2.0", 1), 0);
    assert_eq!(
        (station.number("4.22.0"), station.text("4.25.0")),
        (30, vec![9])
    );
    assert_eq!(station.text("4.13.0"), [1]);
    assert!(station.face().pixels.contains(&9));
    assert_eq!(station.activate(9, 255, (4, 1), message_crc("A")), 0);
    assert_eq!(
        (station.number("4.22.0"), station.text("4.25.0")),
        (77, vec![1])
    );
    assert!(station.face().pixels.contains(&1));
    // Colours and justifications that it does not have.
    assert_eq!(station.set_one("4.2.0", 10), GEN_ERR);
    assert_eq!(station.set_one("4.13.0", &[1, 2, 3][..]), GEN_ERR);
    assert_eq!(station.set_one("4.13.0", &[1, 2][..]), BAD_VALUE);
    assert_eq!(station.set_one("4.6.0", 5), BAD_VALUE);
    let mut full = Station::new(VMS, Colours::Full);
    assert_eq!(full.set_one("4.2.0", 1), GEN_ERR);
    assert_eq!(full.set_one("4.13.0", &[0, 0, 200][..]), 0);
    assert_eq!(full.number("4.2.0"), 5);
}
