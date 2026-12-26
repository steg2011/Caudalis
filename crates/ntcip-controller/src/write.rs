//! What a SET does.

use caudalis_proto::Uptime;

use crate::activation::{Code, Origin, Refused};
use crate::ber::Value;
use crate::codes::{memory, mode, source};
use crate::controller::Controller;
use crate::font;
use crate::graphics;
use crate::messages;
use crate::mib::{DefaultValue, Event, GraphicColumn, Instance, MessageColumn, Object};
use crate::model::Colours;
use crate::snmp::Status;

/// Why an object could not be set.
#[derive(Clone, Copy, Debug)]
pub enum Fault {
    Status(Status),
    /// A message was not activated. That is a genErr with a trace.
    Activation(Code, Refused),
}

impl From<Status> for Fault {
    fn from(status: Status) -> Self {
        Self::Status(status)
    }
}

/// When an object is set, among those of one request. All of it happens at the same moment
/// (G.5.1), so the order in the request must not matter, but some of it hangs together: a new
/// size empties a bitmap, and must not empty the one that comes with it. A message is activated
/// as it was before the request changed the state of any row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Turn {
    Size,
    Value,
    Activation,
    State,
    Last,
}

pub fn turn(object: Object) -> Turn {
    use graphics::Column;
    match object {
        Object::Graphic(GraphicColumn::Data(Column::Height | Column::Width | Column::Kind)) => {
            Turn::Size
        }
        Object::Activate => Turn::Activation,
        Object::Message(MessageColumn::Status)
        | Object::Graphic(GraphicColumn::Status)
        | Object::MemoryManagement
        | Object::ControlMode => Turn::State,
        Object::TimeRemaining | Object::Reset => Turn::Last,
        _ => Turn::Value,
    }
}

/// A number up to a limit that the type has room for.
fn within<T: TryFrom<i64>>(value: i64) -> Result<T, Fault> {
    T::try_from(value).map_err(|_| Status::BadValue.into())
}

fn exactly<const N: usize>(value: &Value) -> Result<[u8; N], Fault> {
    <[u8; N]>::try_from(&value.contents[..]).map_err(|_| Status::BadValue.into())
}

impl Controller {
    /// Sets one object that can be set, to a value of the right type.
    pub(crate) fn write(
        &mut self,
        instance: Instance,
        value: &Value,
        now: Uptime,
    ) -> Result<(), Fault> {
        let Instance { first, second, .. } = instance;
        let (index, place) = (first as u8, (first as u8, second as u16));
        // Only used where the type is an integer. One that is too long for this is wrong
        // everywhere, but the state of a row comes before that.
        let number = value.as_integer().unwrap_or(i64::MIN);
        match instance.object {
            Object::Font(crate::mib::FontColumn::Status) => {
                // A permanent font (4.3.1.8).
                return Err(Status::BadValue.into());
            }
            Object::Font(_) | Object::Character(_) => return Err(Status::GenErr.into()),
            Object::Default(which) => self.set_default(which, number, value)?,
            Object::Message(MessageColumn::Status) => {
                self.messages.set_status(place, number, now)?;
            }
            Object::Message(MessageColumn::Data(messages::Column::Priority)) => {
                let priority = u8::try_from(number).unwrap_or(0);
                if place.0 == memory::SCHEDULE {
                    if priority == 0 {
                        return Err(Status::BadValue.into());
                    }
                    self.messages.schedule_priority = priority;
                    // It is the priority of whatever the schedule shows (5.1).
                    if self.current.source == source::SCHEDULER {
                        self.current.priority = priority;
                    }
                } else {
                    let column = messages::Column::Priority;
                    self.messages.set(place, column, &[priority])?;
                }
            }
            Object::Message(MessageColumn::Data(column)) => {
                self.messages.set(place, column, &value.contents)?;
            }
            Object::ControlMode => {
                // Central can take over from local control and nothing else (4.3.3).
                let override_ = i64::from(mode::OVERRIDE);
                if number != override_ || self.mode == mode::CENTRAL {
                    return Err(Status::BadValue.into());
                }
                self.mode = mode::OVERRIDE;
                self.start_timer(now);
            }
            Object::Reset => match number {
                0 => {}
                1 => self.reset = true,
                _ => return Err(Status::BadValue.into()),
            },
            Object::Activate => {
                let code: Code = exactly(value)?;
                let [.., first, second, third, fourth] = code;
                let origin = Origin {
                    source: source::CENTRAL,
                    requester: [first, second, third, fourth],
                };
                self.activate(&code, origin, now)
                    .map_err(|refused| Fault::Activation(code, refused))?;
                self.communications_are_back();
            }
            Object::TimeRemaining => {
                let minutes = within(number)?;
                self.set_remaining(minutes, now);
            }
            // Reading: what it points to is looked at when it is needed (5.7.12, 5.7.15).
            Object::Occasion(occasion) => {
                let id = exactly(value)?;
                let events = &mut self.events;
                *match occasion {
                    Event::ShortPower => &mut events.short_power,
                    Event::LongPower => &mut events.long_power,
                    Event::Reset => &mut events.reset,
                    Event::CommLoss => &mut events.comm_loss,
                    Event::PowerLoss => &mut events.power_loss,
                    Event::EndDuration => &mut events.end_duration,
                } = id;
            }
            Object::ShortPowerTime => self.events.short_power_time = within(number)?,
            Object::CommLossTime => self.events.comm_loss_time = within(number)?,
            Object::MemoryManagement => match number {
                2 => {}
                3 => self.messages.clear(memory::CHANGEABLE),
                4 => self.messages.clear(memory::VOLATILE),
                _ => return Err(Status::BadValue.into()),
            },
            Object::Graphic(GraphicColumn::Status) => {
                self.graphics.set_status(index, number, now)?;
            }
            Object::Graphic(GraphicColumn::Data(
                column @ (graphics::Column::Name | graphics::Column::Colour),
            )) => self.graphics.set_text(index, column, &value.contents)?,
            Object::Graphic(GraphicColumn::Data(column)) => {
                self.graphics.set_number(index, column, number)?;
            }
            Object::Bitmap => self.graphics.set_block(index, second, &value.contents)?,
            // Nothing else can be set.
            _ => return Err(Status::NoSuchName.into()),
        }
        Ok(())
    }

    fn set_default(
        &mut self,
        which: DefaultValue,
        number: i64,
        value: &Value,
    ) -> Result<(), Fault> {
        let panel = self.panel;
        // A colour that the sign does not have is a genErr, not a bad value (5.5.1, 5.5.17).
        let by_number = || {
            let number: u8 = within(number)?;
            let classic = panel.colours == Colours::Classic;
            let colour = panel.numbered(number).filter(|_| classic);
            colour.ok_or(Fault::from(Status::GenErr))
        };
        let by_octets = || match (panel.colours, &value.contents[..]) {
            (Colours::Full, &[red, green, blue]) => Ok([red, green, blue]),
            (Colours::One | Colours::Classic, &[number]) => {
                panel.numbered(number).ok_or(Fault::from(Status::GenErr))
            }
            // The other of the two sizes: a colour of another scheme.
            (_, [_] | [_, _, _]) => Err(Status::GenErr.into()),
            _ => Err(Status::BadValue.into()),
        };
        let one_of = |least: u8, most: u8| {
            let number: u8 = within(number)?;
            let sound = (least..=most).contains(&number);
            sound.then_some(number).ok_or(Fault::from(Status::BadValue))
        };
        let values = &mut self.defaults;
        match which {
            DefaultValue::BackgroundNumber => values.background = by_number()?,
            DefaultValue::ForegroundNumber => values.foreground = by_number()?,
            DefaultValue::Background => values.background = by_octets()?,
            DefaultValue::Foreground => values.foreground = by_octets()?,
            DefaultValue::FlashOn => values.flash_on = one_of(0, u8::MAX)?,
            DefaultValue::FlashOff => values.flash_off = one_of(0, u8::MAX)?,
            // The range of the font and of the justification is that of what the sign has.
            DefaultValue::Font => values.font = one_of(font::NUMBER, font::NUMBER)?,
            DefaultValue::Line => values.line = one_of(2, 4)?,
            DefaultValue::Page => values.page = one_of(2, 4)?,
            DefaultValue::PageOn => values.page_on = one_of(1, u8::MAX)?,
            DefaultValue::PageOff => values.page_off = one_of(0, u8::MAX)?,
            DefaultValue::CharacterSet => {
                one_of(2, 2)?;
            }
        }
        Ok(())
    }
}
