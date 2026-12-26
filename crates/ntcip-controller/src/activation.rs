//! Puts messages on the sign (4.3.5).

use std::collections::BTreeSet;
use std::fmt;

use caudalis_proto::Uptime;

use crate::codes::{activation as error, memory, message, mode, source, syntax};
use crate::controller::Controller;
use crate::messages::{Place, storable};
use crate::multi::{Defaults, Mistake, compose};
use crate::page::Page;

/// A MessageActivationCode (5.1).
pub type Code = [u8; 12];
/// A MessageIDCode (5.1).
pub type Id = [u8; 5];

/// Blank message 1: what most messages for special occasions are by default.
pub const BLANK: Id = [memory::BLANK, 0, 1, 0, 0];
pub const FOREVER: u16 = u16::MAX;
/// Who activates what the controller activates by itself (5.7.3).
pub const ITSELF: [u8; 4] = [127, 0, 0, 1];
const MINUTE: u64 = 60_000;

/// Why a message was not activated, in the numbers of the objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// dmsActivateMsgError.
    pub error: u8,
    /// dmsMultiSyntaxError: 2 if nothing is wrong with the text.
    pub syntax: u8,
    /// dmsMultiSyntaxErrorPosition.
    pub position: u16,
}

impl From<u8> for Refused {
    fn from(error: u8) -> Self {
        Self {
            error,
            syntax: syntax::NONE,
            position: 0,
        }
    }
}

impl From<Mistake> for Refused {
    fn from(mistake: Mistake) -> Self {
        Self {
            error: error::SYNTAX,
            syntax: mistake.error,
            position: mistake.position,
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the message was not activated: dmsActivateMsgError {}, dmsMultiSyntaxError {} at {}",
            self.error, self.syntax, self.position
        )
    }
}

impl std::error::Error for Refused {}

/// When the message on the sign ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Never,
    At(Uptime),
    /// It should have ended, but the message for that is the message itself.
    Over,
}

impl End {
    pub fn after(minutes: u16, now: Uptime) -> Self {
        match minutes {
            FOREVER => Self::Never,
            _ => Self::At(now + std::time::Duration::from_millis(u64::from(minutes) * MINUTE)),
        }
    }

    /// dmsMessageTimeRemaining: minutes, rounded up.
    pub fn remaining(self, now: Uptime) -> u16 {
        match self {
            Self::Never => FOREVER,
            Self::Over => 0,
            Self::At(end) => {
                let minutes = (end.since(now).as_millis() as u64).div_ceil(MINUTE);
                u16::try_from(minutes).unwrap_or(FOREVER).min(FOREVER - 1)
            }
        }
    }
}

/// The current buffer: a copy of the message on the sign, and of everything it needs. Nothing
/// that changes in the table changes the sign (5.6.8.1).
#[derive(Clone, Debug)]
pub struct Current {
    /// dmsMsgTableSource.
    pub id: Id,
    pub multi: Vec<u8>,
    pub owner: Vec<u8>,
    pub priority: u8,
    pub crc: u16,
    /// Empty for a blank message.
    pub pages: Vec<Page>,
    /// When it appeared.
    pub since: Uptime,
    pub end: End,
    pub requester: [u8; 4],
    pub source: u8,
    /// The defaults that it was activated with.
    pub defaults: Defaults,
}

impl Current {
    pub fn blank(defaults: Defaults) -> Self {
        Self {
            id: BLANK,
            multi: Vec::new(),
            owner: Vec::new(),
            priority: 1,
            crc: 0,
            pages: Vec::new(),
            since: Uptime::default(),
            end: End::Never,
            requester: [0; 4],
            source: source::POWER_RECOVERY,
            defaults,
        }
    }
}

/// Which way a message comes in.
#[derive(Clone, Copy, Debug)]
pub struct Origin {
    /// dmsMsgSourceMode.
    pub source: u8,
    /// dmsMsgRequesterID.
    pub requester: [u8; 4],
}

/// The code for a message that the controller activates by itself (5.7.3).
fn own_code(id: Id) -> Code {
    let [kind, high, low, crc_high, crc_low] = id;
    let [first, second, third, fourth] = ITSELF;
    [
        0xFF, 0xFF, 0xFF, kind, high, low, crc_high, crc_low, first, second, third, fourth,
    ]
}

impl Controller {
    /// The checks of 4.3.5 from d on, in that order, and then the message. The caller has seen to
    /// the control mode, and notes a refusal.
    pub(crate) fn activate(
        &mut self,
        code: &Code,
        origin: Origin,
        now: Uptime,
    ) -> Result<(), Refused> {
        let [
            time_high,
            time_low,
            priority,
            kind,
            high,
            low,
            crc_high,
            crc_low,
            ..,
        ] = *code;
        let number = u16::from_be_bytes([high, low]);
        // The current buffer cannot be named here (5.1), so it is not a type that can be used.
        let count = self.messages.count(kind);
        if count == 0 {
            return Err(error::MEMORY_TYPE.into());
        }
        if number == 0 || number > count {
            return Err(error::NUMBER.into());
        }
        // Reading: a row that is not used is one that is not valid. 5.7.17 also speaks of numbers
        // that are not populated, but 4.3.5 e does not.
        let row = self.messages.get((kind, number));
        if row.status != message::VALID {
            return Err(error::STATUS.into());
        }
        if row.crc != u16::from_be_bytes([crc_high, crc_low]) {
            return Err(error::CRC.into());
        }
        // Reading: equal is enough (5.1, 5.7.17, C.3.7.7). 3.6.5.4 alone says higher.
        if priority < self.current.priority {
            return Err(error::PRIORITY.into());
        }
        // Reading: a blank message leaves the sign dark, whatever the default background is.
        let (pages, used) = match kind {
            memory::BLANK | memory::SCHEDULE => (Vec::new(), BTreeSet::new()),
            _ => compose(&row.multi, &self.panel, &self.defaults, &self.graphics)?,
        };

        self.graphics.pin(&used);
        let (id, origin) = match kind {
            // What is on the sign is what the schedule says: blank message 1 (5.6.8.1). The
            // object for the table source never names the schedule (5.7.5).
            memory::SCHEDULE => (
                BLANK,
                Origin {
                    source: source::SCHEDULER,
                    ..origin
                },
            ),
            _ => ([kind, high, low, crc_high, crc_low], origin),
        };
        self.current = Current {
            id,
            multi: row.multi,
            owner: row.owner,
            priority: row.priority,
            crc: row.crc,
            pages,
            since: now,
            end: End::after(u16::from_be_bytes([time_high, time_low]), now),
            requester: origin.requester,
            source: origin.source,
            defaults: self.defaults.clone(),
        };
        self.activated = *code;
        self.note(code, Refused::from(error::NONE));
        Ok(())
    }

    /// Sets the objects about the last attempt (5.7.17 to 5.7.24).
    ///
    /// Reading: dmsActivateErrorMsgCode has the code of the last attempt even if it succeeded,
    /// because it explains the value of dmsActivateMsgError. A refusal that has nothing to do
    /// with the text also says that the text has no error.
    pub(crate) fn note(&mut self, code: &Code, outcome: Refused) {
        self.activation_error = outcome.error;
        self.activation_code = *code;
        self.syntax_error = outcome.syntax;
        self.syntax_position = outcome.position;
        self.message_error = outcome.error != error::NONE;
    }

    /// A message for a special occasion: the end of a message, a loss of power and so on.
    ///
    /// If it cannot be activated, the sign is blank. The document says so for the loss of
    /// communications and the end of a message (5.7.12, 5.7.15). Reading: also for the others.
    /// The objects keep the error.
    pub(crate) fn activate_by_itself(&mut self, id: Id, source: u8, now: Uptime) {
        let origin = Origin {
            source,
            requester: [0; 4],
        };
        // The message that was there before goes on, for the time that it has left. There is
        // one, its number is 1, and its checksum is zero (5.1).
        if id == [memory::CURRENT, 0, 1, 0, 0] {
            self.current.source = origin.source;
            self.current.requester = origin.requester;
            let code = own_code(self.current.id);
            self.activated = code;
            self.note(&code, Refused::from(error::NONE));
            return;
        }
        let code = own_code(id);
        if let Err(refused) = self.activate(&code, origin, now) {
            let code_of_blank = own_code(BLANK);
            // Never fails: blank messages are always valid, and the priority is the highest.
            let _ = self.activate(&code_of_blank, origin, now);
            self.note(&code, refused);
        }
    }

    /// Somebody at the sign activates a message of their own, for ever. It has the priority both
    /// for replacing the message before it and for staying.
    pub(crate) fn activate_locally(
        &mut self,
        multi: &[u8],
        priority: u8,
        now: Uptime,
    ) -> Result<(), Refused> {
        let place = self.messages.place_for_local();
        let Some(place @ (kind, number)) = place.filter(|_| storable(multi)) else {
            return Err(error::OTHER.into());
        };
        let mut next = self.clone();
        let row = crate::messages::Row::valid(multi, b"local", priority);
        let [high, low] = number.to_be_bytes();
        let [crc_high, crc_low] = row.crc.to_be_bytes();
        let id = [kind, high, low, crc_high, crc_low];
        let mut code = own_code(id);
        code[2] = priority;
        let outcome = match self.mode {
            mode::LOCAL => {
                next.messages.insert(place, row);
                let origin = Origin {
                    source: source::LOCAL,
                    requester: ITSELF,
                };
                next.activate(&code, origin, now)
            }
            // Clauses 4.3.3.1 e and 4.3.3.3 f.
            mode::OVERRIDE => Err(error::OVERRIDE_MODE.into()),
            _ => Err(error::CENTRAL_MODE.into()),
        };
        match outcome {
            Ok(()) => *self = next,
            Err(refused) => self.note(&code, refused),
        }
        outcome
    }

    /// Checks a message whose state is `validating` (4.3.4.3).
    pub(crate) fn validate(&mut self, place: Place) {
        use crate::codes::validation;
        let row = self.messages.get(place);
        let checked = compose(&row.multi, &self.panel, &self.defaults, &self.graphics);
        self.messages.finish(place, checked.is_ok());
        let (error, syntax, position) = match checked {
            Ok(_) => (validation::NONE, syntax::NONE, 0),
            Err(mistake) => (validation::SYNTAX, mistake.error, mistake.position),
        };
        self.validation_error = error;
        self.syntax_error = syntax;
        self.syntax_position = position;
    }
}
