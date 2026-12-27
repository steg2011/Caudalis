//! One controller and its signs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::Clock;
use caudalis_plugin_sdk::{Controller, Refused, Sign};
use caudalis_proto::field::OutputValue;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::{DeviceId, Uptime};
use tracing::{info, warn};

use crate::codes::{fault, readable, rejection};
use crate::face::Kind;
use crate::line::Line;
use crate::message::{self, Picture, Status};
use crate::packet::{Packet, Packets, after, data};

/// How often a packet is sent before the session is given up (TSI-SP-003 5.0, 3.3.2.6).
const TRIES: usize = 4;
/// What a controller said counts for so long.
const FRESH: Duration = Duration::from_millis(2_500);
/// How often a controller is asked whether the sign has changed, and the pause between.
const LOOKS: usize = 10;
const PAUSE: Duration = Duration::from_millis(15);
/// How long the driver waits before it logs in again, after a login that led to no session that works. The pause
/// doubles with each further one, up to the longest, as the agent does it with a sign that refuses (spec 007, A13).
/// The first login after a session that worked needs no pause (spec 039, A14).
const FIRST_LOGIN_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_LOGIN_PAUSE: Duration = Duration::from_secs(30);
/// How long a controller that did not take a face is left alone before the faces are offered again (spec 039, A15).
/// It is the longest pause before a login, so a controller that goes on refusing costs one exchange in that time.
const FACES_PAUSE: Duration = LONGEST_LOGIN_PAUSE;
/// How long a faulty sign that could not be made blank is left alone.
const BLANK_PAUSE: Duration = LONGEST_LOGIN_PAUSE;

const OFFLINE: u8 = 0x01;
const IN_USE: u8 = 0x0F;
const NO_FRAME: u8 = 0x13;

/// A sign of a controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignConfig {
    /// Its number at the controller. The driver commands the group with the same number.
    pub number: u8,
    /// What it can show.
    pub kind: Kind,
}

/// A controller. It has secrets in it, so it cannot be printed.
#[derive(Clone)]
pub struct StationConfig {
    /// Its address in the protocol.
    pub address: u8,
    /// One half of the secret for the password (3.4.1).
    pub seed_offset: u8,
    /// The other half.
    pub password_offset: u16,
    /// The frames that belong to the driver.
    pub frames: RangeInclusive<u8>,
    /// How long to wait for an answer before sending again: the timer T0 (3.3.2.6).
    pub answer_within: Duration,
    /// Its signs.
    pub signs: BTreeMap<DeviceId, SignConfig>,
}

impl StationConfig {
    /// Every face that some sign needs again and again.
    fn faces(&self) -> Vec<Picture> {
        let mut faces = Vec::new();
        for sign in self.signs.values() {
            for picture in sign
                .kind
                .values()
                .iter()
                .filter_map(|v| sign.kind.draw(v).ok())
            {
                if !faces.contains(&picture) {
                    faces.push(picture);
                }
            }
        }
        faces
    }

    /// Whether the driver can work with it.
    pub fn check(&self) -> Result<(), String> {
        let mut numbers = BTreeSet::new();
        for (device, sign) in &self.signs {
            sign.kind.fits().map_err(|e| format!("{device}: {e}"))?;
            if sign.number == 0 || !numbers.insert(sign.number) {
                return Err(format!("{device}: number {} is taken", sign.number));
            }
        }
        // One more for each sign, to have the next frame ready while it shows another one.
        let needed = self.faces().len() + self.signs.len() + 1;
        let frames = self.frames.clone().filter(|frame| *frame != 0).count();
        if frames < needed {
            return Err(format!(
                "its signs need {needed} frames, and there are {frames}"
            ));
        }
        Ok(())
    }
}

/// Why an exchange came to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Trouble {
    Silent,
    Rejected(u8),
    /// It said something that no controller should.
    Nonsense,
    /// There is no session, and it is not yet time to log in again. With it, why the last login led to nothing.
    Waiting(String),
}

impl From<Trouble> for Refused {
    fn from(trouble: Trouble) -> Self {
        Refused(match trouble {
            Trouble::Silent => "the controller does not answer".to_owned(),
            Trouble::Rejected(code) => rejection(code),
            Trouble::Nonsense => "the controller gave an answer that makes no sense".to_owned(),
            Trouble::Waiting(why) => format!("{why}, and the driver waits before it logs in again"),
        })
    }
}

/// What the driver knows of a frame in a controller.
struct Stored {
    revision: u8,
    /// `None` if the driver cannot make sense of it.
    picture: Option<Picture>,
    /// When it was last asked for, as a count.
    used: u64,
}

/// Drives the signs of one controller. Every call waits for the line, for no longer than it is told.
pub struct Station<L> {
    config: StationConfig,
    line: L,
    clock: Arc<dyn Clock>,
    packets: Packets,
    /// The numbers N(S) and N(R) of the next packet. `None` without a session.
    session: Option<(u8, u8)>,
    /// Not before this time does the driver log in again. `None` after a session that worked.
    login_from: Option<Uptime>,
    /// The pause after the next login, if that one leads to nothing too.
    login_pause: Duration,
    /// What the frames of the controller hold, as far as the driver knows. It is only good for one session.
    frames: BTreeMap<u8, Stored>,
    uses: u64,
    faces: Vec<Picture>,
    /// The controller did not take a face, so none is offered before this time.
    faces_from: Option<Uptime>,
    /// The last status, and when it came.
    heard: Option<(Uptime, Status)>,
    /// What each sign was last asked to show, and in which frame. Two texts may look the same.
    asked: BTreeMap<DeviceId, (Picture, OutputValue)>,
    /// A faulty sign could not be made blank, so that is not tried again before this time.
    blank_from: BTreeMap<u8, Uptime>,
    trouble: Option<Trouble>,
}

impl<L: Line> Station<L> {
    /// Does nothing yet. [`StationConfig::check`] should have passed.
    pub fn new(config: StationConfig, line: L, clock: Arc<dyn Clock>) -> Self {
        Self {
            faces: config.faces(),
            config,
            line,
            clock,
            packets: Packets::default(),
            session: None,
            login_from: None,
            login_pause: FIRST_LOGIN_PAUSE,
            frames: BTreeMap::new(),
            uses: 0,
            faces_from: None,
            heard: None,
            asked: BTreeMap::new(),
            blank_from: BTreeMap::new(),
            trouble: None,
        }
    }

    /// The controller's side of the line, for tests and simulations.
    pub fn line(&mut self) -> &mut L {
        &mut self.line
    }

    fn left(&self, until: Uptime) -> Duration {
        until.since(self.clock.now().uptime)
    }

    fn display(&mut self, sign: u8, picture: &Picture, until: Uptime) -> Result<(), Trouble> {
        let frame = self.store(picture, until)?;
        // Until the controller says so, nobody knows whether it has carried this out.
        if let Some((_, status)) = &mut self.heard {
            status.signs.retain(|s| s.sign != sign);
        }
        let done = self.command(&[message::DISPLAY, sign, frame], until);
        if done == Err(Trouble::Rejected(NO_FRAME)) {
            // The controller has forgotten it.
            self.frames.remove(&frame);
            self.ask(until)?;
            let frame = self.store(picture, until)?;
            self.command(&[message::DISPLAY, sign, frame], until)?;
        } else {
            done?;
        }
        for _ in 0..LOOKS {
            self.ask(until)?;
            if self.is_shown(sign, picture) {
                return Ok(());
            }
            if let Ok(bytes) = self.line.receive(PAUSE.min(self.left(until))) {
                self.packets.push(&bytes);
            }
        }
        Err(Trouble::Silent)
    }

    fn status(&self, sign: u8) -> Option<message::SignStatus> {
        let (_, status) = self.heard.as_ref()?;
        status.signs.iter().find(|s| s.sign == sign).copied()
    }

    /// Why a sign is faulty by the last status (spec 039, A8), in words: a fault of its own, or one of its
    /// controller. The same faults make it not healthy in [`Controller::signs`].
    fn faulty(&self, sign: u8) -> Option<String> {
        let (_, status) = self.heard.as_ref()?;
        if !readable(status.fault) {
            let fault = fault(status.fault);
            return Some(format!("the controller reports a fault: {fault}"));
        }
        let sign = self.status(sign).filter(|sign| !readable(sign.fault))?;
        Some(format!("the sign reports a fault: {}", fault(sign.fault)))
    }

    /// Whether a sign shows nothing, as far as the controller says: no frame, or the blank one of the driver.
    fn is_dark(&self, sign: u8, blank: &Picture) -> bool {
        let nothing = |status: message::SignStatus| {
            status.frame.0 == 0 && (status.message, status.plan) == (0, 0)
        };
        self.status(sign).is_some_and(nothing) || self.is_shown(sign, blank)
    }

    /// Makes a sign with a fault blank, which is what is safe on a sign that nobody can rely on (spec 043, A4).
    /// Says what became of it, in words for a refusal.
    fn make_blank(&mut self, device: &DeviceId, until: Uptime) -> &'static str {
        let Some(sign) = self.config.signs.get(device).copied() else {
            return "it is not known";
        };
        let value = OutputValue::blank();
        let Ok(blank) = sign.kind.draw(&value) else {
            return "it has no blank";
        };
        if self.is_dark(sign.number, &blank) {
            return "it is blank";
        }
        // Somebody at the controller has it, and the driver cannot change it.
        if !self.is_enabled(sign.number) {
            return "it is disabled, and shows what it did";
        }
        let now = self.clock.now().uptime;
        match self.display(sign.number, &blank, until) {
            Ok(()) => {
                warn!(%device, "a sign with a fault was made blank");
                self.asked.insert(device.clone(), (blank, value));
                self.blank_from.remove(&sign.number);
                "it was made blank"
            }
            Err(trouble) => {
                let Refused(reason) = trouble.into();
                warn!(%device, reason, "a sign with a fault could not be made blank");
                self.blank_from.insert(sign.number, now + BLANK_PAUSE);
                "it could not be made blank"
            }
        }
    }

    /// One sign with a fault that still shows something is made blank, without anybody asking. One at a time, so
    /// that a value that is to be shown now does not wait for long.
    fn blank_the_faulty(&mut self, until: Uptime) {
        let now = self.clock.now().uptime;
        let signs = self.config.signs.iter();
        let mut faulty = signs.filter(|(_, sign)| self.faulty(sign.number).is_some());
        let lit = faulty.find(|(_, sign)| {
            let waits = self.blank_from.get(&sign.number);
            let blank = sign.kind.draw(&OutputValue::blank());
            waits.is_none_or(|from| now >= *from)
                && self.is_enabled(sign.number)
                && blank.is_ok_and(|blank| !self.is_dark(sign.number, &blank))
        });
        if let Some(device) = lit.map(|(device, _)| device.clone()) {
            self.make_blank(&device, until);
        }
    }

    fn is_enabled(&self, sign: u8) -> bool {
        self.status(sign).is_some_and(|sign| sign.enabled)
    }

    /// What the controller says that a sign shows, as far as the driver knows the frame.
    fn picture(&self, sign: u8) -> Option<&Picture> {
        let (frame, revision) = self.status(sign).filter(|s| s.enabled)?.shows()?;
        let stored = self.frames.get(&frame)?;
        (stored.revision == revision)
            .then_some(stored.picture.as_ref())
            .flatten()
    }

    fn is_shown(&self, sign: u8, picture: &Picture) -> bool {
        self.picture(sign) == Some(picture)
    }

    /// Sees to it that the controller has a frame with this picture, and returns its number.
    fn store(&mut self, picture: &Picture, until: Uptime) -> Result<u8, Trouble> {
        self.uses += 1;
        let used = self.uses;
        let mine = self.config.frames.clone();
        let mut frames = self.frames.iter_mut();
        let has = |stored: &Stored| stored.picture.as_ref() == Some(picture);
        if let Some((frame, stored)) = frames.find(|(f, s)| mine.contains(f) && has(s)) {
            stored.used = used;
            return Ok(*frame);
        }
        let mut in_use = BTreeSet::new();
        loop {
            let frame = self.free_frame(&in_use);
            let frame = frame.ok_or(Trouble::Rejected(IN_USE))?;
            // If no answer comes, nobody knows what is in it.
            self.frames.remove(&frame);
            let revision = picture.revision();
            let set = message::set_frame(frame, revision, picture);
            match self.exchange(&set, &[message::STATUS], until) {
                // Part of a message or a plan of the controller.
                Err(Trouble::Rejected(IN_USE)) => in_use.insert(frame),
                answer => {
                    // A controller without a session has stored nothing, whatever it answers.
                    match message::status(&answer?) {
                        Some(status) if status.online => {}
                        Some(_) => return Err(Trouble::Rejected(OFFLINE)),
                        None => return Err(Trouble::Nonsense),
                    }
                    let picture = Some(picture.clone());
                    let stored = Stored {
                        revision,
                        picture,
                        used,
                    };
                    self.frames.insert(frame, stored);
                    return Ok(frame);
                }
            };
        }
    }

    /// A frame that no sign shows: one that nobody has asked for, or the one that has not been used for longest.
    fn free_frame(&self, in_use: &BTreeSet<u8>) -> Option<u8> {
        let status = self.heard.as_ref().map(|(_, status)| &status.signs);
        let shown: BTreeSet<u8> = status.into_iter().flatten().map(|s| s.frame.0).collect();
        let mine = self.config.frames.clone();
        let free = mine.filter(|frame| *frame != 0 && !shown.contains(frame));
        let used = |frame: &u8| self.frames.get(frame).map_or(0, |stored| stored.used);
        let needed = |frame: &u8| {
            let stored = self.frames.get(frame).and_then(|s| s.picture.as_ref());
            stored.is_some_and(|picture| self.faces.contains(picture))
        };
        free.filter(|frame| !in_use.contains(frame) && !needed(frame))
            .min_by_key(used)
    }

    fn ask(&mut self, until: Uptime) -> Result<(), Trouble> {
        let result = self.look(until);
        let trouble = result.clone().err();
        // A pause is no news: what led to it has been said, and is the reason that a pause gives.
        let waiting = matches!(trouble, Some(Trouble::Waiting(_)));
        if !waiting && trouble != self.trouble {
            let address = self.config.address;
            match &trouble {
                Some(trouble) => {
                    let Refused(reason) = trouble.clone().into();
                    warn!(address, reason, "no word from the controller");
                }
                None => info!(address, "the controller answers"),
            }
            self.trouble = trouble;
        }
        result
    }

    fn look(&mut self, until: Uptime) -> Result<(), Trouble> {
        if self.session.is_none() {
            let now = self.clock.now().uptime;
            if self.login_from.is_some_and(|from| now < from) {
                let why = self.trouble.clone().map(Refused::from);
                let why = why.map_or_else(|| "there is no session".to_owned(), |Refused(why)| why);
                return Err(Trouble::Waiting(why));
            }
            // Without time nothing is sent, and what was not tried makes no pause longer.
            if self.left(until).is_zero() {
                return Err(Trouble::Silent);
            }
            // Until a status comes in the new session, this login counts as one that led to nothing.
            self.login_from = Some(now + self.login_pause);
            self.login_pause = (self.login_pause * 2).min(LONGEST_LOGIN_PAUSE);
            self.open(until)?;
        }
        let answer = self.exchange(&[message::POLL], &[message::STATUS], until)?;
        let status = message::status(&answer).ok_or(Trouble::Nonsense)?;
        if !status.online {
            self.end();
            return Err(Trouble::Rejected(OFFLINE));
        }
        // The session works.
        self.login_from = None;
        self.login_pause = FIRST_LOGIN_PAUSE;
        let mine: BTreeSet<_> = self.config.signs.values().map(|s| s.number).collect();
        let shown = status.signs.iter().filter(|s| mine.contains(&s.sign));
        let shown: BTreeSet<_> = shown.filter_map(message::SignStatus::shows).collect();
        self.heard = Some((self.clock.now().uptime, status));
        for (frame, revision) in shown {
            if self.frames.get(&frame).map(|f| f.revision) != Some(revision) {
                self.fetch(frame, revision, until)?;
            }
        }
        Ok(())
    }

    /// Asks for a frame that the driver has not stored itself, or that somebody has changed.
    fn fetch(&mut self, frame: u8, revision: u8, until: Uptime) -> Result<(), Trouble> {
        self.frames.remove(&frame);
        // A frame of any kind, or of high resolution (3.6.3.24), which the driver does not read.
        let kinds = [message::TEXT, message::GRAPHICS, message::DETAILED];
        let picture = match self.exchange(&[message::FETCH, 0, frame], &kinds, until) {
            Ok(answer) => message::stored(&answer)
                .filter(|(number, version, _)| (*number, *version) == (frame, revision))
                .map(|(_, _, picture)| picture),
            Err(Trouble::Rejected(code)) if code != OFFLINE => None,
            Err(trouble) => return Err(trouble),
        };
        let used = self.uses;
        self.frames.insert(
            frame,
            Stored {
                revision,
                picture,
                used,
            },
        );
        Ok(())
    }

    /// 3.4.1.
    fn open(&mut self, until: Uptime) -> Result<(), Trouble> {
        let first = self.log_in(until);
        if !matches!(first, Err(Trouble::Rejected(_))) {
            return first;
        }
        // The seed may have been the answer to an earlier question, so what is still on its way must not count.
        self.packets.clear();
        self.line.reset();
        self.log_in(until)
    }

    fn log_in(&mut self, until: Uptime) -> Result<(), Trouble> {
        let seed = self.exchange(&[message::START], &[message::SEED], until)?;
        let [_, seed] = seed[..] else {
            return Err(Trouble::Nonsense);
        };
        let (seed_offset, password_offset) = (self.config.seed_offset, self.config.password_offset);
        let password = message::password(seed, seed_offset, password_offset);
        let [high, low] = password.to_be_bytes();
        self.command(&[message::PASSWORD, high, low], until)?;
        self.session = Some((0, 0));
        // The sign may have been repaired or replaced since the controller refused a face (spec 039, A15).
        self.faces_from = None;
        Ok(())
    }

    /// The session is over, or was found dead. The controller may have restarted or been replaced, so what the driver
    /// stored on it counts as forgotten, and is stored again before it is displayed (spec 039, A13).
    fn end(&mut self) {
        self.session = None;
        self.frames.clear();
    }

    /// Something that the controller only has to acknowledge.
    fn command(&mut self, message: &[u8], until: Uptime) -> Result<(), Trouble> {
        self.exchange(message, &[message::DONE], until).map(drop)
    }

    /// Sends a message until its answer comes, one of these kinds.
    fn exchange(
        &mut self,
        message: &[u8],
        kinds: &[u8],
        until: Uptime,
    ) -> Result<Vec<u8>, Trouble> {
        for _ in 0..TRIES {
            if self.left(until).is_zero() {
                break;
            }
            if let Some(answer) = self.attempt(message, kinds, until) {
                let offline = match answer[..] {
                    [message::REJECT, _, code] => code == OFFLINE,
                    [message::STATUS, online, ..] => online == 0,
                    _ => false,
                };
                match self.session {
                    Some((sent, received)) if !offline => {
                        self.session = Some((after(sent), after(received)));
                    }
                    _ => self.end(),
                }
                return match answer[..] {
                    [message::REJECT, _, code] => Err(Trouble::Rejected(code)),
                    _ => Ok(answer),
                };
            }
        }
        // The controller may have had the packet or not, so nobody knows the next number (spec 039, A9).
        self.end();
        self.packets.clear();
        self.line.reset();
        Err(Trouble::Silent)
    }

    /// Sends a message once.
    fn attempt(&mut self, message: &[u8], kinds: &[u8], until: Uptime) -> Option<Vec<u8>> {
        let (send, receive) = self.session.unwrap_or_default();
        let packet = data(send, receive, self.config.address, message);
        self.line.send(&packet, self.left(until)).ok()?;
        loop {
            while let Some(packet) = self.packets.next() {
                match packet {
                    Packet::Data {
                        sent,
                        received,
                        address,
                        message: answer,
                    } if address == self.config.address => {
                        let to_this = match answer[..] {
                            [message::REJECT, kind, _] | [message::DONE, kind] => {
                                Some(&kind) == message.first()
                            }
                            // Neither has another length. One that is cut short says nothing, and above
                            // all not that it was done.
                            [message::REJECT | message::DONE, ..] => false,
                            _ => true,
                        };
                        let wanted = answer
                            .first()
                            .is_some_and(|kind| *kind == message::REJECT || kinds.contains(kind));
                        // A controller without a session has no numbers (3.3.2.1).
                        let offline = matches!(
                            answer[..],
                            [message::REJECT, _, OFFLINE] | [message::STATUS, 0, ..]
                        );
                        let next = (sent, received) == (receive, after(send));
                        if to_this && wanted && (next || offline || self.session.is_none()) {
                            return Some(answer);
                        }
                    }
                    Packet::Nak { received, address } if address == self.config.address => {
                        if let Some((send, _)) = &mut self.session {
                            *send = received;
                        }
                        return None;
                    }
                    _ => {}
                }
            }
            // On a line that never falls silent, with noise or with packets for others, something comes
            // every time. Without this end the thread of the controller would wait here for ever, and
            // its signs would be said to be well for as long.
            let left = self.left(until);
            if left.is_zero() {
                return None;
            }
            let within = self.config.answer_within.min(left);
            match self.line.receive(within) {
                Ok(bytes) if !bytes.is_empty() => self.packets.push(&bytes),
                _ => return None,
            }
        }
    }
}

impl<L: Line> Controller for Station<L> {
    fn show(
        &mut self,
        device: &DeviceId,
        value: &OutputValue,
        until: Uptime,
    ) -> Result<(), Refused> {
        let sign = self.config.signs.get(device);
        let sign = *sign.ok_or_else(|| Refused("there is no such sign".to_owned()))?;
        let picture = sign.kind.draw(value)?;
        // This also brings the faults as they are now, so one that has just ended refuses nothing.
        self.ask(until)?;
        // A faulty sign may not show what it is told, so it shows nothing: it is made blank, and the value is
        // refused (spec 039, A8; spec 043, A4). Blank itself is carried out as for any sign.
        let blank = matches!(value.value, Some(Value::Blank(_)));
        if let Some(fault) = self.faulty(sign.number).filter(|_| !blank) {
            let became = self.make_blank(device, until);
            return Err(Refused(format!("{fault}; {became}")));
        }
        if !self.is_shown(sign.number, &picture) {
            if !self.is_enabled(sign.number) {
                return Err(Refused("the sign is disabled at its controller".to_owned()));
            }
            self.display(sign.number, &picture, until)?;
        }
        self.asked.insert(device.clone(), (picture, value.clone()));
        Ok(())
    }

    fn poll(&mut self, until: Uptime) -> Result<(), Refused> {
        self.ask(until)?;
        self.blank_the_faulty(until);
        Ok(())
    }

    fn prepare(&mut self, until: Uptime) -> bool {
        let now = self.clock.now().uptime;
        if self.session.is_none() || self.faces_from.is_some_and(|from| now < from) {
            return false;
        }
        let known: Vec<_> = self
            .frames
            .values()
            .filter_map(|s| s.picture.as_ref())
            .collect();
        let missing = self
            .faces
            .iter()
            .find(|face| !known.contains(face))
            .cloned();
        let Some(face) = missing else {
            return false;
        };
        match self.store(&face, until) {
            Ok(_) => true,
            Err(Trouble::Rejected(code)) if code != OFFLINE => {
                let (address, reason) = (self.config.address, rejection(code));
                warn!(
                    address,
                    reason, "the controller does not take the faces of its signs"
                );
                self.faces_from = Some(now + FACES_PAUSE);
                false
            }
            Err(_) => false,
        }
    }

    fn signs(&self) -> Vec<Sign> {
        let now = self.clock.now().uptime;
        let heard = self.heard.as_ref();
        let heard = heard.filter(|(at, _)| now.since(*at) < FRESH);
        let fault = heard.map(|(_, status)| status.fault);
        let signs = self.config.signs.iter().map(|(device, config)| {
            let status = heard.and_then(|_| self.status(config.number));
            let picture = status.and_then(|_| self.picture(config.number));
            let shows = picture.and_then(|picture| match self.asked.get(device) {
                Some((asked, value)) if asked == picture => Some(value.clone()),
                _ => config.kind.read(picture),
            });
            Sign {
                device: device.clone(),
                shows,
                healthy: fault.is_some_and(readable)
                    && status.is_some_and(|s| s.enabled && readable(s.fault)),
            }
        });
        signs.collect()
    }
}
