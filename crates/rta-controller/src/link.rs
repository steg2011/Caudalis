use crate::crc::crc16;

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const ETX: u8 = 0x03;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;

/// Longer packets than this are noise. The largest graphics frame of a sign of 255 by 255
/// pixels, three bytes a pixel, still fits, and is refused by its size.
const LONGEST: usize = 1 << 19;

/// Finds the packets in what comes over the line. What is outside of a packet is noise.
#[derive(Clone, Debug, Default)]
pub struct Line {
    packet: Vec<u8>,
}

impl Line {
    /// Takes the next byte. Returns a packet with its first character, without the ETX.
    pub fn push(&mut self, byte: u8) -> Option<Vec<u8>> {
        match byte {
            // The data are hexadecimal digits, so an SOH always starts a packet, also where
            // the end of the one before it was lost.
            SOH => self.packet = vec![SOH],
            NAK if self.packet.is_empty() => self.packet = vec![NAK],
            _ if self.packet.is_empty() => {}
            ETX => return Some(std::mem::take(&mut self.packet)),
            _ if self.packet.len() >= LONGEST => self.packet.clear(),
            _ => self.packet.push(byte),
        }
        None
    }

    pub fn clear(&mut self) {
        self.packet.clear();
    }
}

/// A packet of the master.
#[derive(Debug, PartialEq, Eq)]
pub enum Packet {
    /// A data packet: N(S), N(R), the address and the application message.
    Data {
        sent: u8,
        received: u8,
        address: u8,
        message: Vec<u8>,
    },
    /// The master did not understand our last data packet.
    Nak { received: u8, address: u8 },
    /// A data packet that arrived damaged, and its address if that can be read.
    Damaged { address: Option<u8> },
    /// Not worth an answer.
    Nothing,
}

/// Reads a packet from [`Line`] (3.3.2.4 and 3.3.2.5).
pub fn read(packet: &[u8]) -> Packet {
    let body = packet
        .split_last_chunk::<4>()
        .filter(|(body, crc)| from_hex(*crc) == Some(crc16(body.iter().copied()).to_be_bytes()));
    let read = match (packet.first(), body) {
        (Some(&SOH), Some((body, _))) => data(body),
        (Some(&SOH), None) => None,
        (Some(&NAK), Some((body, _))) => Some(nak(body)),
        _ => Some(Packet::Nothing),
    };
    read.unwrap_or_else(|| Packet::Damaged {
        address: packet
            .get(5..7)
            .and_then(from_hex)
            .map(|[address]: [u8; 1]| address),
    })
}

fn data(body: &[u8]) -> Option<Packet> {
    let (header, rest) = body.split_first_chunk::<7>()?;
    let [sent, received, address] = from_hex(header.get(1..)?)?;
    let (&STX, message) = rest.split_first()? else {
        return None;
    };
    let (pairs, []) = message.as_chunks::<2>() else {
        return None;
    };
    let message = pairs
        .iter()
        .map(|pair| from_hex(pair).map(|[byte]: [u8; 1]| byte))
        .collect::<Option<_>>()?;
    Some(Packet::Data {
        sent,
        received,
        address,
        message,
    })
}

fn nak(body: &[u8]) -> Packet {
    match body.get(1..).and_then(from_hex) {
        Some([received, address]) => Packet::Nak { received, address },
        None => Packet::Nothing,
    }
}

/// Reads exactly `N` bytes in upper case hexadecimal digits (3.3.1).
fn from_hex<const N: usize>(digits: impl AsRef<[u8]>) -> Option<[u8; N]> {
    let digit = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    };
    let (pairs, []) = digits.as_ref().as_chunks::<2>() else {
        return None;
    };
    let pairs: &[[u8; 2]; N] = pairs.try_into().ok()?;
    let mut bytes = [0; N];
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Some(bytes)
}

fn push_hex(packet: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: [u8; 16] = *b"0123456789ABCDEF";
    for byte in bytes {
        packet.extend([byte >> 4, byte & 15].map(|digit| DIGITS[usize::from(digit)]));
    }
}

fn finish(mut packet: Vec<u8>) -> Vec<u8> {
    let crc = crc16(packet.iter().copied());
    push_hex(&mut packet, &crc.to_be_bytes());
    packet.push(ETX);
    packet
}

/// A data packet.
pub fn data_packet(sent: u8, received: u8, address: u8, message: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(message.len() * 2 + 13);
    packet.push(SOH);
    push_hex(&mut packet, &[sent, received, address]);
    packet.push(STX);
    push_hex(&mut packet, message);
    finish(packet)
}

/// An acknowledgement.
pub fn ack_packet(received: u8, address: u8) -> Vec<u8> {
    let mut packet = vec![ACK];
    push_hex(&mut packet, &[received, address]);
    finish(packet)
}

/// A refusal of a packet.
pub fn nak_packet(received: u8, address: u8) -> Vec<u8> {
    let mut packet = vec![NAK];
    push_hex(&mut packet, &[received, address]);
    finish(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packet_of_appendix_d() {
        let message = [
            0x0A, 0x4A, 0x08, 0x05, 0x03, 0x01, 0x09, 0x53, 0x4C, 0x4F, 0x57, 0x20, 0x44, 0x4F,
            0x57, 0x4E, 0xC8, 0xB7,
        ];
        let packet = data_packet(0, 0, 2, &message);
        let written = b"\x01000002\x020A4A0805030109534C4F5720444F574EC8B7BE44\x03";
        assert_eq!(packet, written);
        let mut line = Line::default();
        let found: Vec<_> = packet.iter().filter_map(|byte| line.push(*byte)).collect();
        let [found] = &found[..] else {
            panic!("one packet, not {found:?}");
        };
        assert_eq!(
            read(found),
            Packet::Data {
                sent: 0,
                received: 0,
                address: 2,
                message: message.to_vec()
            }
        );
    }

    #[test]
    fn a_packet_that_never_ends_is_forgotten() {
        let mut line = Line::default();
        line.push(SOH);
        for _ in 0..=LONGEST {
            assert_eq!(line.push(b'0'), None);
        }
        assert_eq!(line.push(ETX), None);
    }
}
