use std::time::Duration;

use caudalis_ntcip_controller::{Colours, ControllerConfig, Model};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use crate::station::*;

/// Whatever can be asked for in these tests, but for what the last attempt leaves behind.
const LOOK: [&str; 52] = [
    "4.1.0",
    "4.2.0",
    "4.3.0",
    "4.4.0",
    "4.5.0",
    "4.6.0",
    "4.7.0",
    "4.8.0",
    "4.9.0",
    "4.13.0",
    "5.2.0",
    "5.4.0",
    "5.5.0",
    "5.7.0",
    "5.9.0",
    "5.8.1.3.3.1",
    "5.8.1.4.3.1",
    "5.8.1.5.3.1",
    "5.8.1.8.3.1",
    "5.8.1.9.3.1",
    "5.8.1.3.4.1",
    "5.8.1.5.4.1",
    "5.8.1.8.4.1",
    "5.8.1.9.4.1",
    "5.8.1.3.5.1",
    "5.8.1.8.5.1",
    "5.8.1.8.6.1",
    "6.1.0",
    "6.2.0",
    "6.3.0",
    "6.4.0",
    "6.5.0",
    "6.6.0",
    "6.7.0",
    "6.8.0",
    "6.10.0",
    "6.12.0",
    "6.13.0",
    "6.15.0",
    "10.2.0",
    "10.4.0",
    "10.6.1.2.1",
    "10.6.1.3.1",
    "10.6.1.4.1",
    "10.6.1.5.1",
    "10.6.1.6.1",
    "10.6.1.7.1",
    "10.6.1.8.1",
    "10.6.1.9.1",
    "10.6.1.10.1",
    "10.6.1.10.2",
    "10.7.1.3.1.1",
];

fn multi() -> impl Strategy<Value = String> {
    let piece = select(vec![
        "A",
        "WORDS",
        "[nl]",
        "[nl3]",
        "[np]",
        "[fl]",
        "[flo0t3]",
        "[/fl]",
        "[g1]",
        "[g2,3,3]",
        "[jl2]",
        "[jl4]",
        "[jp2]",
        "[jp4]",
        "[pb1]",
        "[cb]",
        "[cf1]",
        "[cf1,2,3]",
        "[pt5o5]",
        "[tr1,1,0,0]",
        "[tr9,2,30,9]",
        "[cr2,2,3,3,1]",
        "[sc9]",
        "[/sc]",
        "[[",
        "]",
        "[",
        "[fo1]",
        "[hc41]",
        "é",
        "[mv",
        "0,",
    ]);
    vec(piece, 0..8).prop_map(|pieces| pieces.concat())
}

/// Messages, by their row and text, that a code in a request may mean.
fn reference() -> impl Strategy<Value = ((u8, u16), u16)> {
    prop_oneof![
        (3..5_u8, 1..3_u16, multi())
            .prop_map(|(kind, row, text)| ((kind, row), message_crc(&text))),
        (5..8_u8, 1..3_u16).prop_map(|place| (place, 0)),
        any::<((u8, u16), u16)>(),
    ]
}

fn variable() -> impl Strategy<Value = (Name, Data)> {
    let number = select(vec![
        "4.1.0",
        "4.2.0",
        "4.3.0",
        "4.4.0",
        "4.5.0",
        "4.6.0",
        "4.7.0",
        "4.8.0",
        "4.9.0",
        "4.10.0",
        "5.8.1.8.3.1",
        "5.8.1.8.4.1",
        "5.8.1.8.6.1",
        "6.1.0",
        "6.2.0",
        "6.4.0",
        "6.10.0",
        "6.13.0",
        "6.16.0",
        "10.6.1.2.1",
        "10.6.1.4.1",
        "10.6.1.5.1",
        "10.6.1.6.1",
        "10.6.1.8.1",
        "6.17.0",
    ]);
    let status = select(vec![
        "5.8.1.9.3.1",
        "5.8.1.9.4.1",
        "10.6.1.10.1",
        "10.6.1.10.2",
    ]);
    let text = select(vec![
        "4.12.0",
        "4.13.0",
        "5.8.1.4.3.1",
        "10.6.1.3.1",
        "10.6.1.9.1",
        "10.7.1.3.1.1",
        "10.7.1.3.2.2",
    ]);
    let value = prop_oneof![4 => 0..10_i64, 1 => any::<i64>()];
    prop_oneof![
        3 => (number, value).prop_map(|(name, value)| (name.into(), value.into())),
        8 => (status, 6..10_i64).prop_map(|(name, value)| (name.into(), value.into())),
        2 => (text, vec(any::<u8>(), 0..12)).prop_map(|(name, text)| (name.into(), Data::Text(text))),
        4 => (select(vec!["5.8.1.3.3.1", "5.8.1.3.4.1"]), multi())
            .prop_map(|(name, text)| (name.into(), (&*text).into())),
        2 => (select(vec!["6.8.0", "6.9.0", "6.11.0", "6.12.0", "6.15.0"]), reference())
            .prop_map(|(name, (place, crc))| (name.into(), id(place, crc)[..].into())),
        2 => (any::<u16>(), any::<u8>(), reference()).prop_map(|(time, priority, (place, crc))| {
            ("6.3.0".into(), code(time % 4, priority, place, crc)[..].into())
        }),
    ]
}

#[derive(Clone, Debug)]
enum Step {
    Set(Vec<(Name, Data)>),
    /// Activates a message with the checksum that it has.
    Activate(u8),
    Wait(u64),
    Local(bool),
    Show(String, u8),
    Restart,
    Break(u8, bool),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        12 => vec(variable(), 1..4).prop_map(Step::Set),
        3 => (3..5_u8).prop_map(Step::Activate),
        2 => (0..200_000_u64).prop_map(Step::Wait),
        1 => any::<bool>().prop_map(Step::Local),
        1 => (multi(), any::<u8>()).prop_map(|(text, priority)| Step::Show(text, priority)),
        1 => Just(Step::Restart),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(bit, on)| Step::Break(bit, on)),
    ]
}

fn any_config() -> impl Strategy<Value = ControllerConfig> {
    let model = prop_oneof![
        (0..4_u16, 0..9_u16).prop_map(|(lines, columns)| Model::Vms { lines, columns }),
        (0..40_u16, 0..60_u16).prop_map(|(rows, columns)| Model::Lums { rows, columns }),
    ];
    let colours = select(vec![Colours::One, Colours::Classic, Colours::Full]);
    let busy = select(vec![0, 700]).prop_map(Duration::from_millis);
    (model, colours, busy).prop_map(|(model, colours, busy)| ControllerConfig {
        busy,
        graphic_block: 40,
        ..config(model, colours)
    })
}

fn look(station: &mut Station) -> Vec<Reply> {
    LOOK.chunks(20)
        .map(|names| station.try_get(names))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn no_bytes_do_harm(garbage in vec(vec(any::<u8>(), 0..80), 0..20), at: usize, octet: u8) {
        let mut station = Station::new(VMS, Colours::Classic);
        let before = look(&mut station);
        let now = station.now();
        for bytes in &garbage {
            prop_assert!(station.controller.receive(now, bytes).is_none());
        }
        prop_assert_eq!(look(&mut station), before);
        // One octet of a good request is wrong.
        let bindings = [("6.1.0".into(), Data::Null), ("5.8.1.3.4.1".into(), "TEXT".into())];
        for pdu in [0xA0, 0xA1, 0xA3] {
            let mut bytes = message("public", pdu, 1, &bindings);
            let at = at % bytes.len();
            bytes[at] = octet;
            let _ = station.controller.receive(now, &bytes);
        }
    }

    #[test]
    fn no_requests_do_harm(config in any_config(), steps in vec(step(), 1..40)) {
        let mut station = Station::with(config);
        for step in steps {
            match step {
                Step::Set(bindings) => {
                    let before = (look(&mut station), station.face());
                    let reply = station.send(0xA3, &bindings);
                    prop_assert_eq!(&reply.bindings, &bindings);
                    prop_assert!([0, 2, 3, 5].contains(&reply.status));
                    if reply.status != 0 {
                        prop_assert!((1..=bindings.len() as i64).contains(&reply.index));
                        prop_assert_eq!((look(&mut station), station.face()), before);
                    }
                }
                Step::Activate(kind) => {
                    let crc = station.number(&format!("5.8.1.5.{kind}.1")) as u16;
                    station.activate(3, 255, (kind, 1), crc);
                }
                Step::Wait(millis) => station.millis += millis,
                Step::Local(local) => station.controller.set_local(local),
                Step::Show(text, priority) => {
                    let _ = station.controller.show_locally(&text, priority, station.now());
                }
                Step::Restart => station.controller.restart(station.now()),
                Step::Break(bit, on) => station.controller.set_error(bit, on),
            }
            // Whatever is on the sign, it can say so.
            prop_assert!(look(&mut station).iter().all(|reply| reply.status == 0));
            let face = station.face();
            prop_assert_eq!(face.pixels.len(), usize::from(face.rows) * usize::from(face.columns));
            prop_assert!(face.pixels.iter().all(|pixel| *pixel < 10));
        }
    }
}
