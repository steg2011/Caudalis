use crate::codes::{Refusal, mi};
use crate::crc::crc16;
use crate::face::{Annulus, Lanterns};
use crate::font;
use crate::model::{Model, colour};

/// The fonts of 3.6.3.11 that all our signs have: the default one and fixed width.
const LAST_FONT: u8 = 1;

/// A stored frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub revision: u8,
    colour: u8,
    pub annulus: Annulus,
    pub lanterns: Lanterns,
    picture: Picture,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Picture {
    Text {
        font: u8,
        characters: Vec<u8>,
    },
    Graphics {
        rows: u16,
        columns: u16,
        bits: Vec<u8>,
        /// It came in the high resolution message, which has a colour system more.
        high_resolution: bool,
    },
}

/// Takes the message CRC off a message with at least `least` other bytes.
fn unsealed(message: &[u8], least: usize) -> Result<&[u8], Refusal> {
    let (body, crc) = message.split_last_chunk::<2>().ok_or(Refusal::Length)?;
    if body.len() < least {
        return Err(Refusal::Length);
    }
    if u16::from_be_bytes(*crc) != crc16(body.iter().copied()) {
        return Err(Refusal::Checksum);
    }
    Ok(body)
}

/// The conspicuity byte. The document leaves the upper three bits open, so they are not read.
fn conspicuity(byte: u8) -> Result<(Annulus, Lanterns), Refusal> {
    let annulus = match byte >> 3 & 3 {
        0 => Annulus::Off,
        1 => Annulus::Flashing,
        2 => Annulus::On,
        _ => return Err(Refusal::Conspicuity),
    };
    let lanterns = match byte & 7 {
        0 => Lanterns::Off,
        1 => Lanterns::UpDown,
        2 => Lanterns::LeftRight,
        3 => Lanterns::WigWag,
        4 => Lanterns::AllFlash,
        5 => Lanterns::AllOn,
        _ => return Err(Refusal::Conspicuity),
    };
    Ok((annulus, lanterns))
}

impl Frame {
    /// Reads one of the three messages that set a frame (3.6.3.11, 3.6.3.12 and 3.6.3.30) and
    /// returns the number of the frame too. Whether a sign can show it, [`Frame::fits`] says.
    pub fn read(message: &[u8]) -> Result<(u8, Self), Refusal> {
        let (id, revision, colour, devices, picture) = match message.first() {
            Some(&mi::SET_TEXT_FRAME) => {
                let [
                    _,
                    id,
                    revision,
                    font,
                    colour,
                    devices,
                    count,
                    characters @ ..,
                ] = unsealed(message, 7)?
                else {
                    return Err(Refusal::Length);
                };
                if usize::from(*count) != characters.len() {
                    return Err(Refusal::Length);
                }
                let (font, characters) = (*font, characters.to_vec());
                let picture = Picture::Text { font, characters };
                (*id, *revision, *colour, *devices, picture)
            }
            Some(&mi::SET_GRAPHICS_FRAME) => {
                let [
                    _,
                    id,
                    revision,
                    rows,
                    columns,
                    colour,
                    devices,
                    l1,
                    l0,
                    bits @ ..,
                ] = unsealed(message, 9)?
                else {
                    return Err(Refusal::Length);
                };
                if usize::from(u16::from_be_bytes([*l1, *l0])) != bits.len() {
                    return Err(Refusal::Length);
                }
                let picture = Picture::Graphics {
                    rows: (*rows).into(),
                    columns: (*columns).into(),
                    bits: bits.to_vec(),
                    high_resolution: false,
                };
                (*id, *revision, *colour, *devices, picture)
            }
            Some(&mi::SET_HIGH_RESOLUTION_FRAME) => {
                let [
                    _,
                    id,
                    revision,
                    r1,
                    r0,
                    c1,
                    c0,
                    colour,
                    devices,
                    l3,
                    l2,
                    l1,
                    l0,
                    bits @ ..,
                ] = unsealed(message, 13)?
                else {
                    return Err(Refusal::Length);
                };
                if usize::try_from(u32::from_be_bytes([*l3, *l2, *l1, *l0])) != Ok(bits.len()) {
                    return Err(Refusal::Length);
                }
                let picture = Picture::Graphics {
                    rows: u16::from_be_bytes([*r1, *r0]),
                    columns: u16::from_be_bytes([*c1, *c0]),
                    bits: bits.to_vec(),
                    high_resolution: true,
                };
                (*id, *revision, *colour, *devices, picture)
            }
            _ => return Err(Refusal::UnknownCode),
        };
        // Frame 0 cannot be set. The document has no error code for that.
        if id == 0 {
            return Err(Refusal::Syntax);
        }
        let (annulus, lanterns) = conspicuity(devices)?;
        let frame = Self {
            revision,
            colour,
            annulus,
            lanterns,
            picture,
        };
        Ok((id, frame))
    }

    /// Whether a sign can show it, and if not, why.
    pub fn fits(&self, model: Model) -> Result<(), Refusal> {
        match &self.picture {
            Picture::Text { font, characters } => {
                if *font > LAST_FONT {
                    return Err(Refusal::Font);
                }
                self.one_colour_fits(model)?;
                self.devices_fit(model)?;
                // Control characters are ASCII, but no sign can show them.
                if !characters.iter().all(|byte| matches!(byte, b' '..=b'~')) {
                    return Err(Refusal::NotAscii);
                }
                let (lines, columns) = model.characters();
                match characters.len() {
                    0 => Err(Refusal::TooSmall),
                    count if count > usize::from(lines) * usize::from(columns) => {
                        Err(Refusal::TooLarge)
                    }
                    _ => Ok(()),
                }
            }
            Picture::Graphics {
                rows,
                columns,
                bits,
                high_resolution,
            } => {
                // A text sign has text frames only (3.6.3.29).
                if model.is_text() {
                    return Err(Refusal::NotSupported);
                }
                let (sign_rows, sign_columns) = model.size();
                if (*rows, *columns) != (sign_rows.into(), sign_columns.into()) {
                    return Err(Refusal::SizeMismatch);
                }
                match self.colour {
                    colour::MULTIPLE if model.has_colours() => {}
                    colour::MULTIPLE => return Err(Refusal::ColourDepth),
                    colour::RGB if *high_resolution => return Err(Refusal::ColourDepth),
                    _ => self.one_colour_fits(model)?,
                }
                self.devices_fit(model)?;
                let pixels = usize::from(*rows) * usize::from(*columns);
                let in_byte = self.pixels_in_byte();
                let needed = pixels.div_ceil(in_byte);
                // Error 20 hex, an incomplete colour frame, could be meant for a short frame
                // of multiple colours. But 17 hex says exactly what is wrong for both.
                if bits.is_empty() || bits.len() < needed {
                    return Err(Refusal::TooSmall);
                }
                if bits.len() > needed {
                    return Err(Refusal::TooLarge);
                }
                if (pixels..needed * in_byte).any(|index| self.pixel(bits, index) != 0) {
                    return Err(Refusal::Syntax);
                }
                if (0..pixels).any(|index| self.pixel(bits, index) > colour::LAST) {
                    return Err(Refusal::Colour);
                }
                Ok(())
            }
        }
    }

    fn one_colour_fits(&self, model: Model) -> Result<(), Refusal> {
        let any = model.has_colours() && self.colour <= colour::LAST;
        if any || self.colour == colour::DEFAULT || self.colour == model.own_colour() {
            Ok(())
        } else {
            Err(Refusal::Colour)
        }
    }

    fn devices_fit(&self, model: Model) -> Result<(), Refusal> {
        let missing = if model.is_text() {
            self.annulus != Annulus::Off
        } else {
            self.lanterns != Lanterns::Off
        };
        if missing {
            Err(Refusal::Conspicuity)
        } else {
            Ok(())
        }
    }

    fn pixels_in_byte(&self) -> usize {
        if self.colour == colour::MULTIPLE {
            2
        } else {
            8
        }
    }

    /// The value of a pixel in the data: a colour, or 0 or 1. The first pixel is in the lowest
    /// bits.
    fn pixel(&self, bits: &[u8], index: usize) -> u8 {
        let in_byte = self.pixels_in_byte();
        let width = 8 / in_byte;
        let byte = bits.get(index / in_byte).copied().unwrap_or(0);
        byte >> (index % in_byte * width) & ((1 << width) - 1)
    }

    /// The characters of a text frame.
    pub fn text(&self) -> &[u8] {
        match &self.picture {
            Picture::Text { characters, .. } => characters,
            Picture::Graphics { .. } => &[],
        }
    }

    /// Lights the pixels of this frame on top of those that are lit already.
    pub fn draw(&self, model: Model, pixels: &mut [u8]) {
        let (_, columns) = model.size();
        let columns = usize::from(columns);
        let shade = |value| match (value, self.colour) {
            (0, _) => 0,
            (value, colour::MULTIPLE) => value,
            (_, colour::DEFAULT) => model.own_colour(),
            (_, colour) => colour,
        };
        for (index, pixel) in pixels.iter_mut().enumerate() {
            let value = match &self.picture {
                Picture::Graphics { bits, .. } => self.pixel(bits, index),
                Picture::Text { characters, .. } => {
                    let (row, column) = (index / columns, index % columns);
                    u8::from(text_pixel(model, characters, row, column))
                }
            };
            if value != 0 {
                *pixel = shade(value);
            }
        }
    }
}

/// Whether text lights a pixel of a graphics sign. The characters fill the lines from the top
/// left, one after another.
fn text_pixel(model: Model, characters: &[u8], row: usize, column: usize) -> bool {
    let (_, across) = model.characters();
    let (cell_row, cell_column) = (font::HEIGHT + 2, font::WIDTH + 2);
    let at = column / cell_column;
    at < usize::from(across)
        && characters
            .get(row / cell_row * usize::from(across) + at)
            .is_some_and(|character| font::lit(*character, row % cell_row, column % cell_column))
}
