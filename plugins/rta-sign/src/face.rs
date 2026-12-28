//! What each value looks like on a sign, and back (spec 039, A4 to A6).

use caudalis_plugin_sdk::Refused;
use caudalis_plugin_sdk::faces::{self, Colour};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;

use crate::message::Picture;

/// A sign and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A variable speed sign, in pixels.
    Speed {
        /// Rows of pixels.
        rows: u8,
        /// Columns of pixels.
        columns: u8,
    },
    /// A lane use sign, in pixels.
    Lane {
        /// Rows of pixels.
        rows: u8,
        /// Columns of pixels.
        columns: u8,
    },
    /// A variable message sign, in characters.
    Message {
        /// Lines of text.
        lines: u8,
        /// Characters on a line.
        columns: u8,
    },
}

const USUAL: u8 = 0;
const RED: u8 = 1;
const GREEN: u8 = 3;
/// The red ring around a speed is on, and the lanterns are off.
const RING: u8 = 0b0001_0000;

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

    /// Whether every face fits on a sign of this size, and in one frame.
    pub(crate) fn fits(self) -> Result<(), &'static str> {
        match self {
            Kind::Speed { rows, columns } | Kind::Lane { rows, columns } => {
                if rows < 7 || columns < 17 {
                    return Err("three digits need 7 rows and 17 columns of pixels at least");
                }
            }
            Kind::Message { lines, columns } => {
                if !(1..=255).contains(&(u16::from(lines) * u16::from(columns))) {
                    return Err("a frame has 1 to 255 characters");
                }
            }
        }
        Ok(())
    }

    /// What a sign shows for a value.
    pub(crate) fn draw(self, value: &OutputValue) -> Result<Picture, Refused> {
        match (self, &value.value) {
            (_, None) => Err(Refused("there is no value to show".to_owned())),
            (Kind::Message { .. }, Some(Value::Blank(_))) => Ok(text(b" ".to_vec())),
            (Kind::Message { lines, columns }, Some(Value::Text(words))) => {
                lay_out(words, lines.into(), columns.into()).map(text)
            }
            (
                Kind::Speed { rows, columns } | Kind::Lane { rows, columns },
                Some(Value::Blank(_)),
            ) => Ok(graphics(
                rows,
                columns,
                USUAL,
                0,
                &vec![false; usize::from(rows) * usize::from(columns)],
            )),
            (
                Kind::Speed { rows, columns } | Kind::Lane { rows, columns },
                Some(Value::SpeedKmh(kmh)),
            ) => {
                let size = (rows.into(), columns.into());
                let fits = |width, height| width <= columns.into() && height <= rows.into();
                let lit = faces::speed(*kmh, size, fits)?;
                Ok(graphics(rows, columns, USUAL, RING, &lit))
            }
            (Kind::Lane { rows, columns }, Some(Value::Lane(state))) => {
                let (colour, lit) = faces::lane(*state, (rows.into(), columns.into()))?;
                let colour = match colour {
                    Colour::Usual => USUAL,
                    Colour::Red => RED,
                    Colour::Green => GREEN,
                };
                Ok(graphics(rows, columns, colour, 0, &lit))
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

    /// The value that looks like this. `None` if the driver would not have drawn it.
    pub(crate) fn read(self, picture: &Picture) -> Option<OutputValue> {
        let is = |value: &OutputValue| self.draw(value).as_ref() == Ok(picture);
        if let Some(value) = self.values().into_iter().find(is) {
            return Some(value);
        }
        let (Kind::Message { columns, .. }, Picture::Text { text, .. }) = (self, picture) else {
            return None;
        };
        let text = str::from_utf8(text).ok()?;
        let lines = text.as_bytes().chunks(columns.into());
        let lines = lines.map(|line| String::from_utf8_lossy(line).trim().to_owned());
        let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        faces::words(&lines, is)
    }
}

fn text(text: Vec<u8>) -> Picture {
    Picture::Text {
        font: 0,
        colour: USUAL,
        lanterns: 0,
        text,
    }
}

/// Fills the lines with words, each line in the middle, and the lines in the middle of the sign.
fn lay_out(words: &str, lines: usize, columns: usize) -> Result<Vec<u8>, Refused> {
    let mut laid = faces::lines(words, lines, columns)?;
    if laid.is_empty() {
        // The usual display of a message sign is no words at all. A frame needs one character.
        return Ok(b" ".to_vec());
    }
    laid.splice(0..0, vec![String::new(); (lines - laid.len()) / 2]);
    laid.resize(lines, String::new());
    let laid = laid.iter().map(|line| format!("{line:^columns$}"));
    Ok(laid.collect::<String>().into_bytes())
}

/// A frame with these pixels lit, the first of each eight in the lowest bit (3.6.3.12).
fn graphics(rows: u8, columns: u8, colour: u8, lanterns: u8, lit: &[bool]) -> Picture {
    let bytes = lit.chunks(8).map(|eight| {
        let bits = eight.iter().rev();
        bits.fold(0, |byte, lit| byte << 1 | u8::from(*lit))
    });
    Picture::Graphics {
        rows,
        columns,
        colour,
        lanterns,
        pixels: bytes.collect(),
    }
}

#[cfg(test)]
mod tests {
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
    fn faces_differ_and_can_be_read() {
        for (rows, columns) in [(7, 17), (48, 48), (64, 40), (255, 255)] {
            for kind in [Kind::Speed { rows, columns }, Kind::Lane { rows, columns }] {
                kind.fits().unwrap();
                for value in kind.values() {
                    let picture = kind.draw(&value).unwrap();
                    assert_eq!(kind.read(&picture), Some(value), "{rows} by {columns}");
                }
            }
        }
    }

    #[test]
    fn words_go_on_lines() {
        let laid = |text| match MESSAGE.draw(&words(text)) {
            Ok(Picture::Text { text, .. }) => String::from_utf8(text).unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(laid("CRASH"), format!("{:12}{:^12}{:12}", "", "CRASH", ""));
        let two = format!("{:^12}{:^12}{:12}", "COLLISION", "AHEAD", "");
        assert_eq!(laid("COLLISION AHEAD"), two);
        assert_eq!(laid("COLLISION\nAHEAD"), two);
        for (text, back) in [
            ("COLLISION AHEAD EXIT NOW", "COLLISION AHEAD EXIT NOW"),
            ("QUEUE\nAHEAD", "QUEUE\nAHEAD"),
            ("  TWO  BLANKS ", "TWO BLANKS"),
        ] {
            let picture = MESSAGE.draw(&words(text)).unwrap();
            assert_eq!(MESSAGE.read(&picture), Some(words(back)));
        }
    }

    #[test]
    fn no_words_are_blank() {
        let blank = MESSAGE.draw(&OutputValue::blank());
        assert_eq!(MESSAGE.draw(&words("")), blank);
        assert_eq!(MESSAGE.draw(&words(" \n ")), blank);
        assert_eq!(MESSAGE.read(&blank.unwrap()), Some(OutputValue::blank()));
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
            Value::SpeedKmh(0),
            Value::SpeedKmh(140),
            Value::Lane(LaneState::Closed.into()),
            Value::Text("60".to_owned()),
        ] {
            assert!(speed.draw(&value.into()).is_err());
        }
        assert!(MESSAGE.draw(&Value::SpeedKmh(60).into()).is_err());
    }
}
