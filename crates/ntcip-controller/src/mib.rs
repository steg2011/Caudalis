//! The objects that it has, and where they are in the tree.

use crate::ber::{INTEGER, OCTETS, Oid};
use crate::codes::memory;
use crate::controller::Controller;
use crate::font;
use crate::graphics;
use crate::messages;

/// The node `dms`.
const DMS: [u32; 10] = [1, 3, 6, 1, 4, 1, 1206, 4, 2, 3];

/// The columns of a row of the message table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageColumn {
    MemoryType,
    Number,
    Crc,
    Status,
    Data(messages::Column),
}

/// The columns of a row of the table of graphics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicColumn {
    Index,
    Id,
    Status,
    Data(graphics::Column),
}

/// A MULTI default. Most have a second object with the value at the last activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultValue {
    BackgroundNumber,
    ForegroundNumber,
    FlashOn,
    FlashOff,
    Font,
    Line,
    Page,
    PageOn,
    PageOff,
    CharacterSet,
    Background,
    Foreground,
}

/// A message for a special occasion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    ShortPower,
    LongPower,
    Reset,
    CommLoss,
    PowerLoss,
    EndDuration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontColumn {
    Index,
    Number,
    Name,
    Height,
    CharacterSpacing,
    LineSpacing,
    Version,
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterColumn {
    Number,
    Width,
    Bitmap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    SignAccess,
    SignType,
    SignHeight,
    SignWidth,
    HorizontalBorder,
    VerticalBorder,
    Legend,
    BeaconType,
    SignTechnology,
    CharacterHeight,
    CharacterWidth,
    HeightPixels,
    WidthPixels,
    HorizontalPitch,
    VerticalPitch,
    MonochromeColour,
    NumFonts,
    Font(FontColumn),
    MaxFontCharacters,
    Character(CharacterColumn),
    MaxCharacterSize,
    Default(DefaultValue),
    ActiveDefault(DefaultValue),
    ColourScheme,
    SupportedTags,
    MaxPages,
    MaxMultiLength,
    NumPermanent,
    Num(u8),
    Max(u8),
    Free(u8),
    Message(MessageColumn),
    ValidateError,
    ControlMode,
    Reset,
    Activate,
    TimeRemaining,
    TableSource,
    Requester,
    SourceMode,
    Occasion(Event),
    ShortPowerTime,
    CommLossTime,
    MemoryManagement,
    ActivateError,
    SyntaxError,
    SyntaxPosition,
    OtherError,
    ActivateErrorCode,
    ActivateState,
    ShortErrorStatus,
    FailedPixels,
    ControllerErrorStatus,
    MaxGraphics,
    NumGraphics,
    MaxGraphicSize,
    FreeGraphics,
    GraphicBlock,
    Graphic(GraphicColumn),
    BitmapIndex,
    BitmapBlock,
    Bitmap,
}

/// What the last parts of the names of its instances are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rows {
    One,
    Fonts,
    Characters,
    Messages,
    Graphics,
    Blocks,
}

/// An object: its name under `dms`, its rows, and the type of a value that it can be set to.
type Entry = (&'static [u32], Object, Rows, Option<u8>);

/// All objects in the order of their names. An object that is not here does not exist.
///
/// Reading: the comments in 5.12.6 and 5.12.7 leave the 1 of the entry out of the names of the
/// columns. The definitions themselves have it.
#[rustfmt::skip]
const OBJECTS: &[Entry] = {
    use DefaultValue as D;
    use FontColumn as F;
    use GraphicColumn as G;
    use MessageColumn as M;
    use Object::*;
    use Event as O;
    use Rows::*;
    use graphics::Column as GC;
    use messages::Column as MC;
    const NUMBER: Option<u8> = Some(INTEGER);
    const TEXT: Option<u8> = Some(OCTETS);
    &[
        (&[1, 1], SignAccess, One, None),
        (&[1, 2], SignType, One, None),
        (&[1, 3], SignHeight, One, None),
        (&[1, 4], SignWidth, One, None),
        (&[1, 5], HorizontalBorder, One, None),
        (&[1, 6], VerticalBorder, One, None),
        (&[1, 7], Legend, One, None),
        (&[1, 8], BeaconType, One, None),
        (&[1, 9], SignTechnology, One, None),
        (&[2, 1], CharacterHeight, One, None),
        (&[2, 2], CharacterWidth, One, None),
        (&[2, 3], HeightPixels, One, None),
        (&[2, 4], WidthPixels, One, None),
        (&[2, 5], HorizontalPitch, One, None),
        (&[2, 6], VerticalPitch, One, None),
        (&[2, 7], MonochromeColour, One, None),
        (&[3, 1], NumFonts, One, None),
        (&[3, 2, 1, 1], Font(F::Index), Fonts, None),
        (&[3, 2, 1, 2], Font(F::Number), Fonts, NUMBER),
        (&[3, 2, 1, 3], Font(F::Name), Fonts, TEXT),
        (&[3, 2, 1, 4], Font(F::Height), Fonts, NUMBER),
        (&[3, 2, 1, 5], Font(F::CharacterSpacing), Fonts, NUMBER),
        (&[3, 2, 1, 6], Font(F::LineSpacing), Fonts, NUMBER),
        (&[3, 2, 1, 7], Font(F::Version), Fonts, None),
        (&[3, 2, 1, 8], Font(F::Status), Fonts, NUMBER),
        (&[3, 3], MaxFontCharacters, One, None),
        (&[3, 4, 1, 1], Character(CharacterColumn::Number), Characters, None),
        (&[3, 4, 1, 2], Character(CharacterColumn::Width), Characters, NUMBER),
        (&[3, 4, 1, 3], Character(CharacterColumn::Bitmap), Characters, TEXT),
        (&[3, 5], MaxCharacterSize, One, None),
        (&[4, 1], Default(D::BackgroundNumber), One, NUMBER),
        (&[4, 2], Default(D::ForegroundNumber), One, NUMBER),
        (&[4, 3], Default(D::FlashOn), One, NUMBER),
        (&[4, 4], Default(D::FlashOff), One, NUMBER),
        (&[4, 5], Default(D::Font), One, NUMBER),
        (&[4, 6], Default(D::Line), One, NUMBER),
        (&[4, 7], Default(D::Page), One, NUMBER),
        (&[4, 8], Default(D::PageOn), One, NUMBER),
        (&[4, 9], Default(D::PageOff), One, NUMBER),
        (&[4, 10], Default(D::CharacterSet), One, NUMBER),
        (&[4, 11], ColourScheme, One, None),
        (&[4, 12], Default(D::Background), One, TEXT),
        (&[4, 13], Default(D::Foreground), One, TEXT),
        (&[4, 14], SupportedTags, One, None),
        (&[4, 15], MaxPages, One, None),
        (&[4, 16], MaxMultiLength, One, None),
        (&[4, 17], ActiveDefault(D::FlashOn), One, None),
        (&[4, 18], ActiveDefault(D::FlashOff), One, None),
        (&[4, 19], ActiveDefault(D::Font), One, None),
        (&[4, 20], ActiveDefault(D::Line), One, None),
        (&[4, 21], ActiveDefault(D::Page), One, None),
        (&[4, 22], ActiveDefault(D::PageOn), One, None),
        (&[4, 23], ActiveDefault(D::PageOff), One, None),
        (&[4, 24], ActiveDefault(D::Background), One, None),
        (&[4, 25], ActiveDefault(D::Foreground), One, None),
        (&[5, 1], NumPermanent, One, None),
        (&[5, 2], Num(memory::CHANGEABLE), One, None),
        (&[5, 3], Max(memory::CHANGEABLE), One, None),
        (&[5, 4], Free(memory::CHANGEABLE), One, None),
        (&[5, 5], Num(memory::VOLATILE), One, None),
        (&[5, 6], Max(memory::VOLATILE), One, None),
        (&[5, 7], Free(memory::VOLATILE), One, None),
        (&[5, 8, 1, 1], Message(M::MemoryType), Messages, None),
        (&[5, 8, 1, 2], Message(M::Number), Messages, None),
        (&[5, 8, 1, 3], Message(M::Data(MC::Multi)), Messages, TEXT),
        (&[5, 8, 1, 4], Message(M::Data(MC::Owner)), Messages, TEXT),
        (&[5, 8, 1, 5], Message(M::Crc), Messages, None),
        (&[5, 8, 1, 8], Message(M::Data(MC::Priority)), Messages, NUMBER),
        (&[5, 8, 1, 9], Message(M::Status), Messages, NUMBER),
        (&[5, 9], ValidateError, One, None),
        (&[6, 1], ControlMode, One, NUMBER),
        (&[6, 2], Reset, One, NUMBER),
        (&[6, 3], Activate, One, TEXT),
        (&[6, 4], TimeRemaining, One, NUMBER),
        (&[6, 5], TableSource, One, None),
        (&[6, 6], Requester, One, None),
        (&[6, 7], SourceMode, One, None),
        (&[6, 8], Occasion(O::ShortPower), One, TEXT),
        (&[6, 9], Occasion(O::LongPower), One, TEXT),
        (&[6, 10], ShortPowerTime, One, NUMBER),
        (&[6, 11], Occasion(O::Reset), One, TEXT),
        (&[6, 12], Occasion(O::CommLoss), One, TEXT),
        (&[6, 13], CommLossTime, One, NUMBER),
        (&[6, 14], Occasion(O::PowerLoss), One, TEXT),
        (&[6, 15], Occasion(O::EndDuration), One, TEXT),
        (&[6, 16], MemoryManagement, One, NUMBER),
        (&[6, 17], ActivateError, One, None),
        (&[6, 18], SyntaxError, One, None),
        (&[6, 19], SyntaxPosition, One, None),
        (&[6, 20], OtherError, One, None),
        (&[6, 24], ActivateErrorCode, One, None),
        (&[6, 25], ActivateState, One, None),
        (&[9, 7, 1], ShortErrorStatus, One, None),
        (&[9, 7, 2], FailedPixels, One, None),
        (&[9, 7, 10], ControllerErrorStatus, One, None),
        (&[10, 1], MaxGraphics, One, None),
        (&[10, 2], NumGraphics, One, None),
        (&[10, 3], MaxGraphicSize, One, None),
        (&[10, 4], FreeGraphics, One, None),
        (&[10, 5], GraphicBlock, One, None),
        (&[10, 6, 1, 1], Graphic(G::Index), Graphics, None),
        (&[10, 6, 1, 2], Graphic(G::Data(GC::Number)), Graphics, NUMBER),
        (&[10, 6, 1, 3], Graphic(G::Data(GC::Name)), Graphics, TEXT),
        (&[10, 6, 1, 4], Graphic(G::Data(GC::Height)), Graphics, NUMBER),
        (&[10, 6, 1, 5], Graphic(G::Data(GC::Width)), Graphics, NUMBER),
        (&[10, 6, 1, 6], Graphic(G::Data(GC::Kind)), Graphics, NUMBER),
        (&[10, 6, 1, 7], Graphic(G::Id), Graphics, None),
        (&[10, 6, 1, 8], Graphic(G::Data(GC::Transparent)), Graphics, NUMBER),
        (&[10, 6, 1, 9], Graphic(G::Data(GC::Colour)), Graphics, TEXT),
        (&[10, 6, 1, 10], Graphic(G::Status), Graphics, NUMBER),
        (&[10, 7, 1, 1], BitmapIndex, Blocks, None),
        (&[10, 7, 1, 2], BitmapBlock, Blocks, None),
        (&[10, 7, 1, 3], Bitmap, Blocks, TEXT),
    ]
};

/// An instance of an object: the last parts of its name, with 0 for a second one that it does
/// not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instance {
    pub object: Object,
    pub first: u32,
    pub second: u32,
    /// The type of a value that it can be set to.
    pub settable: Option<u8>,
}

/// Instances that follow each other: what they begin with, and the last part of the first and of
/// the last one.
type Range = (Option<u32>, u32, u32);

impl Controller {
    fn ranges(&self, rows: Rows) -> Vec<Range> {
        let entries = u32::from(self.graphics.entries);
        let messages = |kind: u8| {
            let last = u32::from(self.messages.count(kind).max(1));
            // A memory type without rows is skipped below.
            (Some(kind.into()), 1, last)
        };
        match rows {
            Rows::One => vec![(None, 0, 0)],
            Rows::Fonts => vec![(None, 1, 1)],
            Rows::Characters => vec![(Some(1), font::FIRST.into(), font::LAST.into())],
            Rows::Messages => (memory::PERMANENT..=memory::BLANK)
                .filter(|kind| *kind == memory::CURRENT || self.messages.count(*kind) > 0)
                .map(messages)
                .collect(),
            Rows::Graphics if entries == 0 => Vec::new(),
            Rows::Graphics => vec![(None, 1, entries)],
            Rows::Blocks => (1..=entries)
                .map(|index| (Some(index), 1, self.graphics.blocks))
                .collect(),
        }
    }

    /// The instance with exactly this name.
    pub(crate) fn find(&self, name: &[u32]) -> Option<Instance> {
        let name = name.strip_prefix(&DMS[..])?;
        let (entry, rest) = OBJECTS
            .iter()
            .find_map(|entry| Some((entry, name.strip_prefix(entry.0)?)))?;
        let exists = self.ranges(entry.2).iter().any(|(begin, from, to)| {
            let last = match (begin, rest) {
                (None, [last]) => last,
                (Some(begin), [first, last]) if begin == first => last,
                _ => return false,
            };
            (from..=to).contains(&last)
        });
        exists.then(|| instance(entry, rest))
    }

    /// The first instance after a name, which need not exist.
    pub(crate) fn find_next(&self, name: &[u32]) -> Option<(Oid, Instance)> {
        OBJECTS.iter().find_map(|entry| {
            let object: Oid = DMS.iter().chain(entry.0).copied().collect();
            let after = match name.strip_prefix(&object[..]) {
                Some(rest) => rest,
                None if name < &object[..] => &[],
                None => return None,
            };
            let row = self.ranges(entry.2).iter().find_map(|range| {
                let (begin, from, to) = *range;
                let row = |last: u32| -> Oid { begin.into_iter().chain([last]).collect() };
                if after < &row(from)[..] {
                    return Some(row(from));
                }
                let last = match begin {
                    Some(begin) => *after.strip_prefix(&[begin][..])?.first()?,
                    None => *after.first()?,
                };
                (last < to).then(|| row(last + 1))
            })?;
            let instance = instance(entry, &row);
            Some((object.into_iter().chain(row).collect(), instance))
        })
    }
}

fn instance(entry: &Entry, row: &[u32]) -> Instance {
    Instance {
        object: entry.1,
        first: row.first().copied().unwrap_or(0),
        second: row.get(1).copied().unwrap_or(0),
        settable: entry.3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_objects_are_in_order() {
        assert!(OBJECTS.is_sorted_by(|one, two| one.0 < two.0));
    }
}
