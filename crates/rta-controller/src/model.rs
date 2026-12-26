use std::time::Duration;

/// The kinds of sign.
///
/// What each can do is as little as the document allows. All of them take the default font and
/// the fixed width font, and no other. A sign has either lanterns or a speed annulus, and
/// refuses a frame that asks for the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// Variable message sign: a text sign of so many lines and columns of characters, in amber,
    /// with four lanterns. It takes text frames only.
    Vms {
        /// Lines of characters.
        lines: u8,
        /// Characters in a line.
        columns: u8,
    },
    /// Lane use management sign (ISLUS): a colour graphics sign (multiple colours) of so many
    /// pixels, with a speed annulus. Its default colour is white.
    Lums {
        /// Rows of pixels.
        rows: u8,
        /// Pixels in a row.
        columns: u8,
    },
    /// Variable speed sign (VSLS): a monochrome graphics sign of so many pixels, with a speed
    /// annulus. Its pixels are white.
    Vss {
        /// Rows of pixels.
        rows: u8,
        /// Pixels in a row.
        columns: u8,
    },
}

/// The colour codes of 3.6.3.11 and 3.6.3.12.
pub mod colour {
    pub const DEFAULT: u8 = 0;
    pub const WHITE: u8 = 7;
    pub const AMBER: u8 = 9;
    pub const LAST: u8 = AMBER;
    pub const MULTIPLE: u8 = 0x0D;
    pub const RGB: u8 = 0x0E;
}

impl Model {
    pub(crate) fn is_text(self) -> bool {
        matches!(self, Self::Vms { .. })
    }

    /// Whether each pixel can have its own colour.
    pub(crate) fn has_colours(self) -> bool {
        matches!(self, Self::Lums { .. })
    }

    /// What the default colour stands for.
    pub(crate) fn own_colour(self) -> u8 {
        if self.is_text() {
            colour::AMBER
        } else {
            colour::WHITE
        }
    }

    /// Rows and columns: of characters for a text sign, of pixels for the others.
    pub(crate) fn size(self) -> (u8, u8) {
        match self {
            Self::Vms { lines, columns } => (lines, columns),
            Self::Lums { rows, columns } | Self::Vss { rows, columns } => (rows, columns),
        }
    }

    /// Lines and columns of characters. A graphics sign has characters of 7 by 5 pixels, 2
    /// pixels apart in both directions (3.6.3.29).
    pub(crate) fn characters(self) -> (u8, u8) {
        let (rows, columns) = self.size();
        if self.is_text() {
            (rows, columns)
        } else {
            let fit = |pixels: u8, cell: u16| (u16::from(pixels) + 2) / cell;
            // At most 257 / 7, so it fits.
            let byte = |count| u8::try_from(count).unwrap_or(u8::MAX);
            (byte(fit(rows, 9)), byte(fit(columns, 7)))
        }
    }
}

/// How a controller was set up when it was installed. The protocol cannot change any of it, so
/// these are also the factory settings that a reset of level 255 goes back to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerConfig {
    /// Its address on the link.
    pub address: u8,
    /// The address of messages to several controllers at once.
    pub broadcast: Option<u8>,
    /// The seed offset (3.4.1).
    pub seed_offset: u8,
    /// The password offset (3.4.1).
    pub password_offset: u16,
    /// Sign n (from 1) is alone in group n. The protocol can count 255 signs. Those after that
    /// are left out.
    pub signs: Vec<Model>,
    /// Timer T1: this long without a packet ends the session. The document says 120 s.
    pub session_timeout: Duration,
}
