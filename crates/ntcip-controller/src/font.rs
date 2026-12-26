use crate::crc::checksum;

/// Pixels in a character, up and across.
pub const HEIGHT: u16 = 7;
pub const WIDTH: u16 = 5;
/// Pixels between two characters, and between two lines.
pub const CHARACTER_SPACING: u16 = 1;
pub const LINE_SPACING: u16 = 2;
/// The number and the name of the only font.
pub const NUMBER: u8 = 1;
pub const NAME: &[u8] = b"5x7";
/// The characters it has.
pub const FIRST: u8 = b' ';
pub const LAST: u8 = b'~';
/// Octets in the bitmap of a character.
pub const BITMAP: u8 = 5;

/// The printable characters from the space on. A byte for each column, the top pixel in the
/// lowest bit.
#[rustfmt::skip]
const GLYPHS: [u64; 95] = [
    0x0000000000, 0x00005F0000, 0x0007000700, 0x147F147F14, 0x242A7F2A12, 0x2313086462,
    0x3649562050, 0x0005030000, 0x001C224100, 0x0041221C00, 0x14083E0814, 0x08083E0808,
    0x0050300000, 0x0808080808, 0x0060600000, 0x2010080402, 0x3E5149453E, 0x00427F4000,
    0x4261514946, 0x2141454B31, 0x1814127F10, 0x2745454539, 0x3C4A494930, 0x0171090503,
    0x3649494936, 0x064949291E, 0x0036360000, 0x0056360000, 0x0814224100, 0x1414141414,
    0x0041221408, 0x0201510906, 0x324979413E, 0x7E1111117E, 0x7F49494936, 0x3E41414122,
    0x7F4141221C, 0x7F49494941, 0x7F09090901, 0x3E4149497A, 0x7F0808087F, 0x00417F4100,
    0x2040413F01, 0x7F08142241, 0x7F40404040, 0x7F020C027F, 0x7F0408107F, 0x3E4141413E,
    0x7F09090906, 0x3E4151215E, 0x7F09192946, 0x4649494931, 0x01017F0101, 0x3F4040403F,
    0x1F2040201F, 0x3F4038403F, 0x6314081463, 0x0708700807, 0x6151494543, 0x007F414100,
    0x0204081020, 0x0041417F00, 0x0402010204, 0x4040404040, 0x0001020400, 0x2054545478,
    0x7F48444438, 0x3844444420, 0x384444487F, 0x3854545418, 0x087E090102, 0x0C5252523E,
    0x7F08040478, 0x00447D4000, 0x2040443D00, 0x7F10284400, 0x00417F4000, 0x7C04180478,
    0x7C08040478, 0x3844444438, 0x7C14141408, 0x081414187C, 0x7C08040408, 0x4854545420,
    0x043F444020, 0x3C4040207C, 0x1C2040201C, 0x3C4030403C, 0x4428102844, 0x0C5050503C,
    0x4464544C44, 0x0008364100, 0x00007F0000, 0x0041360800, 0x0804081008,
];

/// Whether it has this character.
pub fn has(character: u32) -> bool {
    (u32::from(FIRST)..=u32::from(LAST)).contains(&character)
}

/// Whether a pixel of a character is lit. Row and column count from the top left.
pub fn lit(character: u8, row: u16, column: u16) -> bool {
    let glyph = character
        .checked_sub(FIRST)
        .and_then(|index| GLYPHS.get(usize::from(index)))
        .copied()
        .unwrap_or(0);
    row < HEIGHT && column < WIDTH && glyph >> ((WIDTH - 1 - column) * 8 + row) & 1 == 1
}

/// characterBitmap (5.4.4.3): row by row, the first pixel in the highest bit.
pub fn bitmap(character: u8) -> [u8; BITMAP as usize] {
    let mut bitmap = [0; BITMAP as usize];
    let pixels = (0..HEIGHT).flat_map(|row| (0..WIDTH).map(move |column| (row, column)));
    for (index, (row, column)) in pixels.enumerate() {
        if lit(character, row, column)
            && let Some(octet) = bitmap.get_mut(index / 8)
        {
            *octet |= 0x80 >> (index % 8);
        }
    }
    bitmap
}

/// fontVersionID (5.4.2.7).
pub fn version() -> u16 {
    let header = [
        NUMBER,
        HEIGHT as u8,
        CHARACTER_SPACING as u8,
        LINE_SPACING as u8,
        // The number of characters, in one octet.
        1,
        LAST - FIRST + 1,
    ];
    let characters = (FIRST..=LAST).flat_map(|character| {
        [0, character, WIDTH as u8, BITMAP]
            .into_iter()
            .chain(bitmap(character))
    });
    checksum(header.into_iter().chain(characters))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter() {
        let rows: Vec<String> = (0..HEIGHT)
            .map(|row| {
                (0..WIDTH)
                    .map(|column| if lit(b'F', row, column) { '#' } else { '.' })
                    .collect()
            })
            .collect();
        let expected = [
            "#####", "#....", "#....", "####.", "#....", "#....", "#....",
        ];
        assert_eq!(rows, expected);
        // 11111 10000 10000 11110 10000 10000 10000 and five zeros.
        assert_eq!(bitmap(b'F'), [0xFC, 0x21, 0xE8, 0x42, 0x00]);
        assert!(!lit(0x7F, 0, 0) && !lit(b'F', 7, 0) && !lit(b'F', 0, 5));
    }
}
