//! GET, GETNEXT and SET (RFC 1157, 4.1).

use caudalis_proto::Uptime;

use crate::activation::Code;
use crate::codes::{activation, mode, source};
use crate::controller::Controller;
use crate::mib::{GraphicColumn, Instance, MessageColumn, Object};
use crate::snmp::{Binding, Status};
use crate::write::{Fault, turn};

/// What becomes of a request.
pub enum Outcome {
    Answer(Vec<Binding>),
    /// With error-index, which counts from 1.
    Refused(Status, usize),
}

impl Controller {
    pub(crate) fn get(&self, asked: &[Binding], now: Uptime) -> Outcome {
        self.look_up(asked, |name| {
            let value = self.read(self.find(name)?, now);
            let name = name.to_vec();
            Some(Binding { name, value })
        })
    }

    pub(crate) fn get_next(&self, asked: &[Binding], now: Uptime) -> Outcome {
        self.look_up(asked, |name| {
            let (name, instance) = self.find_next(name)?;
            let value = self.read(instance, now);
            Some(Binding { name, value })
        })
    }

    fn look_up(&self, asked: &[Binding], one: impl Fn(&[u32]) -> Option<Binding>) -> Outcome {
        let mut found = Vec::new();
        for (index, binding) in (1..).zip(asked) {
            match one(&binding.name) {
                Some(binding) => found.push(binding),
                None => return Outcome::Refused(Status::NoSuchName, index),
            }
        }
        Outcome::Answer(found)
    }

    /// Sets all or nothing. Only the objects about the last activation remember a refusal.
    pub(crate) fn set(&mut self, asked: &[Binding], now: Uptime) -> Outcome {
        // First whether everything exists and can be set, and then whether the types are right,
        // whatever else is wrong (RFC 1157, 4.1.5).
        let mut objects = Vec::new();
        for (index, binding) in (1..).zip(asked) {
            match self.find(&binding.name) {
                Some(instance) if instance.settable.is_some() => {
                    objects.push((index, instance, &binding.value));
                }
                _ => return Outcome::Refused(Status::NoSuchName, index),
            }
        }
        if let Some((index, ..)) = objects
            .iter()
            .find(|(_, instance, value)| instance.settable != Some(value.tag))
        {
            return Outcome::Refused(Status::BadValue, *index);
        }
        if let Some(index) = conflict(&objects.iter().map(|one| one.1).collect::<Vec<_>>()) {
            return Outcome::Refused(Status::GenErr, index);
        }
        if self.mode == mode::LOCAL
            && let Some((index, ..)) = objects
                .iter()
                .find(|(_, instance, _)| instance.object != Object::ControlMode)
        {
            // Clause 4.3.3.2 f. A code of the wrong length is no attempt.
            for (_, instance, value) in &objects {
                if instance.object == Object::Activate
                    && let Ok(code) = Code::try_from(&value.contents[..])
                {
                    self.note(&code, activation::LOCAL_MODE.into());
                }
            }
            return Outcome::Refused(Status::GenErr, *index);
        }

        objects.sort_by_key(|(_, instance, _)| turn(instance.object));
        let mut next = self.clone();
        for (index, instance, value) in objects {
            match next.write(instance, value, now) {
                Ok(()) => {}
                Err(Fault::Status(status)) => return Outcome::Refused(status, index),
                Err(Fault::Activation(code, refused)) => {
                    self.note(&code, refused);
                    return Outcome::Refused(Status::GenErr, index);
                }
            }
        }
        *self = next;
        if std::mem::take(&mut self.reset) {
            self.start(self.events.reset, source::RESET, now);
        }
        Outcome::Answer(asked.to_vec())
    }
}

/// Finds an object that must not be in the same request as the others: the status of a message
/// or a graphic with anything else of its row, its bitmap included (4.3.2.7, 4.3.4.6), and the
/// control mode with anything at all (4.3.3.4).
///
/// Reading: RFC 1157 does not say what the same object twice means. It is refused.
fn conflict(objects: &[Instance]) -> Option<usize> {
    let row = |instance: &Instance| match instance.object {
        Object::Message(_) => Some((0, instance.first, instance.second)),
        Object::Graphic(_) | Object::Bitmap => Some((1, instance.first, 0)),
        // The font is permanent, so all of it is refused in any case.
        _ => None,
    };
    let alone = |(index, instance): (usize, &Instance)| match instance.object {
        Object::Message(MessageColumn::Status) | Object::Graphic(GraphicColumn::Status) => {
            objects
                .iter()
                .filter(|other| row(other) == row(instance))
                .count()
                == 1
        }
        Object::ControlMode => objects.len() == 1,
        _ => !objects.iter().take(index).any(|other| other == instance),
    };
    objects
        .iter()
        .enumerate()
        .position(|one| !alone(one))
        .map(|position| position + 1)
}
