//! What speeds, crosses, arrows and words look like, for every driver of a sign that has to be told each pixel or line.
//! So a sign looks the same whatever protocol it speaks. Whoever approves the faces has to confirm them (specs 039 and 040).

use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};

use crate::Refused;

/// The colour of a face, apart from the ring around a speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    /// The one that the sign uses if nobody asks for another.
    Usual,
    /// A cross.
    Red,
    /// The arrow over an open lane.
    Green,
}

/// The lit pixels, row by row from the top left.
pub type Pixels = Vec<bool>;

/// A stroke from one point to another, on a grid of 24 by 24. The interface draws the same ones.
type Stroke = [(f32, f32); 2];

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

/// Every speed that has a face, and blank first.
pub fn speeds() -> Vec<OutputValue> {
    let speeds = (1..=13).map(|tens| Value::SpeedKmh(tens * 10).into());
    std::iter::once(OutputValue::blank())
        .chain(speeds)
        .collect()
}

/// Everything that a lane use sign shows: speeds, a cross and arrows, and blank first.
pub fn lanes() -> Vec<OutputValue> {
    let states = [
        LaneState::Closed,
        LaneState::MergeLeft,
        LaneState::MergeRight,
        LaneState::Open,
    ];
    let mut values = speeds();
    values.extend(states.map(|state| Value::Lane(state.into()).into()));
    values
}

/// The digits of a speed, in the middle and as large as they fit: `fits` says whether a width and a height do.
pub fn speed(
    kmh: u32,
    (rows, columns): (u16, u16),
    fits: impl Fn(usize, usize) -> bool,
) -> Result<Pixels, Refused> {
    if !(10..=130).contains(&kmh) || !kmh.is_multiple_of(10) {
        return Err(Refused(format!("the sign has no face for {kmh} km/h")));
    }
    let digits: Vec<usize> = kmh.to_string().bytes().map(|b| (b - b'0').into()).collect();
    let (rows, columns) = (usize::from(rows), usize::from(columns));
    let width = digits.len() * 6 - 1;
    let larger = (1..).take_while(|scale| fits(width * scale, 7 * scale));
    let scale = larger.last().unwrap_or(1);
    let top = rows.saturating_sub(7 * scale) / 2;
    let left = columns.saturating_sub(width * scale) / 2;
    let lit = |row: usize, column: usize| {
        let at = |from: usize, start| Some(from.checked_sub(start)? / scale);
        let (Some(y), Some(x)) = (at(row, top), at(column, left)) else {
            return false;
        };
        let line = digits.get(x / 6).and_then(|digit| DIGITS[*digit].get(y));
        x % 6 < 5 && line.is_some_and(|line| line >> (4 - x % 6) & 1 == 1)
    };
    let all = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
    Ok(all.map(|(row, column)| lit(row, column)).collect())
}

/// The cross or arrow over a lane.
pub fn lane(state: i32, (rows, columns): (u16, u16)) -> Result<(Colour, Pixels), Refused> {
    let (colour, strokes): (_, &[Stroke]) = match LaneState::try_from(state) {
        Ok(LaneState::Closed) => (
            Colour::Red,
            &[[(6., 6.), (18., 18.)], [(18., 6.), (6., 18.)]],
        ),
        Ok(LaneState::Open) => (
            Colour::Green,
            &[
                [(12., 4.), (12., 19.)],
                [(6., 13.), (12., 19.)],
                [(18., 13.), (12., 19.)],
            ],
        ),
        Ok(LaneState::MergeLeft) => (
            Colour::Usual,
            &[
                [(18., 5.), (6., 18.)],
                [(6., 9.), (6., 18.)],
                [(15., 18.), (6., 18.)],
            ],
        ),
        Ok(LaneState::MergeRight) => (
            Colour::Usual,
            &[
                [(6., 5.), (18., 18.)],
                [(18., 9.), (18., 18.)],
                [(9., 18.), (18., 18.)],
            ],
        ),
        Ok(LaneState::Unspecified) | Err(_) => {
            let reason = "the sign has no face for this lane state";
            return Err(Refused(reason.to_owned()));
        }
    };
    let all = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
    let lit = |(row, column)| {
        let mut strokes = strokes.iter();
        strokes.any(|stroke| touches(stroke, row, column, rows, columns))
    };
    Ok((colour, all.map(lit).collect()))
}

/// Whether a stroke of the grid runs over this pixel, with the grid in the middle of the sign.
fn touches(stroke: &Stroke, row: u16, column: u16, rows: u16, columns: u16) -> bool {
    let scale = f32::from(rows.min(columns)) / 24.0;
    let place = |at: u16, of: u16| (f32::from(at) + 0.5 - f32::from(of) / 2.0) / scale + 12.0;
    let (x, y) = (place(column, columns), place(row, rows));
    let [(ax, ay), (bx, by)] = *stroke;
    let (dx, dy) = (bx - ax, by - ay);
    let along = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    let (nx, ny) = (ax + along * dx - x, ay + along * dy - y);
    nx * nx + ny * ny <= 1.5 * 1.5
}

/// Puts words on the lines of a sign, without blanks at the ends of a line and without empty lines. No words are no lines.
pub fn lines(words: &str, lines: usize, columns: usize) -> Result<Vec<String>, Refused> {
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
    if laid.len() > lines || laid.iter().any(|line| line.len() > columns) {
        let size = format!("{lines} lines of {columns} characters");
        return Err(Refused(format!("the text does not fit on {size}")));
    }
    Ok(laid)
}

/// The words that are on these lines. `looks_so` says whether a value looks like what is on the sign.
pub fn words(lines: &[String], looks_so: impl Fn(&OutputValue) -> bool) -> Option<OutputValue> {
    // Words that were broken at a line of their own accord look the same as words that had to be.
    let ways = [" ", "\n"].map(|between| Value::Text(lines.join(between)).into());
    ways.into_iter().find(looks_so)
}
