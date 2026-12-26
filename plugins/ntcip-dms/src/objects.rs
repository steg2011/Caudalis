//! The objects of a sign that the driver uses (5), and their numbers.

use crate::snmp::Name;

/// The node `dms`: iso.org.dod.internet.private.enterprises.nema.transportation.devices.dms.
const DMS: [u32; 10] = [1, 3, 6, 1, 4, 1, 1206, 4, 2, 3];

fn single(numbers: &[u32]) -> Name {
    [&DMS, numbers, &[0]].concat()
}

pub(crate) fn height() -> Name {
    single(&[2, 3])
}

pub(crate) fn width() -> Name {
    single(&[2, 4])
}

pub(crate) fn colour_scheme() -> Name {
    single(&[4, 11])
}

pub(crate) fn validation_error() -> Name {
    single(&[5, 9])
}

pub(crate) fn control_mode() -> Name {
    single(&[6, 1])
}

pub(crate) fn activate() -> Name {
    single(&[6, 3])
}

pub(crate) fn activation_error() -> Name {
    single(&[6, 17])
}

pub(crate) fn syntax_error() -> Name {
    single(&[6, 18])
}

pub(crate) fn errors() -> Name {
    single(&[9, 7, 1])
}

pub(crate) fn failed_pixels() -> Name {
    single(&[9, 7, 2])
}

pub(crate) fn most_graphics() -> Name {
    single(&[10, 1])
}

pub(crate) fn largest_graphic() -> Name {
    single(&[10, 3])
}

pub(crate) fn block_size() -> Name {
    single(&[10, 5])
}

/// A column of the table of messages (5.6.8).
#[derive(Clone, Copy)]
pub(crate) enum Message {
    Text = 3,
    Owner = 4,
    Checksum = 5,
    Beacon = 6,
    PixelService = 7,
    Priority = 8,
    Status = 9,
}

/// The kind of memory that has the copy of the message on the sign, which is number 1 in it.
pub(crate) const CURRENT: u8 = 5;
pub(crate) const BLANK: u8 = 7;

pub(crate) fn message(column: Message, memory: u8, number: u16) -> Name {
    let row = [5, 8, 1, column as u32, memory.into(), number.into()];
    [&DMS, &row[..]].concat()
}

/// States of a message, and what brings it from one to the next (5.6.8.9).
pub(crate) mod status {
    pub const MODIFYING: i64 = 2;
    pub const VALIDATING: i64 = 3;
    pub const VALID: i64 = 4;
    pub const MODIFY: i64 = 6;
    pub const VALIDATE: i64 = 7;
}

/// A column of the table of graphics (5.12.6).
#[derive(Clone, Copy)]
pub(crate) enum Graphic {
    Number = 2,
    Name = 3,
    Height = 4,
    Width = 5,
    Type = 6,
    Checksum = 7,
    TransparentEnabled = 8,
    TransparentColour = 9,
    Status = 10,
}

pub(crate) fn graphic(column: Graphic, row: u8) -> Name {
    [&DMS, &[10, 6, 1, column as u32, row.into()][..]].concat()
}

/// A block of the pixels of a graphic, from 1 (5.12.7).
pub(crate) fn block(row: u8, block: u8) -> Name {
    [&DMS, &[10, 7, 1, 3, row.into(), block.into()][..]].concat()
}

/// States of a graphic (5.12.6.10).
pub(crate) mod graphic_status {
    pub const MODIFYING: i64 = 2;
    pub const CALCULATING: i64 = 3;
    pub const READY: i64 = 4;
    pub const IN_USE: i64 = 5;
    pub const PERMANENT: i64 = 6;
    pub const MODIFY: i64 = 7;
    pub const USE: i64 = 8;
}

/// What the document calls an object, and the row it is in.
pub(crate) fn label(name: &[u32]) -> String {
    let (label, row) = match name.strip_prefix(&DMS) {
        Some([2, 3, 0]) => ("vmsSignHeightPixels", &[][..]),
        Some([2, 4, 0]) => ("vmsSignWidthPixels", &[][..]),
        Some([4, 11, 0]) => ("dmsColorScheme", &[][..]),
        Some([5, 9, 0]) => ("dmsValidateMessageError", &[][..]),
        Some([6, 1, 0]) => ("dmsControlMode", &[][..]),
        Some([6, 3, 0]) => ("dmsActivateMessage", &[][..]),
        Some([6, 17, 0]) => ("dmsActivateMsgError", &[][..]),
        Some([6, 18, 0]) => ("dmsMultiSyntaxError", &[][..]),
        Some([9, 7, 1, 0]) => ("shortErrorStatus", &[][..]),
        Some([5, 8, 1, 3, row @ ..]) => ("dmsMessageMultiString", row),
        Some([5, 8, 1, 4, row @ ..]) => ("dmsMessageOwner", row),
        Some([5, 8, 1, 5, row @ ..]) => ("dmsMessageCRC", row),
        Some([5, 8, 1, 6, row @ ..]) => ("dmsMessageBeacon", row),
        Some([5, 8, 1, 7, row @ ..]) => ("dmsMessagePixelService", row),
        Some([5, 8, 1, 8, row @ ..]) => ("dmsMessageRunTimePriority", row),
        Some([5, 8, 1, 9, row @ ..]) => ("dmsMessageStatus", row),
        Some([10, 6, 1, 7, row @ ..]) => ("dmsGraphicID", row),
        Some([10, 6, 1, 10, row @ ..]) => ("dmsGraphicStatus", row),
        Some([10, 7, 1, 3, row @ ..]) => ("dmsGraphicBlockBitmap", row),
        Some(rest) => ("dms", rest),
        None => ("", name),
    };
    let row = row.iter().map(|number| format!(".{number}"));
    format!("{label}{}", row.collect::<String>())
}
