//! The packets on the line (TSI-SP-003 5.0, 3.3).

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const ETX: u8 = 0x03;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;

/// Longer than any packet of a sign with a graphics frame of 255 by 255 pixels in colour.
const LONGEST: usize = 70_000;

/// One packet that came undamaged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Packet {
    /// An application message.
    Data {
        sent: u8,
        received: u8,
        address: u8,
        message: Vec<u8>,
    },
    /// The other side has the packet, and expects this number next.
    Ack { received: u8, address: u8 },
    /// The other side has thrown the packet away, and expects this number.
    Nak { received: u8, address: u8 },
}

/// The number after this one. Zero comes only at the start of a session (3.3.2.1).
pub(crate) fn after(number: u8) -> u8 {
    number.checked_add(1).unwrap_or(1)
}

/// CRC-CCITT that starts at zero (3.3.2.3).
pub(crate) fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte) << 8, |crc, _| {
            crc << 1 ^ if crc & 0x8000 == 0 { 0 } else { 0x1021 }
        })
    })
}

fn put_hex(to: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for byte in bytes {
        to.push(DIGITS[usize::from(byte >> 4)]);
        to.push(DIGITS[usize::from(byte & 15)]);
    }
}

fn hex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let (pairs, []) = text.as_chunks::<2>() else {
        return None;
    };
    let bytes = pairs
        .iter()
        .map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?));
    bytes.collect()
}

/// A data packet, ready to send.
pub(crate) fn data(sent: u8, received: u8, address: u8, message: &[u8]) -> Vec<u8> {
    let mut packet = vec![SOH];
    put_hex(&mut packet, &[sent, received, address]);
    packet.push(STX);
    put_hex(&mut packet, message);
    let crc = crc(&packet).to_be_bytes();
    put_hex(&mut packet, &crc);
    packet.push(ETX);
    packet
}

/// Finds the packets in what comes over the line, and drops what is damaged.
#[derive(Debug, Default)]
pub(crate) struct Packets(Vec<u8>);

impl Packets {
    pub fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
        if self.0.len() > LONGEST {
            self.0.clear();
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn next(&mut self) -> Option<Packet> {
        while let Some(end) = self.0.iter().position(|byte| *byte == ETX) {
            let bytes: Vec<_> = self.0.drain(..=end).collect();
            let body = &bytes[..end];
            // After a broken packet the next one starts afresh.
            let start = body.iter().rposition(|b| matches!(*b, SOH | ACK | NAK));
            if let Some(packet) = start.and_then(|start| read(&body[start..])) {
                return Some(packet);
            }
        }
        None
    }
}

/// Reads a packet without its last byte.
fn read(packet: &[u8]) -> Option<Packet> {
    let (body, sum) = packet.split_last_chunk::<4>()?;
    if hex(sum)? != crc(body).to_be_bytes() {
        return None;
    }
    let (kind, rest) = body.split_first()?;
    if *kind != SOH {
        let [received, address] = hex(rest)?[..] else {
            return None;
        };
        return Some(match *kind {
            ACK => Packet::Ack { received, address },
            _ => Packet::Nak { received, address },
        });
    }
    let (header, message) = rest.split_first_chunk::<6>()?;
    let [sent, received, address] = hex(header)?[..] else {
        return None;
    };
    Some(Packet::Data {
        sent,
        received,
        address,
        message: hex(message.strip_prefix(&[STX])?)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Picture, password, set_frame};

    /// AC1. TSI-SP-003 5.0, 3.3.2.3, 3.4.1 and Appendix D.
    #[test]
    fn the_examples_of_the_document() {
        let bytes = [
            0x0A, 0x03, 0x3E, 0x44, 0x46, 0x48, 0x4A, 0xB3, 0xBE, 0xDC, 0xDD,
        ];
        assert_eq!(crc(&bytes), 0x440E);
        assert_eq!(password(0x43, 0x22, 0x5A5A), 0x1A7A);
        let slow_down = Picture::Text {
            font: 5,
            colour: 3,
            lanterns: 1,
            text: b"SLOW DOWN".to_vec(),
        };
        let message = set_frame(0x4A, 8, &slow_down);
        assert_eq!(message.last_chunk(), Some(&[0xC8, 0xB7]));
        let packet = data(0, 0, 2, &message);
        assert!(packet.starts_with(b"\x01000002\x020A4A0805030109534C4F57"));
        assert!(packet.ends_with(b"C8B7BE44\x03"));

        let mut packets = Packets::default();
        // Noise, half a packet, and then the packet in two pieces.
        packets.push(b"\x7f3\x0100");
        packets.push(&packet[..20]);
        assert_eq!(packets.next(), None);
        packets.push(&packet[20..]);
        let read = Packet::Data {
            sent: 0,
            received: 0,
            address: 2,
            message,
        };
        assert_eq!(packets.next(), Some(read));
        assert_eq!(packets.next(), None);
    }

    #[test]
    fn a_damaged_packet_is_none() {
        let packet = data(1, 1, 2, &[5]);
        for at in 0..packet.len() {
            let mut damaged = packet.clone();
            damaged[at] ^= 0x04;
            let mut packets = Packets::default();
            packets.push(&damaged);
            assert_eq!(packets.next(), None, "{at}");
        }
    }

    #[test]
    fn zero_is_only_for_the_start() {
        assert_eq!([0, 1, 254, 255].map(after), [1, 2, 255, 1]);
    }
}
