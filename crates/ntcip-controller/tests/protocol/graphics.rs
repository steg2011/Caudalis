use std::time::Duration;

use caudalis_ntcip_controller::{Colours, ControllerConfig};

use crate::station::*;

const STATUS: &str = "10.6.1.10.1";
const HEIGHT: &str = "10.6.1.4.1";

fn cell(column: u8, row: u8) -> String {
    format!("10.6.1.{column}.{row}")
}

struct Picture<'a> {
    number: i64,
    size: (i64, i64),
    kind: i64,
    transparent: Option<&'a [u8]>,
    bitmap: &'a [u8],
}

impl Picture<'_> {
    /// What 5.12.6.7 says about the identifier.
    fn id(&self) -> u16 {
        let mut stream = vec![
            self.number as u8,
            0,
            self.size.0 as u8,
            0,
            self.size.1 as u8,
        ];
        stream.extend([self.kind as u8, self.transparent.is_some().into()]);
        let mut colour = self.transparent.unwrap_or(&[0]).to_vec();
        colour.resize(3, 0);
        stream.extend(colour);
        stream.extend(self.bitmap);
        crc(&stream)
    }

    fn store(&self, station: &mut Station, row: u8) {
        assert_eq!(station.set_one(&cell(10, row), 7), 0);
        let (number, height, width, kind) =
            (cell(2, row), cell(4, row), cell(5, row), cell(6, row));
        let shape = [
            (&*number, self.number.into()),
            (&*height, self.size.0.into()),
            (&*width, self.size.1.into()),
            (&*kind, self.kind.into()),
        ];
        assert_eq!(station.set(&shape), (0, 0));
        if let Some(colour) = self.transparent {
            assert_eq!(station.set_one(&cell(9, row), colour), 0);
            assert_eq!(station.set_one(&cell(8, row), 1), 0);
        }
        for (block, data) in (1..).zip(self.bitmap.chunks(500)) {
            assert_eq!(station.set_one(&format!("10.7.1.3.{row}.{block}"), data), 0);
        }
        assert_eq!(station.set_one(&cell(10, row), 8), 0);
    }
}

const CROSS: [u8; 8] = [0x84, 0x92, 0x63, 0x08, 0xC2, 0x48, 0xA1, 0x70];

fn cross(number: i64) -> Picture<'static> {
    Picture {
        number,
        size: (6, 10),
        kind: 1,
        transparent: None,
        bitmap: &CROSS,
    }
}

#[test]
fn the_examples_of_5_12_6_7() {
    let mut station = Station::new(LUMS, Colours::Classic);
    let letter = [1, 1, 1, 1, 7, 7, 1, 7, 7, 1, 7, 7, 1, 1, 1, 1];
    let third = Picture {
        number: 5,
        size: (4, 4),
        kind: 3,
        transparent: Some(&[7]),
        bitmap: &letter,
    };
    third.store(&mut station, 2);
    assert_eq!(station.number(&cell(7, 2)), 0x8FE0);

    let mut station = Station::new(LUMS, Colours::Full);
    let square = [255, 255, 255, 255, 0, 255, 0, 255, 0, 255, 0, 255];
    let fourth = Picture {
        number: 7,
        size: (2, 2),
        kind: 4,
        transparent: Some(&[0, 255, 0]),
        bitmap: &square,
    };
    fourth.store(&mut station, 1);
    assert_eq!(station.number(&cell(7, 1)), 0x078D);
    // Blue comes first in the bitmap: white, magenta, and two greens that are transparent.
    assert_eq!(station.show("[g7,2,2]"), 0);
    let pixels = station.face().pixels;
    let at = |row: usize, column: usize| pixels[row * 48 + column];
    assert_eq!([at(1, 1), at(1, 2), at(2, 1), at(2, 2)], [7, 6, 0, 6]);
}

fn slow() -> Station {
    Station::with(ControllerConfig {
        busy: Duration::from_secs(2),
        ..config(LUMS, Colours::Classic)
    })
}

fn in_state(state: i64) -> Station {
    let mut station = slow();
    match state {
        1 => {}
        2 => assert_eq!(station.set_one(STATUS, 7), 0),
        _ => cross(1).store(&mut station, 1),
    }
    if state > 3 {
        station.wait(2);
    }
    if state == 5 {
        assert_eq!(station.set_one("5.8.1.9.4.1", 6), 0);
        assert_eq!(station.set_one("5.8.1.3.4.1", "[g1]"), 0);
        assert_eq!(station.set_one("5.8.1.9.4.1", 7), 0);
        station.wait(2);
        assert_eq!(station.activate(9, 9, (4, 1), message_crc("[g1]")), 0);
    }
    station
}

#[test]
fn the_state_machine() {
    // For each state, what becomes of modifyReq, readyForUseReq and notUsedReq. 0 is badValue.
    for (state, after) in [
        (1, [2, 0, 1]),
        (2, [2, 3, 1]),
        (3, [0, 0, 1]),
        (4, [2, 4, 1]),
        (5, [0, 0, 0]),
    ] {
        for (request, after) in (7..).zip(after) {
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
        let mut station = in_state(state);
        for value in [0, 1, 2, 3, 4, 5, 6, 10] {
            assert_eq!(station.set_one(STATUS, value), BAD_VALUE);
        }
        let expected = if state == 2 { 0 } else { GEN_ERR };
        assert_eq!(
            station.set_one(HEIGHT, 3),
            expected,
            "height in state {state}"
        );
        assert_eq!(station.set_one("10.6.1.3.1", "name"), expected);
        assert_eq!(station.set_one("10.7.1.3.1.1", "x"), expected);
        // The state counts before the value (C.3.3.8).
        let expected = if state == 2 { BAD_VALUE } else { GEN_ERR };
        assert_eq!(station.set_one(HEIGHT, 0), expected);
    }
}

#[test]
fn the_status_does_not_mix_with_its_graphic() {
    let mut station = in_state(2);
    for other in ["10.6.1.3.1", "10.7.1.3.1.2"] {
        assert_eq!(
            station.set(&[(STATUS, 8.into()), (other, "x".into())]),
            (GEN_ERR, 1)
        );
    }
    let mode = [("6.1.0", 5.into()), (HEIGHT, 1.into())];
    assert_eq!(station.set(&mode), (GEN_ERR, 1));
}

#[test]
fn values_that_a_graphic_cannot_have() {
    let mut station = in_state(2);
    for (object, value) in [
        (HEIGHT, 49),
        ("10.6.1.5.1", 49),
        ("10.6.1.5.1", 0),
        ("10.6.1.6.1", 2),
        ("10.6.1.6.1", 4),
        ("10.6.1.2.1", 0),
        ("10.6.1.2.1", 256),
        ("10.6.1.8.1", 2),
    ] {
        assert_eq!(
            station.set_one(object, value),
            BAD_VALUE,
            "{object} {value}"
        );
    }
    assert_eq!(station.set_one("10.6.1.9.1", &[1, 2][..]), BAD_VALUE);
    assert_eq!(station.set_one("10.7.1.3.1.1", &[0; 501][..]), BAD_VALUE);
    // A number that another graphic has.
    assert_eq!(station.set_one(&cell(10, 2), 7), 0);
    assert_eq!(station.set_one(&cell(2, 2), 1), BAD_VALUE);
}

#[test]
fn another_shape_empties_the_bitmap() {
    let mut station = in_state(4);
    let block = "10.7.1.3.1.1";
    assert_eq!(station.text(block)[..8], CROSS);
    assert_eq!(station.text(block).len(), 500);
    assert_eq!(station.set_one(STATUS, 7), 0);
    assert_eq!(station.set_one(HEIGHT, 6), 0);
    assert_eq!(station.text(block)[..8], CROSS);
    // One that comes in the same request stays, wherever it is.
    assert_eq!(
        station.set(&[(block, "new".into()), (HEIGHT, 7.into())]),
        (0, 0)
    );
    assert_eq!(station.text(block)[..4], *b"new\0");
    assert_eq!(station.set_one(HEIGHT, 8), 0);
    assert_eq!(station.text(block), [0; 500]);
}

#[test]
fn a_graphic_is_in_use_until_another_message_comes() {
    let mut station = Station::new(LUMS, Colours::Classic);
    let before = station.get("10.4.0");
    cross(1).store(&mut station, 1);
    cross(9).store(&mut station, 3);
    assert_ne!(station.get("10.4.0"), before);
    assert_eq!(station.number("10.2.0"), 2);
    assert_eq!(station.show(&format!("[g9,1,1,{:04x}]", cross(9).id())), 0);
    assert_eq!(
        (station.number(STATUS), station.number(&cell(10, 3))),
        (4, 5)
    );
    // It stays in use when its message is deleted: the sign has a copy.
    assert_eq!(station.set_one("5.8.1.9.4.1", 8), 0);
    assert_eq!(station.number(&cell(10, 3)), 5);
    assert_eq!(station.activate(9, 255, (7, 1), 0), 0);
    assert_eq!(station.number(&cell(10, 3)), 4);
    assert!(station.face().blank());
}

#[test]
fn a_message_needs_its_graphics() {
    let mut station = Station::new(LUMS, Colours::Classic);
    assert_eq!(station.define(4, 1, "A[g1]", 1), 5);
    assert_eq!(station.syntax(), (15, 1));
    cross(1).store(&mut station, 1);
    assert_eq!(station.define(4, 1, "A[g1,1,1,0000]", 1), 5);
    assert_eq!(station.syntax(), (14, 1));
    // From column 39 a picture of 10 columns ends at the edge.
    assert_eq!(station.define(4, 1, "[g1,40,1]", 1), 5);
    assert_eq!(station.syntax(), (4, 0));
    assert_eq!(station.define(4, 1, "[g1,39,43]", 1), 4);
    // It is looked at again when the message is activated.
    assert_eq!(station.set_one(STATUS, 7), 0);
    let crc = message_crc("[g1,39,43]");
    assert_eq!(station.activate(9, 9, (4, 1), crc), GEN_ERR);
    assert_eq!((station.number("6.17.0"), station.syntax()), (8, (15, 0)));
    assert_eq!(station.set_one(STATUS, 8), 0);
}

#[test]
fn a_picture_in_colours_as_large_as_the_sign() {
    let mut station = Station::new(LUMS, Colours::Classic);
    let bitmap: Vec<u8> = (0..48 * 48).map(|pixel| (pixel % 10) as u8).collect();
    let picture = Picture {
        number: 200,
        size: (48, 48),
        kind: 3,
        transparent: None,
        bitmap: &bitmap,
    };
    picture.store(&mut station, 5);
    assert_eq!(station.number(&cell(7, 5)), i64::from(picture.id()));
    assert_eq!(station.show("[g200]"), 0);
    assert_eq!(station.face().pixels, bitmap);
}

#[test]
fn the_bits_of_a_picture_take_the_colours_of_the_message() {
    let mut station = Station::new(LUMS, Colours::Classic);
    cross(1).store(&mut station, 1);
    assert_eq!(station.show("[pb5][cf1][g1]"), 0);
    // The first row of the cross is 10000100 10.
    assert_eq!(
        station.face().pixels[..11],
        [1, 5, 5, 5, 5, 1, 5, 5, 1, 5, 5]
    );
}
