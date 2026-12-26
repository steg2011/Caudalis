use std::ops::Range;

use caudalis_proto::Now;

use crate::application::{Application, Order, Sign};
use crate::calendar;
use crate::codes::{Refusal, fault, mi};
use crate::frame::Frame;
use crate::message::Message;
use crate::plan::{Item, Plan};
use crate::store::Kind;

/// How a command that was carried out is answered (3.6.5).
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Acknowledge,
    Status,
    Data(Vec<u8>),
}

type Outcome = Result<Answer, Refusal>;

/// The highest level of dimming.
const BRIGHTEST: u8 = 16;

/// The entries of a command that has a number of them, `N` bytes each.
fn entries<const N: usize>(message: &[u8]) -> Result<&[[u8; N]], Refusal> {
    match message {
        [_, count, list @ ..] => match list.as_chunks::<N>() {
            (list, []) if !list.is_empty() && list.len() == usize::from(*count) => Ok(list),
            _ => Err(Refusal::Length),
        },
        _ => Err(Refusal::Length),
    }
}

/// A flag that is 0 or 1.
fn flag(byte: u8) -> Result<bool, Refusal> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Refusal::Syntax),
    }
}

impl Application {
    /// Carries out a command of a master with a session. It is carried out as a whole or not
    /// at all.
    pub fn command(&mut self, message: &[u8], now: Now) -> Outcome {
        let code = *message.first().ok_or(Refusal::Length)?;
        // With the switch, somebody at the cabinet decides what the signs show. What does not
        // change that is still done.
        let changes_signs = matches!(
            code,
            mi::SYSTEM_RESET
                | mi::DISPLAY_FRAME
                | mi::DISPLAY_MESSAGE
                | mi::ENABLE_PLAN
                | mi::DISABLE_PLAN
                | mi::SET_DIMMING
                | mi::POWER
                | mi::ENABLE_DEVICE
                | mi::DISPLAY_ATOMIC_FRAMES
        );
        if self.facility_switch && changes_signs {
            return Err(Refusal::FacilitySwitch);
        }
        let alone = |answer| match message {
            [_] => Ok(answer),
            _ => Err(Refusal::Length),
        };
        match code {
            mi::SYSTEM_RESET => self.reset(message, now),
            mi::UPDATE_TIME => self.update_time(message, now),
            mi::SET_TEXT_FRAME | mi::SET_GRAPHICS_FRAME | mi::SET_HIGH_RESOLUTION_FRAME => {
                self.set_frame(message, now)
            }
            mi::SET_MESSAGE => self.set_message(message, now),
            mi::SET_PLAN => self.set_plan(message, now),
            mi::DISPLAY_FRAME => self.display_frame(message),
            mi::DISPLAY_MESSAGE => self.display_message(message, now),
            mi::ENABLE_PLAN => self.enable_plan(message, now),
            mi::DISABLE_PLAN => self.disable_plan(message, now),
            mi::REQUEST_ENABLED_PLANS => alone(Answer::Data(self.enabled_plans())),
            mi::SET_DIMMING => self.set_dimming(message),
            mi::POWER => self.power(message, now),
            mi::ENABLE_DEVICE => self.enable_device(message),
            mi::REQUEST_STORED => self.request_stored(message),
            mi::RETRIEVE_FAULT_LOG => alone(Answer::Data(self.fault_log())),
            mi::RESET_FAULT_LOG => {
                alone(Answer::Acknowledge)?;
                self.log.reset();
                Ok(Answer::Acknowledge)
            }
            mi::EXTENDED_STATUS_REQUEST => alone(Answer::Data(self.extended_status(now))),
            mi::CONFIGURATION_REQUEST => alone(Answer::Data(self.configuration())),
            mi::DISPLAY_ATOMIC_FRAMES => self.display_atomic(message),
            // Known, but not for a sign controller: replies, highway radio, weather stations,
            // the reserved codes, and those of makers, of which we have none.
            0x00..=0x1D | 0x22 | 0x40..=0x48 | 0x80..=0x87 | 0xC0..=0xDF | 0xF0..=0xFF => {
                Err(Refusal::NotSupported)
            }
            _ => Err(Refusal::UnknownCode),
        }
    }

    /// The signs of a group. Group 0 is all of them.
    fn group(&self, group: u8) -> Result<Range<usize>, Refusal> {
        match usize::from(group) {
            0 => Ok(0..self.signs.len()),
            group if group <= self.signs.len() => Ok(group - 1..group),
            _ => Err(Refusal::UndefinedDevice),
        }
    }

    fn signs(&self, range: Range<usize>) -> &[Sign] {
        self.signs.get(range).unwrap_or(&[])
    }

    fn signs_mut(&mut self, range: Range<usize>) -> &mut [Sign] {
        self.signs.get_mut(range).unwrap_or(&mut [])
    }

    /// The only sign of a group. For plans a command goes to one group (3.6.3.17), so 0 is
    /// not a group here.
    fn single(&self, group: u8) -> Result<&Sign, Refusal> {
        let index = usize::from(group).checked_sub(1);
        index
            .and_then(|index| self.signs.get(index))
            .ok_or(Refusal::UndefinedDevice)
    }

    /// The signs of a group, which must all have power.
    fn powered(&self, group: u8) -> Result<Range<usize>, Refusal> {
        let range = self.group(group)?;
        if self.signs(range.clone()).iter().all(Sign::has_power) {
            Ok(range)
        } else {
            Err(Refusal::PowerOff)
        }
    }

    fn reset(&mut self, message: &[u8], now: Now) -> Outcome {
        let [_, group, level] = *message else {
            return Err(Refusal::Length);
        };
        let range = self.group(group)?;
        // From level 2 on, only for all groups together.
        if !matches!((group, level), (_, 0 | 1) | (0, 2 | 3 | 255)) {
            return Err(Refusal::Syntax);
        }
        for sign in self.signs_mut(range) {
            // A plan that is active shows again at once: only level 1 stops the plans.
            sign.order = None;
            sign.dimming = None;
            sign.enabled = true;
            if level >= 1 {
                sign.plans.clear();
            }
        }
        if level >= 2 {
            self.reset_faults(now);
        }
        if level >= 3 {
            self.store = Default::default();
        }
        // The factory settings of level 255 are those of the configuration.
        Ok(Answer::Acknowledge)
    }

    /// Forgets all faults. Those that are still there are found again at once.
    fn reset_faults(&mut self, now: Now) {
        self.log.reset();
        let time = self.time(now);
        let signs = self.signs.iter_mut().map(|sign| &mut sign.faults);
        for (device, faults) in (0..=u8::MAX).zip(std::iter::once(&mut self.faults).chain(signs)) {
            faults.show_a_change();
            for code in faults.active() {
                self.log.add(device, *code, true, time);
            }
        }
    }

    fn update_time(&mut self, message: &[u8], now: Now) -> Outcome {
        let time = message
            .get(1..)
            .and_then(|time| <[u8; 7]>::try_from(time).ok())
            .ok_or(Refusal::Length)?;
        let time = calendar::from_bytes(time).ok_or(Refusal::Syntax)?;
        self.clock.set(time, now);
        Ok(Answer::Acknowledge)
    }

    fn set_frame(&mut self, message: &[u8], now: Now) -> Outcome {
        let text = message.first() == Some(&mi::SET_TEXT_FRAME);
        if !text && self.signs.iter().all(|sign| sign.model.is_text()) {
            return Err(Refusal::NotSupported);
        }
        let (id, frame) = Frame::read(message)?;
        self.any_sign(|model| frame.fits(model))?;
        self.may_change(Kind::Frame, id, now)?;
        self.store.put_frame(id, message, frame);
        Ok(Answer::Status)
    }

    fn set_message(&mut self, bytes: &[u8], now: Now) -> Outcome {
        let (id, message) = Message::read(bytes)?;
        // The document does not say that the frames must be there first, but has an error code
        // for frames that are not.
        self.any_sign(|model| self.message_fits(&message, model))?;
        self.may_change(Kind::Message, id, now)?;
        self.store.put_message(id, bytes, message);
        Ok(Answer::Status)
    }

    fn set_plan(&mut self, message: &[u8], now: Now) -> Outcome {
        let (id, plan) = Plan::read(message)?;
        self.any_sign(|model| plan.items().try_for_each(|item| self.fits(item, model)))?;
        self.may_change(Kind::Plan, id, now)?;
        self.store.put_plan(id, message, plan);
        Ok(Answer::Status)
    }

    fn display_frame(&mut self, message: &[u8]) -> Outcome {
        let [_, group, frame] = *message else {
            return Err(Refusal::Length);
        };
        let range = self.powered(group)?;
        self.frame_for(range.clone(), frame)?;
        for sign in self.signs_mut(range) {
            sign.order = (frame != 0).then_some(Order::Frame(frame));
        }
        Ok(Answer::Acknowledge)
    }

    /// Whether signs can be told to show a frame. Frame 0 goes back to the plan.
    fn frame_for(&self, range: Range<usize>, frame: u8) -> Result<(), Refusal> {
        if frame == 0 {
            return Ok(());
        }
        let mut signs = self.signs(range).iter();
        signs.try_for_each(|sign| self.fits(Item::Frame(frame), sign.model))
    }

    fn display_message(&mut self, message: &[u8], now: Now) -> Outcome {
        let [_, group, id] = *message else {
            return Err(Refusal::Length);
        };
        let range = self.powered(group)?;
        if id != 0 {
            for sign in self.signs(range.clone()) {
                self.fits(Item::Message(id), sign.model)?;
            }
        }
        let started = Order::Message {
            id,
            since: now.uptime,
            until: None,
        };
        let store = &self.store;
        for sign in self.signs.get_mut(range).unwrap_or(&mut []) {
            sign.order = match sign.order {
                _ if id != 0 => Some(started),
                // Message 0: what is on completes first.
                Some(Order::Message {
                    id,
                    since,
                    until: None,
                }) => store.message(id).map(|message| {
                    let left = message.completes_in(now.uptime.since(since));
                    let until = Some(now.uptime + left);
                    Order::Message { id, since, until }
                }),
                Some(ending @ Order::Message { .. }) => Some(ending),
                Some(Order::Frame(_)) | None => None,
            };
        }
        self.catch_up(now);
        Ok(Answer::Acknowledge)
    }

    /// Different frames for the signs of a group, at one stroke (3.6.3.33).
    fn display_atomic(&mut self, message: &[u8]) -> Outcome {
        let [_, group, count, list @ ..] = message else {
            return Err(Refusal::Length);
        };
        let (list, []) = list.as_chunks::<2>() else {
            return Err(Refusal::Length);
        };
        if list.len() != usize::from(*count) {
            return Err(Refusal::Length);
        }
        let range = self.powered(*group)?;
        // Every sign of the group once. The document has no error code for another number,
        // apart from those of interlocking, which we do not have.
        let mut orders = vec![None; self.signs.len()];
        for [sign, frame] in list {
            let index = usize::from(*sign).wrapping_sub(1);
            if !range.contains(&index) {
                return Err(Refusal::UndefinedDevice);
            }
            match orders.get_mut(index) {
                Some(order @ None) => *order = Some(*frame),
                _ => return Err(Refusal::Syntax),
            }
        }
        if list.len() != range.len() {
            return Err(Refusal::Syntax);
        }
        for [sign, frame] in list {
            let index = usize::from(*sign).saturating_sub(1);
            self.frame_for(index..index + 1, *frame)?;
        }
        for (sign, order) in self.signs.iter_mut().zip(orders) {
            if let Some(frame) = order {
                sign.order = (frame != 0).then_some(Order::Frame(frame));
            }
        }
        Ok(Answer::Status)
    }

    fn enable_plan(&mut self, message: &[u8], now: Now) -> Outcome {
        let [_, group, id] = *message else {
            return Err(Refusal::Length);
        };
        let sign = self.single(group)?;
        if id == 0 {
            return self.disable_plan(message, now);
        }
        let plan = self.store.plan(id).ok_or(Refusal::Undefined)?;
        if sign.plans.contains(&id) {
            return Err(Refusal::PlanEnabled);
        }
        plan.items()
            .try_for_each(|item| self.fits(item, sign.model))?;
        // Two at the same hour cannot both be shown, and the document does not say which wins.
        let mut others = sign.plans.iter().filter_map(|id| self.store.plan(*id));
        if others.any(|other| other.overlaps(plan)) {
            return Err(Refusal::Overlay);
        }
        for sign in self.signs_mut(usize::from(group) - 1..usize::from(group)) {
            sign.plans.insert(id);
        }
        Ok(Answer::Acknowledge)
    }

    fn disable_plan(&mut self, message: &[u8], now: Now) -> Outcome {
        let [_, group, id] = *message else {
            return Err(Refusal::Length);
        };
        let sign = self.single(group)?;
        if id != 0 {
            self.store.plan(id).ok_or(Refusal::Undefined)?;
            if !sign.plans.contains(&id) {
                return Err(Refusal::PlanNotEnabled);
            }
        }
        // An active plan stays, and then so do all the others. Only a reset stops it.
        let active = self.active_plan(sign, now);
        if active.is_some_and(|active| id == 0 || active.plan == id) {
            return Err(Refusal::Active);
        }
        for sign in self.signs_mut(usize::from(group) - 1..usize::from(group)) {
            sign.plans.retain(|plan| id != 0 && *plan != id);
        }
        Ok(Answer::Acknowledge)
    }

    fn set_dimming(&mut self, message: &[u8]) -> Outcome {
        let list = entries::<3>(message)?;
        for [group, manual, level] in list {
            self.powered(*group)?;
            if flag(*manual)? && !(1..=BRIGHTEST).contains(level) {
                return Err(Refusal::Dimming);
            }
        }
        for [group, manual, level] in list {
            let range = self.group(*group)?;
            for sign in self.signs_mut(range) {
                sign.dimming = (*manual == 1).then_some(*level);
            }
        }
        Ok(Answer::Acknowledge)
    }

    /// Checks a list of groups and flags, and returns the signs of each.
    fn switches(&self, message: &[u8]) -> Result<Vec<(Range<usize>, bool)>, Refusal> {
        entries::<2>(message)?
            .iter()
            .map(|[group, on]| Ok((self.group(*group)?, flag(*on)?)))
            .collect()
    }

    fn power(&mut self, message: &[u8], now: Now) -> Outcome {
        for (range, on) in self.switches(message)? {
            for sign in self.signs_mut(range.clone()) {
                sign.off_by_command = !on;
                if !on {
                    // It comes back blank, or with its plan.
                    sign.order = None;
                }
            }
            for index in range {
                let device = u8::try_from(index + 1).unwrap_or(u8::MAX);
                self.fault(device, fault::POWERED_OFF, !on, now);
            }
        }
        Ok(Answer::Acknowledge)
    }

    fn enable_device(&mut self, message: &[u8]) -> Outcome {
        for (range, on) in self.switches(message)? {
            for sign in self.signs_mut(range) {
                sign.enabled = on;
            }
        }
        Ok(Answer::Acknowledge)
    }

    fn request_stored(&self, message: &[u8]) -> Outcome {
        let [_, kind, id] = *message else {
            return Err(Refusal::Length);
        };
        let kind = match kind {
            0 => Kind::Frame,
            1 => Kind::Message,
            2 => Kind::Plan,
            _ => return Err(Refusal::Syntax),
        };
        let bytes = self.store.bytes(kind, id).ok_or(Refusal::Undefined)?;
        Ok(Answer::Data(bytes.to_vec()))
    }
}
