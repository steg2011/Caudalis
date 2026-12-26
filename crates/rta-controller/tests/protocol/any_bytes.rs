use std::time::Duration;

use caudalis_proto::{Now, Timestamp, Uptime};
use caudalis_rta_controller::{Controller, ControllerConfig, Model};
use proptest::prelude::*;

use crate::master::*;

fn model() -> impl Strategy<Value = Model> {
    (0..3, any::<u8>(), any::<u8>()).prop_map(|(kind, rows, columns)| match kind {
        0 => Model::Vms {
            lines: rows,
            columns,
        },
        1 => Model::Lums { rows, columns },
        _ => Model::Vss { rows, columns },
    })
}

fn code() -> impl Strategy<Value = u8> {
    prop_oneof![9 => 0x07..=0x2B_u8, 1 => any::<u8>()]
}

/// Messages that are nearly right: small numbers, and mostly a good CRC.
fn message() -> impl Strategy<Value = Vec<u8>> {
    let small = prop_oneof![8 => 0..4_u8, 1 => any::<u8>()];
    let body = (code(), prop::collection::vec(small, 0..14));
    let any_body = body
        .prop_map(|(code, rest)| [vec![code], rest].concat())
        .boxed();
    let frame = (1..4_u8, 0..17_u8, prop::collection::vec(any::<u8>(), 3)).prop_map(
        |(id, devices, bits)| {
            graphics(
                id,
                (3, 6),
                0,
                devices & 0x18,
                &[bits[0], bits[1], bits[2] & 3],
            )
        },
    );
    let text = (1..4_u8, "[ -~]{1,18}").prop_map(|(id, text)| {
        let count = u8::try_from(text.len()).unwrap();
        sealed(&[&[0x0A, id, 1, 0, 0, 0, count], text.as_bytes()].concat())
    });
    prop_oneof![
        3 => any_body.clone(),
        1 => any_body.prop_map(|body| sealed(&body)),
        1 => frame,
        1 => text,
    ]
}

proptest! {
    /// Whatever comes over the line, and whatever the clocks say.
    #[test]
    fn no_bytes_make_it_panic(
        signs in prop::collection::vec(model(), 0..4),
        timeout in any::<u32>(),
        pieces in prop::collection::vec((
            any::<u64>(),
            any::<u64>(),
            prop::collection::vec(prop_oneof![Just(1_u8), Just(2), Just(3), Just(0x15), b'0'..=b'F', any::<u8>()], 0..60),
        ), 0..8),
    ) {
        let config = ControllerConfig {
            address: ADDRESS,
            broadcast: Some(BROADCAST),
            seed_offset: 1,
            password_offset: 2,
            signs,
            session_timeout: Duration::from_millis(timeout.into()),
        };
        let mut controller = Controller::new(config, 1);
        for (wall, uptime, bytes) in pieces {
            let now = Now {
                wall: Timestamp::from_millis(wall),
                uptime: Uptime::from_millis(uptime),
            };
            controller.receive(now, &bytes);
            controller.set_fault(bytes.first().copied().unwrap_or(0), 1, now);
            controller.receive(now, &data(0, 0, ADDRESS, &[0x05]));
            for sign in 0..5 {
                controller.face(sign, now);
            }
        }
    }

    /// Whatever a master with a session says. Its packets are right, so each has an answer, and
    /// a refusal changes nothing that is stored.
    #[test]
    fn no_message_makes_it_panic(
        sign in prop_oneof![Just(VMS), Just(VSS), model()],
        messages in prop::collection::vec((message(), 0..3_000_u64), 1..60),
    ) {
        let mut master = Master::new(&[sign, VSS, VMS]);
        for (message, pause) in messages {
            master.wait(pause);
            if matches!(message.first(), Some(2 | 7)) {
                continue;
            }
            let before = master.ask(&[0x05]);
            let reply = master.ask(&message);
            let after = master.ask(&[0x05]);
            if reply[0] == 0 {
                prop_assert_eq!(&before[10..12], &after[10..12]);
                prop_assert_eq!(after[2], reply[2]);
            } else if !matches!(message[0], 0x05 | 0x1B) {
                // Those two leave the last error as it is (3.6.3.7).
                prop_assert_eq!(after[2], 0);
            }
            for sign in 1..=3 {
                let face = master.controller.face(sign, master.now).unwrap();
                let status = &after[14 + 9 * (usize::from(sign) - 1)..];
                prop_assert!(face.blank() || status[3] != 0, "lit without a frame");
            }
        }
    }
}
