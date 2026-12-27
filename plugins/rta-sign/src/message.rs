//! The application messages that the driver uses (TSI-SP-003 5.0, 3.6.3).

use crate::packet::crc;

pub(crate) const REJECT: u8 = 0x00;
pub(crate) const DONE: u8 = 0x01;
pub(crate) const START: u8 = 0x02;
pub(crate) const SEED: u8 = 0x03;
pub(crate) const PASSWORD: u8 = 0x04;
pub(crate) const POLL: u8 = 0x05;
pub(crate) const STATUS: u8 = 0x06;
pub(crate) const TEXT: u8 = 0x0A;
pub(crate) const GRAPHICS: u8 = 0x0B;
pub(crate) const DISPLAY: u8 = 0x0E;
pub(crate) const DETAILED: u8 = 0x1D;
pub(crate) const FETCH: u8 = 0x17;

/// What a stored frame has the sign show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Picture {
    /// 3.6.3.11.
    Text {
        font: u8,
        colour: u8,
        lanterns: u8,
        text: Vec<u8>,
    },
    /// 3.6.3.12, one bit for each pixel.
    Graphics {
        rows: u8,
        columns: u8,
        colour: u8,
        lanterns: u8,
        pixels: Vec<u8>,
    },
}

impl Picture {
    /// The revision that the driver gives a frame: a different one for different pictures, nearly always. So a
    /// status tells that somebody else has changed the frame.
    pub fn revision(&self) -> u8 {
        // The message ends with its own checksum, and that is the number: taken over the message and the
        // checksum together it is 0 for every picture. Never 0, which a frame has that nobody has set.
        let message = set_frame(0, 0, self);
        message.last().copied().unwrap_or(0).max(1)
    }
}

/// Stores a frame.
pub(crate) fn set_frame(frame: u8, revision: u8, picture: &Picture) -> Vec<u8> {
    let mut message = match picture {
        Picture::Text {
            font,
            colour,
            lanterns,
            text,
        } => {
            // The driver's configuration allows no longer ones.
            let length = u8::try_from(text.len()).unwrap_or(u8::MAX);
            let mut message = vec![TEXT, frame, revision, *font, *colour, *lanterns, length];
            message.extend(text);
            message
        }
        Picture::Graphics {
            rows,
            columns,
            colour,
            lanterns,
            pixels,
        } => {
            let length = u16::try_from(pixels.len()).unwrap_or(u16::MAX);
            let head = [GRAPHICS, frame, revision, *rows, *columns, *colour];
            let mut message = head.to_vec();
            message.push(*lanterns);
            message.extend(length.to_be_bytes());
            message.extend(pixels);
            message
        }
    };
    let crc = crc(&message);
    message.extend(crc.to_be_bytes());
    message
}

/// Reads a stored frame: its number, its revision and what it shows.
pub(crate) fn stored(message: &[u8]) -> Option<(u8, u8, Picture)> {
    let (body, sum) = message.split_last_chunk::<2>()?;
    if *sum != crc(body).to_be_bytes() {
        return None;
    }
    match *body {
        [
            TEXT,
            frame,
            revision,
            font,
            colour,
            lanterns,
            length,
            ref text @ ..,
        ] if text.len() == usize::from(length) => {
            let text = text.to_vec();
            let picture = Picture::Text {
                font,
                colour,
                lanterns,
                text,
            };
            Some((frame, revision, picture))
        }
        [
            GRAPHICS,
            frame,
            revision,
            rows,
            columns,
            colour,
            lanterns,
            high,
            low,
            ref pixels @ ..,
        ] if pixels.len() == usize::from(u16::from_be_bytes([high, low])) => {
            let pixels = pixels.to_vec();
            let picture = Picture::Graphics {
                rows,
                columns,
                colour,
                lanterns,
                pixels,
            };
            Some((frame, revision, picture))
        }
        _ => None,
    }
}

/// What a controller says of itself (3.6.3.7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub online: bool,
    /// The fault of the controller.
    pub fault: u8,
    pub signs: Vec<SignStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SignStatus {
    pub sign: u8,
    pub fault: u8,
    pub enabled: bool,
    /// The frame on display and its revision.
    pub frame: (u8, u8),
    /// Not zero if a message or a plan of the controller is on display.
    pub message: u8,
    pub plan: u8,
}

impl SignStatus {
    /// The frame that somebody has asked for, if the sign shows one.
    pub fn shows(&self) -> Option<(u8, u8)> {
        let one = self.frame.0 != 0 && (self.message, self.plan) == (0, 0);
        one.then_some(self.frame)
    }
}

pub(crate) fn status(message: &[u8]) -> Option<Status> {
    let (head, signs) = message.split_first_chunk::<14>()?;
    let (signs, []) = signs.as_chunks::<9>() else {
        return None;
    };
    if head[0] != STATUS || signs.len() != usize::from(head[13]) {
        return None;
    }
    let signs = signs.iter().map(|s| SignStatus {
        sign: s[0],
        fault: s[1],
        enabled: s[2] == 1,
        frame: (s[3], s[4]),
        message: s[5],
        plan: s[7],
    });
    Some(Status {
        online: head[1] == 1,
        fault: head[12],
        signs: signs.collect(),
    })
}

/// The password for a seed (3.4.1).
pub(crate) fn password(seed: u8, seed_offset: u8, password_offset: u16) -> u16 {
    let start = u16::from(seed.wrapping_add(seed_offset));
    let mixed = (0..16).fold(start, |word, _| {
        let bit = (word >> 5 ^ word >> 7 ^ word >> 8) & 1;
        word << 1 | bit
    });
    mixed.wrapping_add(password_offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The revision tells one picture from another, so that a status shows when somebody else has changed a frame.
    #[test]
    fn different_pictures_have_different_revisions() {
        let text = |text: &[u8]| Picture::Text {
            font: 1,
            colour: 2,
            lanterns: 0,
            text: text.to_vec(),
        };
        let revisions =
            [&b"60"[..], b"80", b"100", b"QUEUE AHEAD"].map(|words| text(words).revision());
        let different: std::collections::BTreeSet<_> = revisions.iter().collect();
        assert_eq!(different.len(), revisions.len(), "{revisions:?}");
        assert!(!revisions.contains(&0));
        assert_eq!(text(b"60").revision(), text(b"60").revision());
    }
}
