/// The password that answers a seed (3.4.1 and Appendix B).
pub fn password(seed: u8, seed_offset: u8, password_offset: u16) -> u16 {
    let mut register = u16::from(seed.wrapping_add(seed_offset));
    for _ in 0..16 {
        // The document counts bits from 1: its bits 6, 8 and 9 are 5, 7 and 8 here.
        let bit = (register >> 5 ^ register >> 7 ^ register >> 8) & 1;
        register = register << 1 | bit;
    }
    register.wrapping_add(password_offset)
}

/// Numbers for the seeds, the same ones for the same start. SplitMix64.
#[derive(Clone, Debug)]
pub struct Seeds(pub u64);

impl Seeds {
    pub fn draw(&mut self) -> u8 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ mixed >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed.to_be_bytes()[0]
    }
}

#[cfg(test)]
mod tests {
    use super::password;

    #[test]
    fn the_example_of_the_document() {
        assert_eq!(password(0x43, 0x22, 0), 0xC020);
        assert_eq!(password(0x43, 0x22, 0x5A5A), 0x1A7A);
    }
}
