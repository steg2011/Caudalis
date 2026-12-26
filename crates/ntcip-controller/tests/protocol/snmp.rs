use caudalis_ntcip_controller::Colours;

use crate::station::*;

fn station() -> Station {
    Station::new(VMS, Colours::Classic)
}

#[test]
fn a_request_octet_by_octet() {
    // GET dmsControlMode.0, and the answer 4: central.
    let mut asked = vec![0x30, 0x2A, 2, 1, 0, 4, 6];
    asked.extend(b"public");
    asked.extend([
        0xA0, 0x1D, 2, 1, 9, 2, 1, 0, 2, 1, 0, 0x30, 0x12, 0x30, 0x10,
    ]);
    asked.extend([
        6, 0x0C, 0x2B, 6, 1, 4, 1, 0x89, 0x36, 4, 2, 3, 6, 1, 0, 5, 0,
    ]);
    // Lengths: the name has 13 octets.
    asked[1] = (asked.len() - 2) as u8;
    let name = asked.iter().position(|octet| *octet == 0x0C).unwrap();
    asked[name] = 13;
    asked[name - 2] = 17;
    asked[name - 4] = 19;
    asked[14] = (asked.len() - 15) as u8;

    let mut station = station();
    let answer = station.controller.receive(station.now(), &asked).unwrap();
    let mut expected = asked.clone();
    expected[13] = 0xA2;
    expected.truncate(expected.len() - 2);
    expected.extend([2, 1, 4]);
    for place in [1, 14, name - 2, name - 4] {
        expected[place] += 1;
    }
    assert_eq!(answer, expected);
}

#[test]
fn what_gets_no_answer() {
    let mut station = station();
    let good = message("public", 0xA0, 1, &[("6.1.0".into(), Data::Null)]);
    let now = station.now();
    let mut ask = |bytes: &[u8]| station.controller.receive(now, bytes).is_some();
    assert!(ask(&good));
    assert!(!ask(&[]));
    assert!(!ask(b"hello"));
    for length in 0..good.len() {
        assert!(!ask(&good[..length]), "{length} octets");
    }
    assert!(!ask(&[&good[..], &[0]].concat()));
    // Version 2.
    let mut second = good.clone();
    second[4] = 1;
    assert!(!ask(&second));
    for community in ["", "Public", "public ", "publi"] {
        let bindings = [("6.1.0".into(), Data::Null)];
        assert!(!ask(&message(community, 0xA0, 1, &bindings)));
    }
    // An answer, a trap, and the requests of version 2.
    for pdu in [0xA2, 0xA4, 0xA5, 0xA6, 0xA7] {
        assert!(!ask(&message("public", pdu, 1, &[])));
    }
    // An integer with an octet too many, and a type that there is not.
    for data in [Data::Other(2, vec![0, 1]), Data::Other(0x46, vec![1])] {
        assert!(!ask(&message("public", 0xA3, 1, &[("6.1.0".into(), data)])));
    }
}

#[test]
fn errors_name_the_first_wrong_variable() {
    let mut station = station();
    let reply = station.try_get(&["6.1.0", "6.21.0", "99.0"]);
    assert_eq!((reply.status, reply.index), (NO_SUCH_NAME, 2));
    assert_eq!(reply.bindings[0], ("6.1.0".into(), Data::Null));
    // No instance, a wrong one, a row that does not exist, and nothing of dms.
    for name in [
        "6.1",
        "6.1.1",
        "6.1.0.0",
        "5.8.1.9.3.4",
        "5.8.1.9.1.1",
        "10.6.1.1.6",
        "",
    ] {
        assert_eq!(station.try_get(&[name]).status, NO_SUCH_NAME, "{name}");
    }
    // An object that cannot be set does not exist for a SET (RFC 1157, 4.1.5).
    assert_eq!(station.set_one("6.17.0", 2), NO_SUCH_NAME);
    let wrong_type = [("4.5.0", 1.into()), ("4.4.0", "5".into())];
    assert_eq!(station.set(&wrong_type), (BAD_VALUE, 2));
    assert_eq!(station.set(&[]), (0, 0));
}

#[test]
fn a_set_does_all_or_nothing() {
    let mut station = station();
    assert_eq!(
        station.set(&[("4.8.0", 7.into()), ("4.9.0", 8.into())]),
        (0, 0)
    );
    let refused = [("4.8.0", 9.into()), ("4.9.0", 256.into())];
    assert_eq!(station.set(&refused), (BAD_VALUE, 2));
    assert_eq!((station.number("4.8.0"), station.number("4.9.0")), (7, 8));
    let twice = [("4.8.0", 9.into()), ("4.8.0", 9.into())];
    assert_eq!(station.set(&twice), (GEN_ERR, 2));
}

#[test]
fn an_answer_that_would_be_too_long() {
    let mut station = station();
    let blocks: Vec<_> = (1..=3).map(|block| format!("10.7.1.3.1.{block}")).collect();
    let names: Vec<_> = blocks.iter().map(|name| &**name).collect();
    assert_eq!(station.try_get(&names[..2]).status, 0);
    let reply = station.try_get(&names);
    assert_eq!(
        (reply.status, reply.index, reply.bindings.len()),
        (TOO_BIG, 0, 3)
    );
    // A request that is itself longer than any answer.
    let long = Data::Text(vec![b'x'; 1_500]);
    let reply = station.send(0xA3, &[("5.8.1.3.4.1".into(), long)]);
    assert_eq!(
        (reply.status, reply.index, reply.bindings.len()),
        (TOO_BIG, 0, 0)
    );
}

fn parts(name: &str) -> Vec<u32> {
    let parts = name.split('.').filter(|part| !part.is_empty());
    parts.map(|part| part.parse().unwrap()).collect()
}

#[test]
fn a_walk_meets_every_object_in_order() {
    for (model, colours) in [
        (VMS, Colours::Classic),
        (LUMS, Colours::Full),
        (LUMS, Colours::One),
    ] {
        let mut station = Station::new(model, colours);
        let mut name = String::new();
        let mut names = Vec::new();
        loop {
            let reply = station.send(0xA1, &[(name.clone(), Data::Null)]);
            if reply.status != 0 {
                assert_eq!((reply.status, reply.index), (NO_SUCH_NAME, 1));
                assert_eq!(reply.bindings, [(name, Data::Null)]);
                break;
            }
            let (next, data) = reply.bindings.into_iter().next().unwrap();
            assert!(parts(&next) > parts(&name), "{next} after {name}");
            assert_eq!(station.get(&next), data, "{next}");
            names.push(next.clone());
            name = next;
        }
        // The messages: 1 permanent, 3 changeable, 4 volatile, the current one, that of the
        // schedule and 255 blank ones.
        let count = |begin: &str| names.iter().filter(|name| name.starts_with(begin)).count();
        assert_eq!(count("5.8.1.9."), 1 + 3 + 4 + 1 + 1 + 255);
        assert_eq!(count("3.4.1.3.1."), 95);
        assert_eq!(count("10.6.1.10."), 5);
        assert_eq!(count("6."), 22);
        assert_eq!(names.last().unwrap().split('.').next(), Some("10"));
    }
}

#[test]
fn a_walk_begins_anywhere() {
    let mut station = station();
    for (from, to) in [
        ("6.1", "6.1.0"),
        ("6.1.0", "6.2.0"),
        ("6.1.7.7", "6.2.0"),
        ("5.8.1.9", "5.8.1.9.2.1"),
        ("5.8.1.9.3", "5.8.1.9.3.1"),
        ("5.8.1.9.3.0.5", "5.8.1.9.3.1"),
        ("5.8.1.9.3.3", "5.8.1.9.4.1"),
        ("5.8.1.9.7.255", "5.9.0"),
        ("5.8.1.9.4294967295.4294967295", "5.9.0"),
        // The columns for beacons and pixel service are missing.
        ("5.8.1.5.7.255", "5.8.1.8.2.1"),
        ("7", "9.7.1.0"),
    ] {
        let reply = station.send(0xA1, &[(from.into(), Data::Null)]);
        assert_eq!(reply.bindings[0].0, to, "after {from}");
    }
}

#[test]
fn what_a_sign_says_about_itself() {
    let mut station = station();
    // 3 lines of 7 pixels with 2 between them, and 18 characters of 5 with 1 between them.
    assert_eq!(
        (station.number("2.3.0"), station.number("2.4.0")),
        (25, 107)
    );
    assert_eq!((station.number("2.1.0"), station.number("2.2.0")), (0, 0));
    assert_eq!(station.number("4.11.0"), 3);
    assert_eq!(station.text("2.7.0"), [0; 6]);
    assert_eq!(station.text("4.14.0"), [0xFF, 0x3C, 0, 0x38]);
    assert_eq!(station.number("5.3.0"), 3);
    assert_eq!(station.number("5.6.0"), 4);
    let mut other = Station::new(LUMS, Colours::Full);
    assert_eq!(other.number("4.11.0"), 4);
    assert_eq!(other.text("4.13.0"), [255; 3]);
    assert_eq!(other.number("10.3.0") % other.number("10.5.0"), 0);
    let mut last = Station::new(LUMS, Colours::One);
    assert_eq!(last.number("4.11.0"), 1);
    assert_eq!(last.text("2.7.0"), [255, 255, 255, 0, 0, 0]);
}

#[test]
fn the_identifier_of_the_font_follows_from_its_characters() {
    let mut station = station();
    let mut stream: Vec<u8> = [2, 4, 5, 6]
        .iter()
        .map(|column| station.number(&format!("3.2.1.{column}.1")) as u8)
        .collect();
    stream.extend([1, 95]);
    for character in 32..127_u8 {
        let width = station.number(&format!("3.4.1.2.1.{character}")) as u8;
        let bitmap = station.text(&format!("3.4.1.3.1.{character}"));
        stream.extend([0, character, width, bitmap.len() as u8]);
        stream.extend(bitmap);
    }
    assert_eq!(station.number("3.2.1.7.1"), i64::from(crc(&stream)));
    assert_eq!(station.set_one("3.2.1.8.1", 7), BAD_VALUE);
    assert_eq!(station.set_one("3.2.1.3.1", "x"), GEN_ERR);
}
