use std::fmt;

use prost::Message;

use crate::log::event::Change;
use crate::log::{Event, LogRecord};

/// The name of an event, in the order that decides between two events for one entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventId {
    /// The lease epoch it was written under.
    pub epoch: u64,
    /// Its place in that epoch, from 1.
    pub index: u64,
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.epoch, self.index)
    }
}

impl From<EventId> for crate::log::EventId {
    fn from(EventId { epoch, index }: EventId) -> Self {
        Self { epoch, index }
    }
}

impl From<&crate::log::EventId> for EventId {
    fn from(id: &crate::log::EventId) -> Self {
        let (epoch, index) = (id.epoch, id.index);
        Self { epoch, index }
    }
}

/// An event that cannot be used.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BadEvent {
    /// The bytes are not an event.
    #[error("event cannot be decoded: {0}")]
    Undecodable(#[from] prost::DecodeError),
    /// Something it needs is absent.
    #[error("event has no {0}")]
    Missing(&'static str),
    /// It would not fit into a message with room to spare.
    #[error("event of {0} bytes is too large")]
    TooLarge(usize),
}

impl Event {
    /// Checks that nothing required is missing. The writer checks before it writes, and
    /// every reader again.
    ///
    /// A change that this release does not know is not an error.
    pub fn check(&self) -> Result<(), BadEvent> {
        let need = |present, what| {
            if present {
                Ok(())
            } else {
                Err(BadEvent::Missing(what))
            }
        };
        need(!self.entity_id.is_empty(), "entity")?;
        match &self.change {
            None | Some(Change::Deletion(_)) => Ok(()),
            Some(Change::Incident(incident)) => need(!incident.incident_id.is_empty(), "incident"),
            Some(Change::Plan(plan)) => {
                need(!plan.plan_id.is_empty(), "plan")?;
                plan.signs.iter().try_for_each(|sign| {
                    let claim = sign.claim.as_ref();
                    need(!sign.device_id.is_empty(), "device")?;
                    need(claim.is_some_and(|c| c.claim.is_some()), "claim")?;
                    need(has_value(claim.and_then(|c| c.value.as_ref())), "value")
                })
            }
            Some(Change::Placement(placement)) => need(!placement.device_id.is_empty(), "device"),
            Some(Change::Override(set)) => {
                need(!set.device_id.is_empty(), "device")?;
                need(has_value(set.value.as_ref()), "value")
            }
        }
    }
}

fn has_value(value: Option<&crate::field::OutputValue>) -> bool {
    value.is_some_and(|v| v.value.is_some())
}

impl LogRecord {
    /// The event's name.
    pub fn event_id(&self) -> EventId {
        self.id.as_ref().map(EventId::from).unwrap_or_default()
    }

    /// Reads the event.
    pub fn read(&self) -> Result<Event, BadEvent> {
        let event = Event::decode(self.event.clone())?;
        event.check()?;
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::{Deletion, Incident, Override, Placement, Plan, PlanSign};

    fn event(change: Option<Change>) -> Event {
        Event {
            entity_id: "e".into(),
            change,
            ..Event::default()
        }
    }

    #[test]
    fn inv_25_incomplete_events_are_refused() {
        assert_eq!(Event::default().check(), Err(BadEvent::Missing("entity")));
        for change in [
            Change::Incident(Incident::default()),
            Change::Plan(Plan::default()),
            Change::Plan(Plan {
                plan_id: "p".into(),
                signs: vec![PlanSign::default()],
                ..Plan::default()
            }),
            Change::Override(Override {
                device_id: "s1".into(),
                value: None,
            }),
            Change::Placement(Placement::default()),
        ] {
            assert!(event(Some(change)).check().is_err());
        }
        assert_eq!(
            event(Some(Change::Deletion(Deletion::default()))).check(),
            Ok(())
        );
        let garbage = LogRecord {
            id: None,
            event: vec![0xff; 9].into(),
        };
        assert!(matches!(garbage.read(), Err(BadEvent::Undecodable(_))));
    }

    #[test]
    fn a_kind_from_a_later_release_is_not_an_error() {
        let mut bytes = event(None).encode_to_vec();
        // Field 99, an empty message.
        bytes.extend([0x9a, 0x06, 0x00]);
        let record = LogRecord {
            id: None,
            event: bytes.into(),
        };
        assert_eq!(record.read(), Ok(event(None)));
    }
}
