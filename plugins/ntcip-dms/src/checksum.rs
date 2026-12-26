/// The checksum of messages, graphics and fonts (4.2.1): CRC-16 of ISO 13239, with its low byte first, as in the examples of
/// the document.
pub(crate) fn checksum(bytes: impl IntoIterator<Item = u8>) -> u16 {
    let mut crc = u16::MAX;
    for byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = crc >> 1 ^ if crc & 1 == 1 { 0x8408 } else { 0 };
        }
    }
    (crc ^ u16::MAX).swap_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 4.2.1, and the four pictures of 5.12.6.7.
    #[test]
    fn the_examples_of_the_document() {
        let message = b"[jp3]TEST [fl]Flashing[/fl]\0\0";
        assert_eq!(checksum(*message), 0x95F9);
        let pixels = [0x84, 0x92, 0x63, 0x08, 0xC2, 0x48, 0xA1, 0x70];
        let z = [1, 1, 1, 1, 7, 7, 1, 7, 7, 1, 7, 7, 1, 1, 1, 1];
        let square = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF];
        let graphics: [(&[u8], &[u8], u16); 4] = [
            (&[3, 0, 6, 0, 10, 1, 0, 1, 0, 0], &pixels, 0xB95A),
            (&[4, 0, 6, 0, 10, 1, 0, 0, 0, 0], &pixels, 0xBFF5),
            (&[5, 0, 4, 0, 4, 3, 1, 7, 0, 0], &z, 0x8FE0),
            (&[7, 0, 2, 0, 2, 4, 1, 0, 0xFF, 0], &square, 0x078D),
        ];
        for (head, pixels, expected) in graphics {
            assert_eq!(checksum([head, pixels].concat()), expected);
        }
        let activation = [
            0x01, 0x0B, 0x37, 0x04, 0x00, 0x05, 0x95, 0xF9, 0x67, 0x08, 0x09, 0x0A,
        ];
        let address = [103, 8, 9, 10].into();
        let code = crate::codes::activation_code(267, 55, (4, 5, 0x95F9), address);
        assert_eq!(code, activation);
    }
}
