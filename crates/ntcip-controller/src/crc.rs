/// The checksum of messages, graphics and fonts (4.2.1): the CRC-16 of ISO 13239, with the bits
/// reflected.
///
/// The register is sent with its low octet first. The document writes the result down in that
/// order everywhere: 95 F9 in 4.2.1, ED52 for the register 52ED in 5.4.2.7. So the number is the
/// register with its octets swapped.
pub fn checksum(bytes: impl IntoIterator<Item = u8>) -> u16 {
    let register = bytes.into_iter().fold(0xFFFF_u16, |register, byte| {
        (0..8).fold(register ^ u16::from(byte), |register, _| {
            let shifted = register >> 1;
            if register & 1 == 1 {
                shifted ^ 0x8408
            } else {
                shifted
            }
        })
    });
    (!register).swap_bytes()
}

/// The checksum of a message (5.6.8.5). This sign has no beacons and no pixel service, and they
/// count as 0.
pub fn message_checksum(multi: &[u8]) -> u16 {
    checksum(multi.iter().copied().chain([0, 0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_of_4_2_1() {
        assert_eq!(message_checksum(b"[jp3]TEST [fl]Flashing[/fl]"), 0x95F9);
    }

    #[test]
    fn the_font_of_5_4_2_7() {
        let stream = [
            0x02, 0x07, 0x01, 0x03, 0x01, 0x02, 0x00, 0x34, 0x07, 0x07, 0x1C, 0x59, 0x34, 0x6F,
            0xE1, 0x83, 0x00, 0x00, 0x41, 0x06, 0x06, 0x7B, 0x3C, 0xFF, 0xCF, 0x3C, 0xC0,
        ];
        assert_eq!(checksum(stream), 0xED52);
    }
}
