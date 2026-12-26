/// The CRC of 3.3.2.3 and Appendix A: polynomial 1021 hex, starting from zero.
pub fn crc16(bytes: impl IntoIterator<Item = u8>) -> u16 {
    bytes.into_iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            if crc & 0x8000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x1021
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::crc16;

    #[test]
    fn the_example_of_the_document() {
        let bytes = [
            0x0A, 0x03, 0x3E, 0x44, 0x46, 0x48, 0x4A, 0xB3, 0xBE, 0xDC, 0xDD,
        ];
        assert_eq!(crc16(bytes), 0x440E);
        // Over the data and its CRC the result is zero.
        assert_eq!(crc16(bytes.into_iter().chain([0x44, 0x0E])), 0);
    }
}
