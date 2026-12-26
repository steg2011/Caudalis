use crate::master::*;

/// Every code that is not a command for a sign controller, and those that nobody knows.
#[test]
fn codes_that_are_not_for_signs() {
    let mut master = Master::new(&[LUMS]);
    let replies = [0x00, 0x01, 0x03, 0x06, 0x13, 0x19, 0x1C, 0x22];
    let others = (0x40..=0x48).chain(0x80..=0x87).chain(0xC0..=0xDF);
    for code in replies.into_iter().chain(others).chain(0xF0..=0xFF) {
        master.refused(&[code, 1], 8);
    }
    for code in (0x1E..=0x20)
        .chain(0x23..=0x2A)
        .chain(0x2C..=0x3F)
        .chain(0x49..=0x7F)
        .chain(0x88..=0xBF)
        .chain(0xE0..=0xEF)
    {
        master.refused(&[code], 7);
    }
    // A text sign has no graphics.
    let mut master = Master::new(&[VMS]);
    for code in [0x0B, 0x1D] {
        master.refused(&[code], 8);
    }
}

#[test]
fn every_command_has_its_length() {
    let mut master = Master::new(&[LUMS]);
    let text = sealed(&[0x0A, 1, 1, 0, 0, 0, 0]);
    let bits = graphics(1, (4, 3), 0, 0, &[1, 2]);
    let fine = high(1, (4, 3), 0, 0, &[1, 2]);
    for right in [
        &[0x08, 1, 0][..],
        &[0x09, 1, 1, 7, 0xE1, 0, 0, 0],
        &[0x0E, 1, 1],
        &[0x0F, 1, 1],
        &[0x10, 1, 1],
        &[0x11, 1, 1],
        &[0x12],
        &[0x14, 1, 1, 0, 1],
        &[0x15, 1, 1, 1],
        &[0x16, 1, 1, 1],
        &[0x17, 0, 1],
        &[0x18],
        &[0x1A],
        &[0x1B],
        &[0x21],
        &[0x2B, 1, 1, 1, 1],
    ] {
        master.refused(&[right, &[0]].concat(), 3);
        if right.len() > 1 {
            master.refused(&right[..right.len() - 1], 3);
        }
    }
    for whole in [text, bits, fine] {
        for length in 1..whole.len() {
            let refusal = master.ask(&whole[..length]);
            assert!(matches!(refusal[2], 3 | 4), "{refusal:02X?}");
            // With the right CRC it is still too short, unless less is a message as well.
            let body = &whole[..length.min(whole.len() - 3)];
            master.refused(&sealed(body), 3);
        }
        master.refused(&sealed(&[&whole[..whole.len() - 2], &[0]].concat()), 3);
    }
    // No entries at all.
    for code in [0x14, 0x15, 0x16] {
        master.refused(&[code, 0], 3);
    }
}

#[test]
fn text_frames() {
    let mut master = Master::new(&[VMS]);
    let frame = |id, font, colour, devices, text: &[u8]| {
        let count = u8::try_from(text.len()).unwrap();
        sealed(&[&[0x0A, id, 9, font, colour, devices, count], text].concat())
    };
    // Amber is the only colour, in both fonts.
    master.done(&frame(1, 0, 0, 0, b"A"));
    let stored = frame(1, 1, 9, 0b1110_0101, b"ROAD WORK AHEAD 5!");
    master.done(&stored);
    assert_eq!(master.ask(&[0x17, 0, 1]), stored);
    let mut damaged = stored.clone();
    damaged[8] ^= 1;
    master.refused(&damaged, 4);
    for (wrong, error) in [
        (frame(0, 0, 0, 0, b"A"), 2),
        (frame(1, 0, 0, 0, b"\xC1"), 5),
        (frame(1, 0, 0, 0, b"A\n"), 5),
        (frame(1, 0, 0, 0, b"1234567890123456789"), 6),
        (frame(1, 2, 0, 0, b"A"), 0x0B),
        (frame(1, 0, 1, 0, b"A"), 0x0C),
        (frame(1, 0, 10, 0, b"A"), 0x0C),
        (frame(1, 0, 0, 6, b"A"), 0x11),
        (frame(1, 0, 0, 0b11000, b"A"), 0x11),
        // It has no annulus.
        (frame(1, 0, 0, 0b10000, b"A"), 0x11),
        (frame(1, 0, 0, 0, b""), 0x17),
    ] {
        master.refused(&wrong, error);
    }
    assert_eq!(master.ask(&[0x17, 0, 1]), stored);
}

#[test]
fn graphics_frames() {
    // Four rows of three pixels, so half a byte is left over.
    let size = (4, 3);
    for make in [graphics, high] {
        let mut master = Master::new(&[LUMS]);
        let colours = [0x21, 0x43, 0x65, 0x87, 0x09, 0];
        let stored = make(1, size, 0x0D, 0b10000, &colours);
        master.done(&stored);
        assert_eq!(master.ask(&[0x17, 0, 1]), stored);
        for colour in 0..=9 {
            master.done(&make(2, size, colour, 0, &[0xFF, 0x0F]));
        }
        for (wrong, error) in [
            (make(0, size, 0, 0, &[1, 1]), 2),
            (make(1, size, 0, 0, &[0, 0x10]), 2),
            (make(1, size, 0, 0, &[0, 0, 0]), 6),
            (make(1, size, 0x0D, 0, &[0x0A, 0, 0, 0, 0, 0]), 0x0C),
            (make(1, size, 0x0A, 0, &[0, 0]), 0x0C),
            (make(1, size, 0x0F, 0, &[0, 0]), 0x0C),
            (make(1, size, 0, 0b11000, &[0, 0]), 0x11),
            // It has no lanterns.
            (make(1, size, 0, 1, &[0, 0]), 0x11),
            (make(1, (3, 4), 0, 0, &[0, 0]), 0x16),
            (make(1, size, 0, 0, &[]), 0x17),
            (make(1, size, 0, 0, &[0]), 0x17),
            (make(1, size, 0x0D, 0, &[0, 0]), 0x17),
        ] {
            master.refused(&wrong, error);
        }
        let mut master = Master::new(&[VSS]);
        master.done(&make(1, (3, 6), 0, 0b01000, &[1, 2, 3]));
        master.done(&make(1, (3, 6), 7, 0, &[1, 2, 3]));
        master.refused(&make(1, (3, 6), 1, 0, &[1, 2, 3]), 0x0C);
        master.refused(&make(1, (3, 6), 0x0D, 0, &[0; 9]), 0x1F);
    }
    // Colours of 24 bits exist only in high resolution.
    let mut master = Master::new(&[LUMS]);
    master.refused(&graphics(1, size, 0x0E, 0, &[0; 36]), 0x0C);
    master.refused(&high(1, size, 0x0E, 0, &[0; 36]), 0x1F);
}

#[test]
fn messages() {
    let mut master = Master::new(&[VMS, LUMS]);
    master.text(1, "ONE");
    master.done(&graphics(2, (4, 3), 0, 0, &[1, 0]));
    master.done(&graphics(3, (4, 3), 1, 0, &[2, 0]));
    let stored = [0x0C, 1, 5, 10, 1, 30, 0, 0, 0, 0];
    master.done(&stored);
    assert_eq!(master.ask(&[0x17, 1, 1]), stored);
    master.done(&[0x0C, 2, 5, 0, 2, 0, 3, 0, 0]);
    for (wrong, error) in [
        (&[0x0C, 1, 5, 10, 0][..], 3),
        (&[0x0C, 1, 5, 10, 1, 30], 3),
        (&[0x0C, 1, 5, 10, 1, 30, 0, 0, 1, 30], 3),
        (&[0x0C, 0, 5, 10, 1, 30, 0], 2),
        (&[0x0C, 1, 5, 10, 9, 30, 0], 0x13),
        // Text on top of text, and frames of which no sign can show both.
        (&[0x0C, 1, 5, 10, 1, 0, 1, 30, 0], 0x0D),
        (&[0x0C, 1, 5, 10, 1, 30, 2, 30, 0], 0x16),
    ] {
        master.refused(wrong, error);
    }
    // Both are stored, but each fits only one of the signs.
    master.done(&[0x0F, 1, 1]);
    master.done(&[0x0F, 2, 2]);
    master.refused(&[0x0F, 1, 2], 0x0D);
    master.refused(&[0x0F, 2, 1], 0x06);
    master.refused(&[0x0F, 0, 1], 0x06);
    master.refused(&[0x0F, 1, 9], 0x13);
    master.refused(&[0x0F, 3, 1], 0x0A);
    master.refused(&[0x0E, 1, 2], 0x16);
    master.refused(&[0x17, 1, 9], 0x13);
}

#[test]
fn what_is_active_cannot_be_changed() {
    let mut master = Master::new(&[VMS]);
    for id in 1..=3 {
        master.text(id, "TEXT");
    }
    let frame = |id| sealed(&[0x0A, id, 2, 0, 0, 0, 1, b'X']);
    let message = [0x0C, 1, 1, 0, 2, 10, 0];
    master.done(&message);
    master.done(&[0x0E, 1, 1]);
    master.refused(&frame(1), 0x0F);
    master.done(&frame(2));
    master.done(&[0x0F, 1, 1]);
    master.refused(&frame(2), 0x0F);
    master.refused(&message, 0x0F);
    master.done(&frame(1));
    // Also where nobody sees it.
    master.done(&[0x16, 1, 1, 0]);
    master.refused(&frame(2), 0x0F);
    master.done(&[0x08, 1, 0]);
    master.done(&frame(2));
    master.done(&message);
}

#[test]
fn atomic_frames() {
    let mut master = Master::new(&[VMS, VMS]);
    master.text(1, "ONE");
    master.text(2, "TWO");
    master.done(&[0x2B, 2, 1, 2, 1]);
    // Group 0 is all signs.
    master.done(&[0x2B, 0, 2, 2, 2, 1, 1]);
    assert_eq!((master.showing(1).0, master.showing(2).0), (1, 2));
    for (wrong, error) in [
        (&[0x2B, 3, 1, 3, 1][..], 0x0A),
        (&[0x2B, 1, 1, 2, 1], 0x0A),
        (&[0x2B, 0, 2, 1, 1, 0, 1], 0x0A),
        (&[0x2B, 0, 1, 1, 1], 2),
        (&[0x2B, 0, 2, 1, 1, 1, 1], 2),
        (&[0x2B, 0, 2, 1, 0, 2, 9], 0x13),
        (&[0x2B, 1, 0], 2),
        (&[0x2B, 1, 2, 1, 1], 3),
    ] {
        master.refused(wrong, error);
    }
    assert_eq!((master.showing(1).0, master.showing(2).0), (1, 2));
    master.done(&[0x2B, 1, 1, 1, 0]);
    assert_eq!(master.showing(1), (0, 0, 0));
}

#[test]
fn power() {
    let mut master = Master::new(&[VMS, VMS]);
    master.text(1, "ONE");
    master.done(&[0x0E, 0, 1]);
    master.done(&[0x15, 1, 1, 0]);
    assert_eq!(master.status().1[0], [1, 0x0F, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(master.status().1[1], [2, 0, 1, 1, 101, 0, 0, 0, 0]);
    assert!(master.blank(1) && !master.blank(2));
    for wrong in [
        &[0x0E, 1, 1][..],
        &[0x0E, 0, 1],
        &[0x0F, 1, 0],
        &[0x14, 1, 1, 0, 0],
        &[0x2B, 1, 1, 1, 1],
    ] {
        master.refused(wrong, 9);
    }
    // A repair does not turn on what the master turned off.
    master.controller.set_fault(1, 0, master.now);
    master.refused(&[0x0E, 1, 1], 9);
    master.refused(&[0x15, 1, 1, 2], 2);
    master.refused(&[0x15, 2, 1, 1, 3, 1], 0x0A);
    assert_eq!(master.status().1[0][1], 0x0F, "all or nothing");
    master.done(&[0x15, 1, 0, 1]);
    assert!(master.blank(1) && !master.blank(2));
    assert_eq!(master.ask(&[0x18])[1], 2);
    master.done(&[0x0E, 1, 1]);
    assert!(!master.blank(1));
}

#[test]
fn a_disabled_sign_is_blank_and_goes_on() {
    let mut master = Master::new(&[VMS]);
    master.text(1, "ONE");
    master.text(2, "TWO");
    master.done(&[0x0E, 1, 1]);
    master.done(&[0x16, 1, 1, 0]);
    master.done(&[0x0E, 1, 2]);
    assert!(master.blank(1));
    assert_eq!(master.status().1[0], [1, 0, 0, 2, 102, 0, 0, 0, 0]);
    master.done(&[0x16, 1, 0, 1]);
    assert_eq!(master.lines(1)[0], "TWO   ");
}

#[test]
fn dimming_and_the_extended_status() {
    let mut master = Master::new(&[VMS, LUMS, VSS]);
    for (wrong, error) in [
        (&[0x14, 1, 1, 1, 0][..], 0x0E),
        (&[0x14, 1, 1, 1, 17], 0x0E),
        (&[0x14, 1, 1, 2, 1], 2),
        (&[0x14, 1, 4, 1, 1], 0x0A),
        (&[0x14, 2, 1, 1, 1, 2, 1, 17], 0x0E),
    ] {
        master.refused(wrong, error);
    }
    // In automatic mode the level does not count.
    master.done(&[0x14, 2, 0, 1, 16, 2, 0, 99]);
    master.controller.set_fault(3, 7, master.now);
    let reply = master.ask(&[0x1B]);
    let (body, end) = reply.split_at(reply.len() - 2);
    assert_eq!(end, crc(body));
    assert_eq!(body[..3], [0x1C, 1, 0]);
    assert_eq!(body[13..20], [26, 12, 0x07, 0xEA, 10, 20, 30]);
    assert_eq!(body[20..22], [0, 3]);
    let signs = [
        [1, 0, 3, 6, 0, 1, 16, 1, 0],
        [2, 1, 4, 3, 0, 0, 8, 1, 0],
        [3, 1, 3, 6, 7, 1, 16, 1, 1],
    ];
    assert_eq!(&body[22..], signs.as_flattened());
}

#[test]
fn the_configuration() {
    let mut master = Master::new(&[VMS, LUMS, VSS]);
    let reply = master.ask(&[0x21]);
    assert_eq!((reply[0], reply[11]), (0x22, 3));
    let groups = [
        [1, 1, 1, 0, 0, 6, 0, 3, 0],
        [2, 1, 2, 2, 0, 3, 0, 4, 0],
        [3, 1, 3, 1, 0, 6, 0, 3, 0],
    ];
    assert_eq!(&reply[12..], groups.as_flattened());
}

#[test]
fn faults_and_their_log() {
    let mut master = Master::new(&[VMS, VMS]);
    master.text(1, "ONE");
    master.done(&[0x0E, 0, 1]);
    let now = master.now;
    master.controller.set_fault(2, 0x0B, now);
    master.controller.set_fault(2, 0x0B, now);
    assert!(
        !master.blank(2),
        "a lantern has nothing to do with the display"
    );
    master.controller.set_fault(2, 0x11, now);
    assert!(master.blank(2) && !master.blank(1));
    assert_eq!(master.status().1[1], [2, 0x11, 1, 1, 101, 0, 0, 0, 0]);
    let log = master.ask(&[0x18]);
    assert_eq!(log[..2], [0x19, 2], "the same fault counts once");
    assert_eq!(log[2..13], [2, 1, 26, 12, 7, 0xEA, 10, 20, 30, 0x11, 1]);
    master.controller.set_fault(2, 0, now);
    assert_eq!(master.status().1[1][1], 0);
    assert!(!master.blank(2));
    assert_eq!(master.ask(&[0x18])[1], 4);
    // Without power for the controller, everything is dark.
    master.controller.set_fault(0, 1, now);
    assert_eq!(master.status().0, 1);
    assert!(master.blank(1) && master.blank(2));
    master.controller.set_fault(9, 1, now);
    for _ in 0..200 {
        master.controller.set_fault(1, 9, now);
        master.controller.set_fault(1, 0, now);
    }
    let log = master.ask(&[0x18]);
    assert_eq!((log[1], log.len()), (20, 2 + 20 * 11));
    // 405 entries before these: the last has number 404, counted from 0 to 255.
    assert_eq!((log[3], log[14]), (148, 147));
    master.done(&[0x1A]);
    assert_eq!(master.ask(&[0x18]), [0x19, 0]);
    assert_eq!(master.status().0, 1, "the fault itself stays");
}

#[test]
fn the_facility_switch() {
    let mut master = Master::new(&[VMS]);
    master.text(1, "ONE");
    master.done(&[0x0E, 1, 1]);
    master.controller.set_facility_switch(true);
    for wrong in [
        &[0x08, 0, 3][..],
        &[0x0E, 1, 0],
        &[0x0F, 1, 1],
        &[0x10, 1, 1],
        &[0x11, 1, 1],
        &[0x14, 1, 1, 1, 1],
        &[0x15, 1, 1, 0],
        &[0x16, 1, 1, 0],
        &[0x2B, 1, 1, 1, 1],
    ] {
        master.refused(wrong, 0x10);
    }
    assert_eq!(master.status().0, 0x10);
    assert!(!master.blank(1));
    master.text(2, "TWO");
    master.controller.set_facility_switch(false);
    master.done(&[0x0E, 1, 2]);
    assert_eq!(master.status().0, 0);
}

#[test]
fn resets() {
    let mut master = Master::new(&[VMS, VMS]);
    master.text(1, "ONE");
    master.done(&[0x0D, 1, 1, 0x7F, 1, 1, 0, 0, 0, 0, 0]);
    let checksum = |master: &mut Master| master.ask(&[0x05])[10..12].to_vec();
    let full = checksum(&mut master);
    assert_ne!(full, [0, 0]);
    let mess = |master: &mut Master| {
        for order in [&[0x0E, 0, 1][..], &[0x14, 1, 0, 1, 3], &[0x16, 1, 0, 0]] {
            master.done(order);
        }
    };
    mess(&mut master);
    master.controller.set_fault(0, 4, master.now);
    // Only one of the groups.
    master.done(&[0x08, 1, 0]);
    let signs = master.status().1;
    assert_eq!(signs[0], [1, 0, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(signs[1], [2, 0, 0, 1, 101, 0, 0, 0, 0]);
    // Level 0 leaves a plan, level 1 stops it, also when it is active.
    master.done(&[0x10, 2, 1]);
    master.done(&[0x08, 0, 0]);
    assert_eq!(master.showing(2), (1, 0, 1));
    master.done(&[0x08, 2, 1]);
    assert_eq!(master.showing(2), (0, 0, 0));
    assert_eq!(master.ask(&[0x12]), [0x13, 0]);
    for (wrong, error) in [
        ([0x08, 1, 2], 2),
        ([0x08, 1, 3], 2),
        ([0x08, 1, 255], 2),
        ([0x08, 0, 4], 2),
        ([0x08, 3, 0], 0x0A),
    ] {
        master.refused(&wrong, error);
    }
    // The battery is still empty, so level 2 finds that again.
    assert_eq!(master.status().0, 4);
    master.done(&[0x08, 0, 2]);
    assert_eq!(master.status().0, 0xFF);
    assert_eq!(master.ask(&[0x18])[..4], [0x19, 1, 0, 0]);
    assert_eq!(checksum(&mut master), full);
    for level in [3, 255] {
        master.text(1, "ONE");
        mess(&mut master);
        master.done(&[0x08, 0, level]);
        assert_eq!(checksum(&mut master), [0, 0]);
        master.refused(&[0x17, 0, 1], 0x13);
        assert!(master.controller.online(master.now));
    }
}

#[test]
fn the_time() {
    let mut master = Master::new(&[VMS]);
    master.done(&[0x09, 28, 2, 0x07, 0xEC, 23, 59, 59]);
    master.wait(1_000);
    assert_eq!(master.ask(&[0x05])[3..10], [29, 2, 0x07, 0xEC, 0, 0, 0]);
    master.refused(&[0x09, 30, 2, 0x07, 0xEC, 0, 0, 0], 2);
    master.refused(&[0x09, 1, 1, 0x07, 0xEC, 24, 0, 0], 2);
}

#[test]
fn a_restart() {
    let mut master = Master::new(&[VMS]);
    master.text(1, "ONE");
    master.done(&[0x0E, 1, 1]);
    // It goes off in the middle of a packet.
    master.raw(b"\x01000");
    master.controller.restart();
    assert!(!master.controller.online(master.now) && master.blank(1));
    master.numbers = None;
    assert_eq!(master.ask(&[0x12]), [0, 0x12, 1]);
    master.log_in();
    assert_eq!(master.showing(1), (0, 0, 0));
    master.done(&[0x0E, 1, 1]);
}
