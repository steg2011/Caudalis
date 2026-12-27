//! What each value looks like on a sign, and back (spec 040, A3 and A4).

use caudalis_plugin_sdk::Refused;
use caudalis_plugin_sdk::faces::{self, Colour};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;

use crate::checksum::checksum;

/// A sign and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A variable speed sign, in pixels.
    Speed {
        /// Rows of pixels.
        rows: u16,
        /// Columns of pixels.
        columns: u16,
    },
    /// A lane use sign, in pixels.
    Lane {
        /// Rows of pixels.
        rows: u16,
        /// Columns of pixels.
        columns: u16,
    },
    /// A variable message sign, in characters of its usual font.
    Message {
        /// Lines of text.
        lines: u16,
        /// Characters on a line.
        columns: u16,
    },
}

/// The classic colours (5.5.22).
const BLACK: u8 = 0;
const RED: u8 = 1;
const GREEN: u8 = 3;
const WHITE: u8 = 7;

/// How a sign wants its pixels (5.5.22, 5.12.6.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scheme {
    Classic,
    Full,
}

impl Scheme {
    pub fn number(self) -> u8 {
        match self {
            Scheme::Classic => 3,
            Scheme::Full => 4,
        }
    }
}

/// What a message has the sign show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Picture {
    Blank,
    /// Lines of text.
    Text(Vec<String>),
    /// A classic colour for each pixel, as large as the sign.
    Pixels(Vec<u8>),
}

/// In the middle of the sign both ways (6.4.10, 6.4.11).
const MIDDLE: &str = "[jp3][jl3]";
const NEW_LINE: &str = "[nl]";

impl Kind {
    /// Rows and columns, and whether these are characters.
    pub(crate) fn extent(self) -> (u32, u32, bool) {
        match self {
            Kind::Speed { rows, columns } | Kind::Lane { rows, columns } => {
                (rows.into(), columns.into(), false)
            }
            Kind::Message { lines, columns } => (lines.into(), columns.into(), true),
        }
    }

    /// The size in pixels, of a sign whose pixels the driver draws.
    pub(crate) fn size(self) -> Option<(u16, u16)> {
        match self {
            Kind::Speed { rows, columns } | Kind::Lane { rows, columns } => Some((rows, columns)),
            Kind::Message { .. } => None,
        }
    }

    /// Whether every face fits on a sign of this size.
    pub(crate) fn fits(self) -> Result<(), &'static str> {
        match self {
            Kind::Speed { rows, columns } | Kind::Lane { rows, columns } => {
                // The height of a graphic is one byte (5.12.6.4).
                if !(24..=255).contains(&rows) || !(24..=255).contains(&columns) {
                    return Err("three digits in a ring need 24 to 255 rows and columns of pixels");
                }
            }
            Kind::Message { lines, columns } => {
                if !(1..=20).contains(&lines) || !(1..=100).contains(&columns) {
                    return Err("a message sign has 1 to 20 lines of 1 to 100 characters");
                }
            }
        }
        Ok(())
    }

    /// What a sign shows for a value.
    pub(crate) fn draw(self, value: &OutputValue) -> Result<Picture, Refused> {
        match (self, &value.value) {
            (_, None) => Err(Refused("there is no value to show".to_owned())),
            (_, Some(Value::Blank(_))) => Ok(Picture::Blank),
            (Kind::Message { lines, columns }, Some(Value::Text(words))) => {
                let lines = faces::lines(words, lines.into(), columns.into())?;
                // The usual display of a message sign is no words at all.
                Ok(if lines.is_empty() {
                    Picture::Blank
                } else {
                    Picture::Text(lines)
                })
            }
            (
                Kind::Speed { rows, columns } | Kind::Lane { rows, columns },
                Some(Value::SpeedKmh(kmh)),
            ) => {
                let ring = Ring::of(rows, columns);
                let lit = faces::speed(*kmh, (rows, columns), |width, height| {
                    ring.has_room_for(width, height)
                })?;
                Ok(ring.around(&lit))
            }
            (Kind::Lane { rows, columns }, Some(Value::Lane(state))) => {
                let (colour, lit) = faces::lane(*state, (rows, columns))?;
                let colour = match colour {
                    Colour::Usual => WHITE,
                    Colour::Red => RED,
                    Colour::Green => GREEN,
                };
                let pixels = lit.iter().map(|lit| if *lit { colour } else { BLACK });
                Ok(Picture::Pixels(pixels.collect()))
            }
            _ => Err(Refused("this kind of sign cannot show that".to_owned())),
        }
    }

    /// Every value of a sign that has only so many. A message sign has none but blank.
    pub(crate) fn values(self) -> Vec<OutputValue> {
        match self {
            Kind::Message { .. } => vec![OutputValue::blank()],
            Kind::Speed { .. } => faces::speeds(),
            Kind::Lane { .. } => faces::lanes(),
        }
    }

    /// The words of a message in MULTI. `None` if the driver would not have written it.
    pub(crate) fn read(self, message: &str) -> Option<OutputValue> {
        if message.is_empty() {
            return Some(OutputValue::blank());
        }
        let mut rest = message.strip_prefix(MIDDLE)?;
        let mut lines = vec![String::new()];
        while let Some(character) = rest.chars().next() {
            let mut length = character.len_utf8();
            // Before a tag, because `[[nl]]` is text.
            if rest.starts_with("[[") || rest.starts_with("]]") {
                length = 2;
            } else if rest.starts_with(NEW_LINE) {
                lines.push(String::new());
                rest = rest.get(NEW_LINE.len()..)?;
                continue;
            }
            lines.last_mut()?.push(character);
            rest = rest.get(length..)?;
        }
        let is = |value: &OutputValue| match self.draw(value) {
            Ok(Picture::Text(lines)) => in_multi(&lines) == message,
            _ => false,
        };
        faces::words(&lines, is)
    }
}

/// Lines of text in MULTI (6).
pub(crate) fn in_multi(lines: &[String]) -> String {
    // A bracket of the text is written twice (6.2.1).
    let lines = lines
        .iter()
        .map(|line| line.replace('[', "[[").replace(']', "]]"));
    format!("{MIDDLE}{}", lines.collect::<Vec<_>>().join(NEW_LINE))
}

/// The red ring around a speed, as large as the sign.
struct Ring {
    rows: u16,
    columns: u16,
    outside: f32,
    inside: f32,
}

impl Ring {
    fn of(rows: u16, columns: u16) -> Self {
        let outside = f32::from(rows.min(columns)) / 2.0;
        Self {
            rows,
            columns,
            outside,
            inside: outside * 0.84,
        }
    }

    /// Whether the corners stay clear of it.
    fn has_room_for(&self, width: usize, height: usize) -> bool {
        let half = |length: usize| u16::try_from(length).map_or(f32::MAX, |l| f32::from(l) / 2.0);
        let room = self.inside - 0.5;
        half(width) * half(width) + half(height) * half(height) <= room * room
    }

    fn around(&self, lit: &[bool]) -> Picture {
        let (rows, columns) = (self.rows, self.columns);
        let all = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
        let away = |at: u16, of: u16| f32::from(at) + 0.5 - f32::from(of) / 2.0;
        let pixels = all.zip(lit).map(|((row, column), lit)| {
            let (y, x) = (away(row, rows), away(column, columns));
            let from_middle = x * x + y * y;
            if *lit {
                WHITE
            } else if from_middle <= self.outside * self.outside
                && from_middle >= self.inside * self.inside
            {
                RED
            } else {
                BLACK
            }
        });
        Picture::Pixels(pixels.collect())
    }
}

/// A picture as a sign stores it (5.12.6).
pub(crate) struct Graphic {
    pub rows: u16,
    pub columns: u16,
    pub scheme: Scheme,
    pub pixels: Vec<u8>,
}

impl Graphic {
    pub fn new((rows, columns): (u16, u16), scheme: Scheme, pixels: &[u8]) -> Self {
        let pixels = match scheme {
            Scheme::Classic => pixels.to_vec(),
            Scheme::Full => {
                let full = pixels.iter().flat_map(|colour| match *colour {
                    RED => [0, 0, 0xFF],
                    GREEN => [0, 0xFF, 0],
                    WHITE => [0xFF; 3],
                    _ => [0; 3],
                });
                full.collect()
            }
        };
        Self {
            rows,
            columns,
            scheme,
            pixels,
        }
    }

    /// The colour that would let the message below shine through, if the driver used that (5.12.6.9).
    pub fn transparent(&self) -> Vec<u8> {
        match self.scheme {
            Scheme::Classic => vec![0],
            Scheme::Full => vec![0; 3],
        }
    }

    /// The number by which a sign tells that it has this picture, and not another (5.12.6.7).
    pub fn checksum(&self, number: u8) -> u16 {
        let head = std::iter::once(number)
            .chain(self.rows.to_be_bytes())
            .chain(self.columns.to_be_bytes())
            .chain([self.scheme.number(), 0, 0, 0, 0]);
        checksum(head.chain(self.pixels.iter().copied()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use caudalis_proto::field::LaneState;

    use super::*;

    const MESSAGE: Kind = Kind::Message {
        lines: 3,
        columns: 12,
    };

    fn words(text: &str) -> OutputValue {
        Value::Text(text.to_owned()).into()
    }

    #[test]
    fn faces_differ() {
        for (rows, columns) in [(24, 24), (48, 48), (64, 40), (255, 255)] {
            let kind = Kind::Lane { rows, columns };
            kind.fits().unwrap();
            let faces = kind.values();
            let count = faces.len();
            let faces = faces.iter().map(|value| match kind.draw(value).unwrap() {
                Picture::Pixels(pixels) => pixels,
                Picture::Blank => Vec::new(),
                Picture::Text(_) => panic!("text on a lane sign"),
            });
            assert_eq!(faces.collect::<BTreeSet<_>>().len(), count);
        }
    }

    /// A digit that runs into the ring could be read as another one.
    #[test]
    fn digits_stay_clear_of_the_ring() {
        for (rows, columns) in [(24, 24), (32, 40), (48, 48), (96, 96)] {
            for kmh in [10, 40, 80, 100, 130] {
                let kind = Kind::Speed { rows, columns };
                let Ok(Picture::Pixels(pixels)) = kind.draw(&Value::SpeedKmh(kmh).into()) else {
                    panic!("{kmh}");
                };
                let at = |row: usize, column: usize| pixels[row * usize::from(columns) + column];
                let mut digits = 0;
                for row in 1..usize::from(rows) - 1 {
                    for column in 1..usize::from(columns) - 1 {
                        if at(row, column) != WHITE {
                            continue;
                        }
                        digits += 1;
                        let around = [
                            at(row - 1, column),
                            at(row + 1, column),
                            at(row, column - 1),
                            at(row, column + 1),
                        ];
                        assert!(!around.contains(&RED), "{kmh} on {rows} by {columns}");
                    }
                }
                assert!(digits > 0);
            }
        }
    }

    #[test]
    fn words_go_on_lines() {
        let multi = |text| match MESSAGE.draw(&words(text)) {
            Ok(Picture::Text(lines)) => in_multi(&lines),
            other => panic!("{other:?}"),
        };
        assert_eq!(multi("COLLISION AHEAD"), "[jp3][jl3]COLLISION[nl]AHEAD");
        assert_eq!(multi("A [B]"), "[jp3][jl3]A [[B]]");
        for text in [
            "COLLISION AHEAD EXIT NOW",
            "QUEUE\nAHEAD",
            "A [B] [",
            "[nl]",
        ] {
            assert_eq!(MESSAGE.read(&multi(text)), Some(words(text)), "{text:?}");
        }
        for other in ["COLLISION", "[jp3][jl3]", "[jp3][jl3]TWO  BLANKS", "[g1]"] {
            assert_eq!(MESSAGE.read(other), None, "{other:?}");
        }
        assert_eq!(MESSAGE.read(""), Some(OutputValue::blank()));
        assert_eq!(MESSAGE.draw(&words(" \n ")), Ok(Picture::Blank));
    }

    #[test]
    fn what_no_sign_can_show_is_refused() {
        for text in ["A WORD THAT-DOES-NOT-FIT", "1\n2\n3\n4", "CAFÉ", "\u{7}"] {
            assert!(MESSAGE.draw(&words(text)).is_err(), "{text:?}");
        }
        let speed = Kind::Speed {
            rows: 48,
            columns: 48,
        };
        for value in [
            Value::SpeedKmh(55),
            Value::SpeedKmh(140),
            Value::Lane(LaneState::Closed.into()),
            Value::Text("60".to_owned()),
        ] {
            assert!(speed.draw(&value.into()).is_err());
        }
    }
}
