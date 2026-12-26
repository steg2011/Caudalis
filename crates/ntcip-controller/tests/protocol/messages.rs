use std::time::Duration;

use caudalis_ntcip_controller::Colours;

use crate::station::*;

const STATUS: &str = "5.8.1.9.4.1";
const MULTI: &str = "5.8.1.3.4.1";

fn slow() -> Station {
    Station::with(caudalis_ntcip_controller::ControllerConfig {
        busy: Duration::from_secs(2),
        ..config(VMS, Colours::Classic)
    })
}

/// A station whose volatile row 1 is in this state.
fn in_state(state: i64) -> Station {
    let mut station = slow();
    if state == 1 {
        return station;
    }
    assert_eq!(station.set_one(STATUS, 6), 0);
    if state == 2 {
        return station;
    }
    let text = if state == 5 { "[xx]" } else { "TEXT" };
    assert_eq!(station.set_one(MULTI, text), 0);
    assert_eq!(station.set_one(STATUS, 7), 0);
    if state != 3 {
        station.wait(2);
    }
    station
}

#[test]
fn the_state_machine() {
    // For each state, what becomes of modifyReq, validateReq and notUsedReq. 0 is badValue.
    for (state, after) in [
        (1, [2, 0, 1]),
        (2, [2, 3, 1]),
        (3, [0, 0, 1]),
        (4, [2, 0, 1]),
        (5, [2, 0, 1]),
    ] {
        for (request, after) in (6..).zip(after) {
            let mut station = in_state(state);
            assert_eq!(station.number(STATUS), state);
            let status = station.set_one(STATUS, request);
            let expected = if after == 0 {
                (BAD_VALUE, state)
            } else {
                (0, after)
            };
            let found = (status, station.number(STATUS));
            assert_eq!(found, expected, "{request} in state {state}");
        }
        // The states cannot be set, and there are no other requests.
        for value in [-1, 0, 1, 2, 3, 4, 5, 9, 1 << 40] {
            let mut station = in_state(state);
            assert_eq!(station.set_one(STATUS, value), BAD_VALUE);
        }
        let mut station = in_state(state);
        let expected = if state == 2 { 0 } else { GEN_ERR };
        assert_eq!(
            station.set_one(MULTI, "NEW"),
            expected,
            "text in state {state}"
        );
        assert_eq!(station.set_one("5.8.1.8.4.1", 9), expected);
        assert_eq!(station.set_one("5.8.1.4.4.1", "me"), expected);
    }
}

#[test]
fn a_message_is_checked() {
    let mut station = in_state(3);
    assert_eq!(station.number("5.8.1.5.4.1"), 0);
    station.wait(2);
    assert_eq!(station.number(STATUS), 4);
    assert_eq!(
        station.number("5.8.1.5.4.1"),
        i64::from(message_crc("TEXT"))
    );
    assert_eq!(station.number("5.9.0"), 2);
    assert_eq!(station.number("5.5.0"), 1);

    let mut station = in_state(5);
    assert_eq!(station.number("5.9.0"), 5);
    assert_eq!(station.syntax(), (3, 0));
    assert_eq!(station.number("5.5.0"), 0);
    // A good one takes the error away.
    assert_eq!(station.set_one(STATUS, 6), 0);
    assert_eq!(station.set_one(MULTI, "GOOD"), 0);
    assert_eq!(station.set_one(STATUS, 7), 0);
    station.wait(2);
    assert_eq!((station.number("5.9.0"), station.syntax()), (2, (2, 0)));
}

#[test]
fn the_message_of_4_2_1() {
    let mut station = Station::new(VMS, Colours::Classic);
    let multi = "[jp3]TEST [fl]Flashing[/fl]";
    assert_eq!(station.define(4, 1, multi, 1), 4);
    assert_eq!(station.number("5.8.1.5.4.1"), 0x95F9);
    let code = [1, 0x0B, 0x37, 4, 0, 1, 0x95, 0xF9, 0x67, 8, 9, 0x0A];
    assert_eq!(station.set_one("6.3.0", &code[..]), 0);
    assert_eq!(station.number("6.4.0"), 267);
    assert_eq!(station.get("6.6.0"), Data::Other(0x40, vec![103, 8, 9, 10]));
    assert_eq!(station.lines(), ["TEST Flashing"]);
}

#[test]
fn the_status_does_not_mix_with_the_rest_of_its_row() {
    let mut station = in_state(2);
    let mixed = [(MULTI, "NEW".into()), (STATUS, 7.into())];
    assert_eq!(station.set(&mixed), (GEN_ERR, 2));
    assert_eq!(station.text(MULTI), b"");
    // With that of another row it does.
    assert_eq!(station.set_one("5.8.1.9.4.2", 6), 0);
    let two = [("5.8.1.3.4.2", "NEW".into()), (STATUS, 7.into())];
    assert_eq!(station.set(&two), (0, 0));
    // Reading everything together is fine.
    assert_eq!(station.try_get(&[MULTI, STATUS]).status, 0);
}

#[test]
fn values_that_a_message_cannot_have() {
    let mut station = in_state(2);
    assert_eq!(station.number("4.16.0"), 1_000);
    assert_eq!(station.set_one(MULTI, &*"x".repeat(1_000)), 0);
    assert_eq!(station.set_one(MULTI, &*"x".repeat(1_001)), BAD_VALUE);
    assert_eq!(station.set_one(MULTI, "a\0b"), BAD_VALUE);
    for priority in [0, 256, -1] {
        assert_eq!(station.set_one("5.8.1.8.4.1", priority), BAD_VALUE);
    }
    assert_eq!(station.set_one("5.8.1.4.4.1", &*"x".repeat(128)), BAD_VALUE);
    // It has neither beacons nor pixel service.
    assert_eq!(station.set_one("5.8.1.6.4.1", 0), NO_SUCH_NAME);
}

#[test]
fn rows_that_nobody_can_write() {
    let mut station = Station::new(VMS, Colours::Classic);
    for row in ["2.1", "5.1", "6.1", "7.1", "7.255"] {
        assert_eq!(station.number(&format!("5.8.1.9.{row}")), 4, "{row}");
        for request in 6..9 {
            assert_eq!(
                station.set_one(&format!("5.8.1.9.{row}"), request),
                BAD_VALUE
            );
        }
        assert_eq!(station.set_one(&format!("5.8.1.3.{row}"), "x"), GEN_ERR);
    }
    assert_eq!(station.number("5.8.1.8.7.255"), 255);
    assert_eq!(station.number("5.8.1.5.7.255"), 0);
    assert_eq!(station.set_one("5.8.1.8.7.255", 1), GEN_ERR);
    // The priority of the schedule is the exception.
    assert_eq!(station.set_one("5.8.1.8.6.1", 77), 0);
    assert_eq!(station.number("5.8.1.8.6.1"), 77);
    assert_eq!(station.text("5.8.1.3.2.1"), b"TEST");
    assert_eq!(station.activate(5, 255, (2, 1), message_crc("TEST")), 0);
    assert_eq!(station.lines(), ["TEST"]);
}

#[test]
fn clearing_a_memory() {
    let mut station = Station::new(VMS, Colours::Classic);
    station.define(3, 1, "STAYS", 1);
    station.define(4, 1, "GOES", 1);
    station.activate(5, 255, (4, 1), message_crc("GOES"));
    assert_eq!(station.set_one("6.16.0", 4), 0);
    assert_eq!(station.number("6.16.0"), 2);
    assert_eq!(
        (station.number(STATUS), station.number("5.8.1.9.3.1")),
        (1, 4)
    );
    // The sign has a copy.
    assert_eq!(station.lines(), ["GOES"]);
    assert_eq!(station.text("5.8.1.3.5.1"), b"GOES");
    assert_eq!(station.set_one("6.16.0", 3), 0);
    assert_eq!(station.number("5.2.0"), 0);
    assert_eq!(station.set_one("6.16.0", 1), BAD_VALUE);
}
