use std::fmt;

/// The speed annulus, the red ring around the numerals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Annulus {
    /// Dark.
    #[default]
    Off,
    /// On and off.
    Flashing,
    /// Lit.
    On,
}

/// What the four lanterns in the corners do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lanterns {
    /// Dark.
    #[default]
    Off,
    /// The upper two and the lower two in turn.
    UpDown,
    /// The left two and the right two in turn.
    LeftRight,
    /// The two diagonals in turn.
    WigWag,
    /// All four flash together.
    AllFlash,
    /// All four are lit.
    AllOn,
}

/// What somebody in front of a sign sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    /// Rows of pixels, or lines of characters for a text display.
    pub rows: u16,
    /// Pixels in a row, or characters in a line for a text display.
    pub columns: u16,
    /// Graphics: one colour code per pixel in reading order, 0 is off. Empty for a text display.
    pub pixels: Vec<u8>,
    /// Text: one string per line, `columns` characters each. Empty for a graphics display.
    pub lines: Vec<String>,
    /// The speed annulus.
    pub annulus: Annulus,
    /// The lanterns.
    pub lanterns: Lanterns,
}

impl Face {
    /// Whether nothing at all is lit.
    pub fn blank(&self) -> bool {
        self.pixels.iter().all(|pixel| *pixel == 0)
            && self.lines.iter().all(|line| line.trim().is_empty())
            && self.annulus == Annulus::Off
            && self.lanterns == Lanterns::Off
    }
}

/// Draws it with characters. A pixel is the first letter of its colour, or `B`, `W`, `O` and
/// `A` for blue, white, orange and amber.
impl fmt::Display for Face {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const LETTERS: [char; 10] = ['.', 'R', 'Y', 'G', 'C', 'B', 'M', 'W', 'O', 'A'];
        for line in &self.lines {
            writeln!(f, "|{line}|")?;
        }
        for row in self.pixels.chunks(usize::from(self.columns).max(1)) {
            let letter = |pixel: &u8| LETTERS.get(usize::from(*pixel)).unwrap_or(&'?');
            writeln!(f, "{}", row.iter().map(letter).collect::<String>())?;
        }
        write!(
            f,
            "annulus {:?}, lanterns {:?}",
            self.annulus, self.lanterns
        )
    }
}
