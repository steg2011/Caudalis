use std::fmt;

/// What somebody in front of a sign sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    /// Rows of pixels.
    pub rows: u16,
    /// Pixels in a row.
    pub columns: u16,
    /// A classic colour code per pixel, in reading order: 0 is off.
    pub pixels: Vec<u8>,
    /// The words that are lit now, from top to bottom: a string for each line that has any.
    /// Parts of a line that are justified differently have a space between them.
    pub lines: Vec<String>,
}

impl Face {
    /// Whether nothing at all is lit.
    pub fn blank(&self) -> bool {
        self.pixels.iter().all(|pixel| *pixel == 0)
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
        let rows = self.pixels.chunks(usize::from(self.columns).max(1));
        for (number, row) in rows.enumerate() {
            if number > 0 {
                writeln!(f)?;
            }
            let letter = |pixel: &u8| LETTERS.get(usize::from(*pixel)).unwrap_or(&'?');
            write!(f, "{}", row.iter().map(letter).collect::<String>())?;
        }
        Ok(())
    }
}
