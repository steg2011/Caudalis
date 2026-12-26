use std::collections::BTreeSet;
use std::time::Duration;

use caudalis_proto::{Now, Uptime};

use crate::calendar::{DeviceClock, to_bytes};
use crate::codes::{Refusal, fault};
use crate::face::{Annulus, Face, Lanterns};
use crate::faults::{FaultLog, Faults};
use crate::message::Message;
use crate::model::Model;
use crate::plan::Item;
use crate::store::{Kind, Store};

/// What the master ordered a sign to show, instead of its plan.
#[derive(Clone, Copy, Debug)]
pub enum Order {
    Frame(u8),
    Message {
        id: u8,
        since: Uptime,
        /// It was told to stop, but completes first (3.6.3.16).
        until: Option<Uptime>,
    },
}

/// A sign, which is also a group.
#[derive(Clone, Debug)]
pub struct Sign {
    pub model: Model,
    pub order: Option<Order>,
    pub plans: BTreeSet<u8>,
    pub enabled: bool,
    /// The level of manual dimming.
    pub dimming: Option<u8>,
    pub faults: Faults,
    /// The master turned the power off, so a repair does not turn it on.
    pub off_by_command: bool,
}

impl Sign {
    pub fn has_power(&self) -> bool {
        !self.faults.has(fault::POWERED_OFF)
    }
}

/// What a sign is showing, or would show if it could.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// The plan it comes from, or 0.
    pub plan: u8,
    pub item: Item,
    /// For how long.
    elapsed: Duration,
}

/// The signs, and everything that the commands of the application layer change.
#[derive(Clone, Debug)]
pub struct Application {
    pub signs: Vec<Sign>,
    pub store: Store,
    pub clock: DeviceClock,
    pub faults: Faults,
    pub log: FaultLog,
    pub facility_switch: bool,
    /// The application error of the last command, for the status replies (3.6.3.7). Asking for
    /// a status does not change it, or nobody would ever see it.
    pub error: u8,
}

impl Application {
    pub fn new(models: &[Model]) -> Self {
        let sign = |model: &Model| Sign {
            model: *model,
            order: None,
            plans: BTreeSet::new(),
            enabled: true,
            dimming: None,
            faults: Faults::default(),
            off_by_command: false,
        };
        Self {
            signs: models.iter().map(sign).collect(),
            store: Store::default(),
            clock: DeviceClock::default(),
            faults: Faults::default(),
            log: FaultLog::default(),
            facility_switch: false,
            error: 0,
        }
    }

    pub fn time(&self, now: Now) -> [u8; 7] {
        to_bytes(self.clock.read(now))
    }

    fn faults_of(&mut self, device: u8) -> Option<&mut Faults> {
        match usize::from(device).checked_sub(1) {
            None => Some(&mut self.faults),
            Some(index) => self.signs.get_mut(index).map(|sign| &mut sign.faults),
        }
    }

    /// Records that a fault of a device, or of the controller (0), began or ended.
    pub fn fault(&mut self, device: u8, code: u8, onset: bool, now: Now) {
        let time = self.time(now);
        let changed = self.faults_of(device).is_some_and(|faults| {
            if onset {
                faults.begin(code)
            } else {
                faults.end(code)
            }
        });
        if changed {
            self.log.add(device, code, onset, time);
        }
    }

    /// Repairs a device: ends all its faults but those that a repair does not end.
    pub fn repair(&mut self, device: u8, now: Now) {
        let sign = usize::from(device).checked_sub(1);
        let off = sign
            .and_then(|index| self.signs.get(index))
            .is_some_and(|sign| sign.off_by_command);
        let stays = |code: &u8| match device {
            0 => matches!(
                *code,
                fault::COMMUNICATIONS_TIME_OUT | fault::FACILITY_SWITCH
            ),
            _ => *code == fault::POWERED_OFF && off,
        };
        let mut codes = self
            .faults_of(device)
            .map_or_else(Vec::new, |faults| faults.active().to_vec());
        codes.retain(|code| !stays(code));
        for code in codes {
            self.fault(device, code, false, now);
        }
    }

    /// Notices what happened since the last time: the facility switch, and messages that have
    /// completed.
    pub fn catch_up(&mut self, now: Now) {
        self.fault(0, fault::FACILITY_SWITCH, self.facility_switch, now);
        for sign in &mut self.signs {
            if let Some(Order::Message {
                until: Some(until), ..
            }) = sign.order
                && now.uptime >= until
            {
                sign.order = None;
            }
        }
    }

    /// The plan of a sign that is active: enabled, and at a time when it runs. It is active
    /// also while an order overrides it (3.6.3.17).
    pub fn active_plan(&self, sign: &Sign, now: Now) -> Option<Shown> {
        let time = self.clock.read(now);
        sign.plans.iter().find_map(|id| {
            let (item, start) = self.store.plan(*id)?.at(time)?;
            let elapsed = u64::try_from(time.saturating_sub(start)).unwrap_or(0);
            Some(Shown {
                plan: *id,
                item,
                elapsed: Duration::from_millis(elapsed),
            })
        })
    }

    /// What a sign shows. A sign without power shows nothing, not even in its status. One that
    /// is disabled or broken still says what it would show (3.6.3.23).
    pub fn shown(&self, sign: &Sign, now: Now) -> Shown {
        let ordered = |item, elapsed| Shown {
            plan: 0,
            item,
            elapsed,
        };
        let nothing = ordered(Item::Blank, Duration::ZERO);
        if !sign.has_power() {
            return nothing;
        }
        match sign.order {
            Some(Order::Frame(id)) => ordered(Item::Frame(id), Duration::ZERO),
            Some(Order::Message { id, since, until })
                if until.is_none_or(|until| now.uptime < until) =>
            {
                ordered(Item::Message(id), now.uptime.since(since))
            }
            _ => self.active_plan(sign, now).unwrap_or(nothing),
        }
    }

    /// The frames that are lit, the lowest first, and the one whose turn it is, or 0.
    pub fn lit(&self, shown: Shown) -> (Vec<u8>, u8) {
        match shown.item {
            Item::Blank => (Vec::new(), 0),
            Item::Frame(id) => (vec![id], id),
            Item::Message(id) => self
                .store
                .message(id)
                .map_or((Vec::new(), 0), |message| message.lit(shown.elapsed)),
        }
    }

    /// See [`crate::Controller::face`].
    pub fn face(&self, sign: u8, now: Now) -> Option<Face> {
        let sign = self.signs.get(usize::from(sign).checked_sub(1)?)?;
        let dark = [
            fault::POWER_FAILURE,
            fault::POWERED_OFF,
            fault::DISPLAY_DRIVER,
        ]
        .iter()
        .any(|code| sign.faults.has(*code) || self.faults.has(*code));
        let lit = if dark || !sign.enabled {
            Vec::new()
        } else {
            self.lit(self.shown(sign, now)).0
        };
        let frames: Vec<_> = lit.iter().filter_map(|id| self.store.frame(*id)).collect();
        let (rows, columns) = sign.model.size();
        let mut face = Face {
            rows: rows.into(),
            columns: columns.into(),
            pixels: Vec::new(),
            lines: Vec::new(),
            annulus: Annulus::Off,
            lanterns: Lanterns::Off,
        };
        let (rows, columns) = (usize::from(rows), usize::from(columns));
        if sign.model.is_text() {
            // The document does not say how text falls on lines: the characters fill them from
            // the top left, one after another.
            let text = frames.last().map_or(&[] as &[u8], |frame| frame.text());
            let mut characters = text.iter().map(|byte| char::from(*byte));
            face.lines = (0..rows)
                .map(|_| {
                    let line = (0..columns).map(|_| characters.next().unwrap_or(' '));
                    line.collect()
                })
                .collect();
        } else {
            face.pixels = vec![0; rows * columns];
            for frame in &frames {
                frame.draw(sign.model, &mut face.pixels);
            }
        }
        // Of frames on top of each other, the highest that has a use for a device decides.
        for frame in &frames {
            if frame.annulus != Annulus::Off {
                face.annulus = frame.annulus;
            }
            if frame.lanterns != Lanterns::Off {
                face.lanterns = frame.lanterns;
            }
        }
        Some(face)
    }

    /// Whether something stored may be changed: not while a sign needs it, by itself or in a
    /// message, or a plan may. The document says it only of high resolution frames
    /// (3.6.3.30), but has error codes for the others as well. Storing the same again counts
    /// as a change.
    pub fn may_change(&self, kind: Kind, id: u8, now: Now) -> Result<(), Refusal> {
        let uses = |item: Item| match kind {
            Kind::Frame => self.store.uses_frame(item, id),
            Kind::Message => item == Item::Message(id),
            Kind::Plan => false,
        };
        let mut enabled = false;
        for sign in &self.signs {
            let active = self.active_plan(sign, now).map(|shown| shown.plan);
            if uses(self.shown(sign, now).item) {
                return Err(Refusal::Active);
            }
            for plan in &sign.plans {
                let part = match kind {
                    Kind::Plan => *plan == id,
                    _ => self
                        .store
                        .plan(*plan)
                        .is_some_and(|plan| plan.items().any(uses)),
                };
                if part && active == Some(*plan) {
                    return Err(Refusal::Active);
                }
                enabled |= part;
            }
        }
        if enabled {
            Err(Refusal::PlanEnabled)
        } else {
            Ok(())
        }
    }

    /// Whether a sign can show an item, and if not, why.
    pub fn fits(&self, item: Item, model: Model) -> Result<(), Refusal> {
        match item {
            Item::Blank => Ok(()),
            Item::Frame(id) => {
                let frame = self.store.frame(id).ok_or(Refusal::Undefined)?;
                frame.fits(model).map_err(|refusal| match refusal {
                    // The command is supported. It is the frame that is not of this sign.
                    Refusal::NotSupported => Refusal::SizeMismatch,
                    other => other,
                })
            }
            Item::Message(id) => {
                let message = self.store.message(id).ok_or(Refusal::Undefined)?;
                self.message_fits(message, model)
            }
        }
    }

    pub fn message_fits(&self, message: &Message, model: Model) -> Result<(), Refusal> {
        // Overlaying is done with pixels, which a text sign does not have.
        if message.overlays() && model.is_text() {
            return Err(Refusal::Overlay);
        }
        message
            .frames()
            .try_for_each(|frame| self.fits(Item::Frame(frame), model))
    }

    /// Whether at least one of the signs can show something. Frames are stored for the
    /// controller and not for a sign, so one is enough.
    pub fn any_sign(&self, fits: impl Fn(Model) -> Result<(), Refusal>) -> Result<(), Refusal> {
        let mut refusal = Refusal::NotSupported;
        for sign in &self.signs {
            match fits(sign.model) {
                Ok(()) => return Ok(()),
                // A sign of the right kind says more about what is wrong.
                Err(other) if refusal == Refusal::NotSupported => refusal = other,
                Err(_) => {}
            }
        }
        Err(refusal)
    }
}
