use crate::master::*;

/// The exchange of 3.5, packet by packet.
#[test]
fn the_exchange_of_the_document() {
    let mut master = Master::new(&[VMS]);
    let send = |master: &mut Master, sent, received, message: &[u8]| {
        master.raw(&data(sent, received, ADDRESS, message))
    };
    let both = |ack_number, sent, reply: &[u8]| {
        [ack(ack_number), data(sent, ack_number, ADDRESS, reply)].concat()
    };
    // The first data have the numbers zero.
    let dimming = [0x14, 1, 1, 1, 5];
    assert_eq!(send(&mut master, 0, 0, &dimming), both(1, 0, &[1, 0x14]));
    // A reply with data.
    assert_eq!(send(&mut master, 1, 1, &[0x12]), both(2, 1, &[0x13, 0]));
    // A sequence error, and the right number after it.
    assert_eq!(send(&mut master, 3, 2, &dimming), nak(2));
    assert_eq!(send(&mut master, 2, 2, &dimming), both(3, 2, &[1, 0x14]));
    // The answer to number 3 is lost, and the master sends it again.
    let answer = both(4, 3, &[1, 0x14]);
    assert_eq!(send(&mut master, 3, 3, &dimming), answer);
    assert_eq!(send(&mut master, 3, 3, &dimming), answer);
    assert!(master.controller.online(master.now));
    assert_eq!(send(&mut master, 4, 4, &[0x07]), both(5, 4, &[1, 7]));
    assert!(!master.controller.online(master.now));
    // The end of a session can be asked for twice as well.
    assert_eq!(send(&mut master, 4, 4, &[0x07]), both(5, 4, &[1, 7]));
}

/// The exchange of 3.6.6.
#[test]
fn after_the_end_only_the_heartbeat_is_answered() {
    let mut master = Master::new(&[VMS]);
    assert_eq!(master.ask(&[0x05])[..2], [0x06, 1]);
    assert_eq!(master.ask(&[0x1B])[..2], [0x1C, 1]);
    master.done(&[0x07]);
    master.numbers = None;
    assert_eq!(master.ask(&[0x05])[..2], [0x06, 0]);
    for code in [0x1B, 0x07, 0x0E, 0x44, 0xF0, 0x30, 0x04] {
        assert_eq!(master.ask(&[code]), [0, code, 1]);
    }
    // And the status tells it.
    assert_eq!(master.ask(&[0x05])[..3], [0x06, 0, 1]);
}

/// The packet of Appendix D: the font of the example is not one of ours.
#[test]
fn the_packet_of_appendix_d() {
    let packet = b"\x01000002\x020A4A0805030109534C4F5720444F574EC8B7BE44\x03";
    let mut master = Master::new(&[VMS]);
    let answer = master.raw(packet);
    assert_eq!(master.reply(&answer, 0, 1), [0, 0x0A, 0x0B]);
}

#[test]
fn a_repeated_packet_is_not_carried_out_twice() {
    let mut master = Master::new(&[VMS]);
    // Power off and on: twice carried out would be four entries in the log.
    let packet = data(0, 0, ADDRESS, &[0x15, 2, 1, 0, 1, 1]);
    let first = master.raw(&packet);
    assert_eq!(master.raw(&packet), first);
    master.numbers = Some((1, 1));
    assert_eq!(master.ask(&[0x18])[1], 2);
    // The number of the last packet with another message is not a repeat.
    assert_eq!(master.raw(&data(1, 1, ADDRESS, &[0x12])), nak(2));
}

#[test]
fn a_repeated_password_does_not_take_a_number() {
    let mut master = Master::offline(&[VMS]);
    let seed = master.ask(&[0x02])[1];
    // From the example of the document, with another seed.
    let mut register = u32::from(seed.wrapping_add(0x22));
    for _ in 0..16 {
        register = register << 1 | (register >> 5 ^ register >> 7 ^ register >> 8) & 1;
    }
    let [_, _, high, low] = (register + 0x5A5A).to_be_bytes();
    let packet = data(0, 0, ADDRESS, &[0x04, high, low]);
    let answer = [ack(0), data(0, 0, ADDRESS, &[1, 4])].concat();
    assert_eq!(master.raw(&packet), answer);
    assert_eq!(master.raw(&packet), answer);
    master.numbers = Some((0, 0));
    master.done(&[0x1A]);
}

#[test]
fn numbers_go_from_255_to_1() {
    let mut master = Master::new(&[VMS]);
    for _ in 0..600 {
        master.ask(&[0x05]);
    }
    // Twice through all of 1 to 255.
    assert_eq!(master.numbers, Some((90, 90)));
}

#[test]
fn both_numbers_count() {
    let mut master = Master::new(&[VMS]);
    assert_eq!(master.raw(&data(0, 1, ADDRESS, &[0x05])), nak(0));
    assert_eq!(master.raw(&data(1, 0, ADDRESS, &[0x05])), nak(0));
    master.done(&[0x1A]);
    assert_eq!(master.raw(&data(1, 0, ADDRESS, &[0x05])), nak(1));
}

#[test]
fn a_wrong_password_needs_a_new_seed() {
    let mut master = Master::offline(&[VMS]);
    assert_eq!(master.ask(&[0x04, 1, 2]), [0, 4, 1], "nobody asked");
    let seeds: Vec<_> = (0..4).map(|_| master.ask(&[0x02])[1]).collect();
    assert!(seeds.windows(2).any(|pair| pair[0] != pair[1]), "{seeds:?}");
    assert_eq!(master.ask(&[0x04, 1]), [0, 4, 3]);
    assert_eq!(master.ask(&[0x04, 1, 2]), [0, 4, 0x21]);
    // The same again is a repeat, another one comes too late.
    assert_eq!(master.ask(&[0x04, 1, 2]), [0, 4, 0x21]);
    assert_eq!(master.ask(&[0x04, 1, 3]), [0, 4, 1]);
    assert_eq!(master.ask(&[0x02, 0]), [0, 2, 3]);
    assert_eq!(master.ask(&[0x05, 0]), [0, 5, 3]);
    assert!(!master.controller.online(master.now));
    master.log_in();
    assert!(master.controller.online(master.now));
    master.refused(&[0x04, 1, 2], 2);
    master.refused(&[0x07, 0], 3);
}

#[test]
fn a_new_start_closes_the_session() {
    let mut master = Master::new(&[VMS]);
    master.ask(&[0x05]);
    master.numbers = None;
    assert_eq!(master.ask(&[0x02])[0], 0x03);
    assert!(!master.controller.online(master.now));
    master.log_in();
    master.done(&[0x1A]);
}

#[test]
fn silence_ends_the_session_and_is_a_fault() {
    let mut master = Master::new(&[VMS]);
    master.wait(119_999);
    // Noise is not a packet, and neither is one for somebody else.
    master.raw(b"noise");
    master.raw(&data(0, 0, 3, &[0x05]));
    assert!(master.controller.online(master.now));
    master.ask(&[0x05]);
    master.wait(119_999);
    assert!(master.controller.online(master.now));
    master.wait(60_001);
    assert!(!master.controller.online(master.now));
    // The packet that was next has no session to be next in.
    let answer = master.raw(&data(1, 1, ADDRESS, &[0x12]));
    master.numbers = None;
    assert_eq!(master.reply(&answer, 0, 0), [0, 0x12, 1]);
    assert_eq!(master.status().0, 2);
    master.log_in();
    assert_eq!(master.status().0, 0);
    let log = master.ask(&[0x18]);
    // The clearance now, and the onset a minute ago: 10:20:30 + 119.999 s + 120 s.
    assert_eq!(log[..2], [0x19, 2]);
    assert_eq!(log[2..13], [0, 1, 26, 12, 0x07, 0xEA, 10, 25, 29, 2, 0]);
    assert_eq!(log[13..24], [0, 0, 26, 12, 0x07, 0xEA, 10, 24, 29, 2, 1]);
}

#[test]
fn noise_and_pieces() {
    let mut master = Master::new(&[VMS]);
    let poll = data(0, 0, ADDRESS, &[0x05]);
    // Noise, and a packet that breaks off before the good one.
    let line = [b"\x7F\x03\x06\x04abc", &poll[..9], &poll[..]].concat();
    let mut answer = Vec::new();
    for byte in line {
        answer.extend(master.raw(&[byte]));
    }
    assert_eq!(master.reply(&answer, 0, 1)[0], 0x06);
}

#[test]
fn damaged_packets() {
    let mut master = Master::new(&[VMS]);
    master.done(&[0x1A]);
    let poll = data(1, 1, ADDRESS, &[0x05]);
    for at in 7..poll.len() - 1 {
        let mut damaged = poll.clone();
        damaged[at] ^= 0x40;
        assert_eq!(master.raw(&damaged), nak(1), "byte {at}");
    }
    // Lower case is not what the document says, also with the right CRC.
    let mut small = b"\x01010102\x021a".to_vec();
    let end = crc(&small);
    small.extend(format!("{:02X}{:02X}\x03", end[0], end[1]).bytes());
    assert_eq!(master.raw(&small), nak(1));
    // Damage to the address: somebody else could be meant.
    let mut damaged = poll.clone();
    damaged[6] = b'3';
    assert_eq!(master.raw(&damaged), []);
    damaged[6] = b'x';
    assert_eq!(master.raw(&damaged), []);
    master.ask(&[0x05]);
}

#[test]
fn a_message_without_a_code_is_too_short() {
    let mut master = Master::new(&[VMS]);
    master.refused(&[], 3);
}

#[test]
fn a_nak_of_the_master_gets_the_reply_again() {
    let mut master = Master::new(&[VMS]);
    assert_eq!(master.raw(&nak(0)).len(), data(0, 0, 0, &[1, 4]).len());
    let answer = master.raw(&data(0, 0, ADDRESS, &[0x12]));
    let reply = &answer[ack(1).len()..];
    assert_eq!(master.raw(&nak(0)), reply);
    assert_eq!(master.raw(&nak(1)), []);
    // No answer to a NAK or an ACK that is damaged or odd.
    assert_eq!(master.raw(b"\x150002FFFF\x03"), []);
    assert_eq!(master.raw(&ack(0)), []);
}

#[test]
fn others_and_everybody() {
    let mut master = Master::new(&[VMS, VMS]);
    assert_eq!(master.raw(&data(0, 0, 3, &[0x1A])), []);
    // To everybody: done, without an answer and whatever the numbers.
    assert_eq!(master.raw(&data(9, 9, BROADCAST, &[0x16, 1, 2, 0])), []);
    let signs = master.status().1;
    assert_eq!([signs[0][2], signs[1][2]], [1, 0]);
    // Its error can be asked for.
    assert_eq!(master.raw(&data(0, 0, BROADCAST, &[0x16, 1, 3, 0])), []);
    assert_eq!(master.ask(&[0x05])[2], 0x0A);
    let mut offline = Master::offline(&[VMS]);
    assert_eq!(offline.raw(&data(0, 0, BROADCAST, &[0x16, 1, 1, 0])), []);
    assert_eq!(offline.status().1[0][2], 1);
}
