//! What a GET returns.

use caudalis_proto::Uptime;

use crate::ber::Value;
use crate::codes::{memory, message};
use crate::controller::Controller;
use crate::font;
use crate::graphics;
use crate::messages::{self, PERMANENTS};
use crate::mib::{
    CharacterColumn, DefaultValue, Event, FontColumn, GraphicColumn, Instance, MessageColumn,
    Object,
};
use crate::model::{Colour, Colours};
use crate::multi::{self, Defaults};

/// The sign in millimetres. The document leaves them to the maker.
const PITCH: u8 = 20;
const BORDER: u16 = 100;

/// Pixels in millimetres, with the border.
fn millimetres(pixels: u16) -> u16 {
    let length = u32::from(pixels) * u32::from(PITCH) + 2 * u32::from(BORDER);
    u16::try_from(length).unwrap_or(u16::MAX)
}

fn font(column: FontColumn) -> Value {
    /// fontStatus `permanent` (5.4.2.8).
    const PERMANENT: u8 = 6;
    match column {
        FontColumn::Index => Value::integer(1),
        FontColumn::Number => Value::integer(font::NUMBER),
        FontColumn::Name => Value::octets(font::NAME),
        FontColumn::Height => Value::integer(font::HEIGHT),
        FontColumn::CharacterSpacing => Value::integer(font::CHARACTER_SPACING),
        FontColumn::LineSpacing => Value::integer(font::LINE_SPACING),
        FontColumn::Version => Value::integer(font::version()),
        FontColumn::Status => Value::integer(PERMANENT),
    }
}

impl Controller {
    /// The value of an instance that exists.
    pub(crate) fn read(&self, instance: Instance, now: Uptime) -> Value {
        let Instance { first, second, .. } = instance;
        let events = &self.events;
        match instance.object {
            // Access from the front.
            Object::SignAccess => Value::integer(1 << 3),
            // vmsFull.
            Object::SignType => Value::integer(6),
            Object::SignHeight => Value::integer(millimetres(self.panel.rows)),
            Object::SignWidth => Value::integer(millimetres(self.panel.columns)),
            Object::HorizontalBorder | Object::VerticalBorder => Value::integer(BORDER),
            // noLegend, and no beacons.
            Object::Legend | Object::BeaconType => Value::integer(2),
            // LED.
            Object::SignTechnology => Value::integer(1 << 1),
            // A full matrix sign (5.3.2).
            Object::CharacterHeight | Object::CharacterWidth => Value::integer(0),
            Object::HeightPixels => Value::integer(self.panel.rows),
            Object::WidthPixels => Value::integer(self.panel.columns),
            Object::HorizontalPitch | Object::VerticalPitch => Value::integer(PITCH),
            Object::MonochromeColour => Value::octets(self.panel.monochrome()),

            Object::NumFonts => Value::integer(1),
            Object::Font(column) => font(column),
            Object::MaxFontCharacters => Value::integer(font::LAST - font::FIRST + 1),
            Object::Character(CharacterColumn::Number) => Value::integer(second),
            Object::Character(CharacterColumn::Width) => Value::integer(font::WIDTH),
            Object::Character(CharacterColumn::Bitmap) => {
                Value::octets(font::bitmap(u8::try_from(second).unwrap_or(0)))
            }
            Object::MaxCharacterSize => Value::integer(font::BITMAP),

            Object::Default(which) => self.default(&self.defaults, which),
            Object::ActiveDefault(which) => self.default(&self.current.defaults, which),
            Object::ColourScheme => Value::integer(self.panel.scheme()),
            Object::SupportedTags => Value::octets(multi::SUPPORTED),
            Object::MaxPages => Value::integer(multi::MOST_PAGES),
            Object::MaxMultiLength => Value::integer(multi::LONGEST as u32),

            Object::NumPermanent => Value::integer(PERMANENTS),
            Object::Num(kind) => Value::integer(self.messages.stored(kind)),
            Object::Max(kind) => Value::integer(self.messages.count(kind)),
            Object::Free(kind) => Value::integer(self.messages.free(kind)),
            Object::Message(column) => self.message(column, first as u8, second as u16),
            Object::ValidateError => Value::integer(self.validation_error),

            Object::ControlMode => Value::integer(self.mode),
            // The reset is over before anybody can ask, and so is a clearing of memory.
            Object::Reset => Value::integer(0),
            Object::MemoryManagement => Value::integer(2),
            Object::Activate => Value::octets(self.activated),
            Object::TimeRemaining => Value::integer(self.current.end.remaining(now)),
            Object::TableSource => Value::octets(self.current.id),
            Object::Requester => Value::ip_address(self.current.requester),
            Object::SourceMode => Value::integer(self.current.source),
            Object::Occasion(occasion) => Value::octets(match occasion {
                Event::ShortPower => events.short_power,
                Event::LongPower => events.long_power,
                Event::Reset => events.reset,
                Event::CommLoss => events.comm_loss,
                Event::PowerLoss => events.power_loss,
                Event::EndDuration => events.end_duration,
            }),
            Object::ShortPowerTime => Value::integer(events.short_power_time),
            Object::CommLossTime => Value::integer(events.comm_loss_time),
            Object::ActivateError => Value::integer(self.activation_error),
            Object::SyntaxError => Value::integer(self.syntax_error),
            Object::SyntaxPosition => Value::integer(self.syntax_position),
            // It never has the error `other`.
            Object::OtherError => Value::octets([]),
            Object::ActivateErrorCode => Value::octets(self.activation_code),
            // fastActivationSign.
            Object::ActivateState => Value::integer(1),

            Object::ShortErrorStatus => Value::integer(self.errors()),
            Object::FailedPixels => Value::integer(self.failed_pixels),
            Object::ControllerErrorStatus => Value::integer(self.controller_errors()),

            Object::MaxGraphics => Value::integer(self.graphics.entries),
            Object::NumGraphics => Value::integer(self.graphics.stored()),
            Object::MaxGraphicSize => Value::integer(self.graphics.largest()),
            Object::FreeGraphics => Value::counter(self.graphics.free()),
            Object::GraphicBlock => Value::integer(self.graphics.block),
            Object::Graphic(column) => self.graphic(column, first as u8),
            Object::BitmapIndex => Value::integer(first),
            Object::BitmapBlock => Value::integer(second),
            Object::Bitmap => Value::octets(self.graphics.block(first as u8, second)),
        }
    }

    fn default(&self, values: &Defaults, which: DefaultValue) -> Value {
        let octets = |[red, green, blue]: Colour| match self.panel.colours {
            Colours::Full => Value::octets([red, green, blue]),
            _ => Value::octets([red]),
        };
        match which {
            // Reading: on a sign that is not colorClassic, 5.5.1 wants a genErr. That would stop
            // everybody who walks through the objects, so only a SET gets it. A GET returns the
            // classic colour that comes closest.
            DefaultValue::BackgroundNumber => Value::integer(self.panel.seen(values.background)),
            DefaultValue::ForegroundNumber => Value::integer(self.panel.seen(values.foreground)),
            DefaultValue::FlashOn => Value::integer(values.flash_on),
            DefaultValue::FlashOff => Value::integer(values.flash_off),
            DefaultValue::Font => Value::integer(values.font),
            DefaultValue::Line => Value::integer(values.line),
            DefaultValue::Page => Value::integer(values.page),
            DefaultValue::PageOn => Value::integer(values.page_on),
            DefaultValue::PageOff => Value::integer(values.page_off),
            // eightBit.
            DefaultValue::CharacterSet => Value::integer(2),
            DefaultValue::Background => octets(values.background),
            DefaultValue::Foreground => octets(values.foreground),
        }
    }

    fn message(&self, column: MessageColumn, kind: u8, number: u16) -> Value {
        use messages::Column;
        let current = &self.current;
        if kind == memory::CURRENT {
            return match column {
                MessageColumn::MemoryType => Value::integer(kind),
                MessageColumn::Number => Value::integer(number),
                MessageColumn::Crc => Value::integer(current.crc),
                MessageColumn::Status => Value::integer(message::VALID),
                MessageColumn::Data(Column::Multi) => Value::octets(&current.multi[..]),
                MessageColumn::Data(Column::Owner) => Value::octets(&current.owner[..]),
                MessageColumn::Data(Column::Priority) => Value::integer(current.priority),
            };
        }
        let row = self.messages.get((kind, number));
        match column {
            MessageColumn::MemoryType => Value::integer(kind),
            MessageColumn::Number => Value::integer(number),
            MessageColumn::Crc => Value::integer(row.crc),
            MessageColumn::Status => Value::integer(row.status),
            MessageColumn::Data(Column::Multi) => Value::octets(row.multi),
            MessageColumn::Data(Column::Owner) => Value::octets(row.owner),
            MessageColumn::Data(Column::Priority) => Value::integer(row.priority),
        }
    }

    fn graphic(&self, column: GraphicColumn, index: u8) -> Value {
        use graphics::Column;
        let row = self.graphics.get(index);
        match column {
            GraphicColumn::Index => Value::integer(index),
            GraphicColumn::Id => Value::integer(row.id),
            GraphicColumn::Status => Value::integer(row.status),
            GraphicColumn::Data(Column::Number) => Value::integer(row.number),
            GraphicColumn::Data(Column::Name) => Value::octets(row.name),
            GraphicColumn::Data(Column::Height) => Value::integer(row.height),
            GraphicColumn::Data(Column::Width) => Value::integer(row.width),
            GraphicColumn::Data(Column::Kind) => Value::integer(row.kind),
            GraphicColumn::Data(Column::Transparent) => Value::integer(row.transparent),
            GraphicColumn::Data(Column::Colour) => Value::octets(row.colour),
        }
    }
}
