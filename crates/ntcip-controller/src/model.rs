use std::time::Duration;

use crate::codes::scheme;

/// The kinds of sign. All of them are full matrix signs of light emitting diodes with one
/// permanent font of 5 by 7 pixels. No side is longer than 2048 pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// Variable message sign, exactly large enough for so many lines of so many characters.
    Vms {
        /// Lines of characters.
        lines: u16,
        /// Characters in a line.
        columns: u16,
    },
    /// Lane use management sign.
    Lums {
        /// Rows of pixels.
        rows: u16,
        /// Pixels in a row.
        columns: u16,
    },
    /// Variable speed sign.
    Vss {
        /// Rows of pixels.
        rows: u16,
        /// Pixels in a row.
        columns: u16,
    },
}

/// What colours a pixel can have: dmsColorScheme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colours {
    /// monochrome1bit: one colour, amber for a variable message sign and white for the others.
    One,
    /// colorClassic: ten colours with numbers.
    #[default]
    Classic,
    /// color24bit: red, green and blue.
    Full,
}

/// How a controller was set up when it was installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerConfig {
    /// The sign.
    pub model: Model,
    /// The colours of its pixels.
    pub colours: Colours,
    /// Who names this community can read and write. Nobody else gets an answer.
    pub community: String,
    /// Rows for messages that a loss of power or a reset deletes.
    pub volatile_messages: u16,
    /// Rows for messages that stay.
    pub changeable_messages: u16,
    /// dmsGraphicMaxEntries.
    pub graphics: u8,
    /// dmsGraphicBlockSize, at least 1. No answer is longer than 1472 octets, so a block of more
    /// than about 1400 cannot be sent or read.
    pub graphic_block: u16,
    /// How long `validating` and `calculatingID` last. With zero nobody ever sees them.
    pub busy: Duration,
}

/// Red, green and blue on a sign of 24 bits. On the others the first octet is the number of the
/// colour, and the rest are zero.
pub type Colour = [u8; 3];

/// The ten classic colours (5.5.22). The document does not say what they are in red, green and
/// blue.
const CLASSIC: [Colour; 10] = [
    [0, 0, 0],
    [255, 0, 0],
    [255, 255, 0],
    [0, 255, 0],
    [0, 255, 255],
    [0, 0, 255],
    [255, 0, 255],
    [255, 255, 255],
    [255, 128, 0],
    [255, 191, 0],
];
const WHITE: u8 = 7;
const AMBER: u8 = 9;

const LONGEST_SIDE: u32 = 2048;

/// The panel of a sign.
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    pub rows: u16,
    pub columns: u16,
    pub colours: Colours,
    /// The classic number of the colour that text has if nobody says otherwise.
    own: u8,
}

impl Panel {
    pub fn new(model: Model, colours: Colours) -> Self {
        use crate::font::{CHARACTER_SPACING, HEIGHT, LINE_SPACING, WIDTH};
        let cells = |count: u16, size: u16, gap: u16| {
            (u32::from(count) * u32::from(size + gap)).saturating_sub(u32::from(gap))
        };
        let (rows, columns, own) = match model {
            Model::Vms { lines, columns } => (
                cells(lines, HEIGHT, LINE_SPACING),
                cells(columns, WIDTH, CHARACTER_SPACING),
                AMBER,
            ),
            Model::Lums { rows, columns } | Model::Vss { rows, columns } => {
                (rows.into(), columns.into(), WHITE)
            }
        };
        let side = |pixels: u32| pixels.clamp(1, LONGEST_SIDE) as u16;
        Self {
            rows: side(rows),
            columns: side(columns),
            colours,
            own,
        }
    }

    /// dmsColorScheme, which is also the type of its own graphics.
    pub fn scheme(&self) -> u8 {
        match self.colours {
            Colours::One => scheme::ONE_BIT,
            Colours::Classic => scheme::CLASSIC,
            Colours::Full => scheme::FULL,
        }
    }

    /// Octets of a colour in an object.
    pub fn octets(&self) -> usize {
        if self.colours == Colours::Full { 3 } else { 1 }
    }

    /// The colour of text on a new sign.
    pub fn foreground(&self) -> Colour {
        match self.colours {
            Colours::One => [1, 0, 0],
            Colours::Classic => [self.own, 0, 0],
            Colours::Full => classic(self.own),
        }
    }

    /// monochromeColor (5.3.7): lit and dark, or zeros for a sign of several colours.
    pub fn monochrome(&self) -> [u8; 6] {
        let [red, green, blue] = match self.colours {
            Colours::One => classic(self.own),
            _ => [0; 3],
        };
        [red, green, blue, 0, 0, 0]
    }

    /// A colour with one number, in a tag or an object. A sign of 24 bits takes it as classic
    /// (5.5.22).
    pub fn numbered(&self, number: u8) -> Option<Colour> {
        match self.colours {
            Colours::One => (number <= 1).then_some([number, 0, 0]),
            Colours::Classic => (number <= AMBER).then_some([number, 0, 0]),
            Colours::Full => CLASSIC.get(usize::from(number)).copied(),
        }
    }

    /// The classic number of what somebody sees.
    pub fn seen(&self, colour: Colour) -> u8 {
        match (self.colours, colour) {
            (Colours::One, [0, ..]) => 0,
            (Colours::One, _) => self.own,
            // A graphic can have numbers that mean nothing. They stay dark.
            (Colours::Classic, [number, ..]) => {
                if number <= AMBER {
                    number
                } else {
                    0
                }
            }
            (Colours::Full, colour) => nearest(colour),
        }
    }
}

fn classic(number: u8) -> Colour {
    CLASSIC
        .get(usize::from(number))
        .copied()
        .unwrap_or_default()
}

fn nearest(colour: Colour) -> u8 {
    let distance = |other: &Colour| -> u32 {
        let pairs = colour.iter().zip(other);
        pairs
            .map(|(one, two)| u32::from(one.abs_diff(*two)).pow(2))
            .sum()
    };
    (0..)
        .zip(&CLASSIC)
        .min_by_key(|(_, other)| distance(other))
        .map_or(0, |(number, _)| number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_sign_is_exactly_large_enough() {
        let model = Model::Vms {
            lines: 3,
            columns: 18,
        };
        let panel = Panel::new(model, Colours::Classic);
        assert_eq!((panel.rows, panel.columns), (3 * 7 + 2 * 2, 18 * 5 + 17));
    }

    #[test]
    fn no_size_is_a_problem() {
        for (lines, columns) in [(0, 0), (u16::MAX, u16::MAX)] {
            let panel = Panel::new(Model::Vms { lines, columns }, Colours::One);
            assert!((1..=2048).contains(&panel.rows) && (1..=2048).contains(&panel.columns));
        }
    }

    #[test]
    fn the_nearest_classic_colour() {
        for (number, colour) in (0..).zip(CLASSIC) {
            assert_eq!(nearest(colour), number);
        }
        assert_eq!(nearest([250, 10, 10]), 1);
        assert_eq!(nearest([10, 10, 10]), 0);
    }
}
