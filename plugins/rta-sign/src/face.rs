//! What each value looks like on a sign, and back (spec 039, A4 to A6).

use caudalis_plugin_sdk::Refused;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};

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

/// A stroke from one point to another, on a grid of 24 by 24. The interface draws the same ones.
type Stroke = [(f32, f32); 2];

impl Kind {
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
            ) => Ok(graphics(rows, columns, USUAL, 0, |_, _| false)),
            (
                Kind::Speed { rows, columns } | Kind::Lane { rows, columns },
                Some(Value::SpeedKmh(kmh)),
            ) => {
                if !(10..=130).contains(kmh) || kmh % 10 != 0 {
                    return Err(Refused(format!("the sign has no face for {kmh} km/h")));
                }
                Ok(number(*kmh, rows, columns))
            }
            (Kind::Lane { rows, columns }, Some(Value::Lane(state))) => {
                let (colour, strokes): (_, &[Stroke]) = match LaneState::try_from(*state) {
                    Ok(LaneState::Closed) => {
                        (RED, &[[(6., 6.), (18., 18.)], [(18., 6.), (6., 18.)]])
                    }
                    Ok(LaneState::Open) => (
                        GREEN,
                        &[
                            [(12., 4.), (12., 19.)],
                            [(6., 13.), (12., 19.)],
                            [(18., 13.), (12., 19.)],
                        ],
                    ),
                    Ok(LaneState::MergeLeft) => (
                        USUAL,
                        &[
                            [(18., 5.), (6., 18.)],
                            [(6., 9.), (6., 18.)],
                            [(15., 18.), (6., 18.)],
                        ],
                    ),
                    Ok(LaneState::MergeRight) => (
                        USUAL,
                        &[
                            [(6., 5.), (18., 18.)],
                            [(18., 9.), (18., 18.)],
                            [(9., 18.), (18., 18.)],
                        ],
                    ),
                    Ok(LaneState::Unspecified) | Err(_) => {
                        return Err(Refused(
                            "the sign has no face for this lane state".to_owned(),
                        ));
                    }
                };
                Ok(graphics(rows, columns, colour, 0, |row, column| {
                    strokes
                        .iter()
                        .any(|s| touches(s, row, column, rows, columns))
                }))
            }
            _ => Err(Refused("this kind of sign cannot show that".to_owned())),
        }
    }

    /// Every value of a sign that has only so many. A message sign has none but blank.
    pub(crate) fn values(self) -> Vec<OutputValue> {
        let speeds = (1..=13).map(|tens| Value::SpeedKmh(tens * 10).into());
        let states = [
            LaneState::Closed,
            LaneState::MergeLeft,
            LaneState::MergeRight,
            LaneState::Open,
        ];
        let states = states.map(|state| Value::Lane(state.into()).into());
        let mut values = vec![OutputValue::blank()];
        match self {
            Kind::Message { .. } => {}
            Kind::Speed { .. } => values.extend(speeds),
            Kind::Lane { .. } => values.extend(speeds.chain(states)),
        }
        values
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
        let words: Vec<_> = text.split_whitespace().collect();
        // Words that were broken at a line of their own accord look the same as words that had to be.
        let value = Value::Text(words.join(" ")).into();
        if is(&value) {
            return Some(value);
        }
        let lines = text.as_bytes().chunks(columns.into());
        let lines = lines.map(|line| String::from_utf8_lossy(line).trim().to_owned());
        let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
        let value = Value::Text(lines.join("\n")).into();
        is(&value).then_some(value)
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
    let mut laid: Vec<String> = Vec::new();
    for line in words.lines() {
        let mut current = String::new();
        for word in line.split_whitespace() {
            if !word.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(Refused(format!("the sign has no letters for {word:?}")));
            }
            if !current.is_empty() && current.len() + 1 + word.len() > columns {
                laid.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        laid.push(current);
    }
    laid.retain(|line| !line.is_empty());
    if laid.is_empty() {
        // The usual display of a message sign is no words at all. A frame needs one character.
        return Ok(b" ".to_vec());
    }
    if laid.len() > lines || laid.iter().any(|line| line.len() > columns) {
        let size = format!("{lines} lines of {columns} characters");
        return Err(Refused(format!("the text does not fit on {size}")));
    }
    laid.splice(0..0, vec![String::new(); (lines - laid.len()) / 2]);
    laid.resize(lines, String::new());
    let laid = laid.iter().map(|line| format!("{line:^columns$}"));
    Ok(laid.collect::<String>().into_bytes())
}

/// A frame with these pixels lit, the first of each eight in the lowest bit (3.6.3.12).
fn graphics(
    rows: u8,
    columns: u8,
    colour: u8,
    lanterns: u8,
    lit: impl Fn(u8, u8) -> bool,
) -> Picture {
    let all = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
    let all: Vec<_> = all.map(|(row, column)| lit(row, column)).collect();
    let bytes = all.chunks(8).map(|eight| {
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

/// Digits of 5 by 7 pixels, the left one in the highest of five bits.
const DIGITS: [[u8; 7]; 10] = [
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [31, 2, 4, 2, 1, 17, 14],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 30, 1, 1, 17, 14],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
];

/// As large as fits, in the middle.
fn number(kmh: u32, rows: u8, columns: u8) -> Picture {
    let digits: Vec<usize> = kmh.to_string().bytes().map(|b| (b - b'0').into()).collect();
    let (rows_, columns_) = (usize::from(rows), usize::from(columns));
    let width = digits.len() * 6 - 1;
    let scale = (columns_ / width).min(rows_ / 7).max(1);
    let (top, left) = (
        rows_.saturating_sub(7 * scale) / 2,
        columns_.saturating_sub(width * scale) / 2,
    );
    graphics(rows, columns, USUAL, RING, |row, column| {
        let at = |from: u8, start: usize| Some(usize::from(from).checked_sub(start)? / scale);
        let (Some(y), Some(x)) = (at(row, top), at(column, left)) else {
            return false;
        };
        let line = digits.get(x / 6).and_then(|digit| DIGITS[*digit].get(y));
        x % 6 < 5 && line.is_some_and(|line| line >> (4 - x % 6) & 1 == 1)
    })
}

/// Whether a stroke of the grid runs over this pixel, with the grid in the middle of the sign.
fn touches(stroke: &Stroke, row: u8, column: u8, rows: u8, columns: u8) -> bool {
    let scale = f32::from(rows.min(columns)) / 24.0;
    let place = |at: u8, of: u8| (f32::from(at) + 0.5 - f32::from(of) / 2.0) / scale + 12.0;
    let (x, y) = (place(column, columns), place(row, rows));
    let [(ax, ay), (bx, by)] = *stroke;
    let (dx, dy) = (bx - ax, by - ay);
    let along = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    let (nx, ny) = (ax + along * dx - x, ay + along * dy - y);
    nx * nx + ny * ny <= 1.5 * 1.5
}

#[cfg(test)]
mod tests {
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
