//! One sign.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::Clock;
use caudalis_plugin_sdk::{Controller, Refused, Sign};
use caudalis_proto::field::OutputValue;
use caudalis_proto::{DeviceId, Uptime};
use tracing::{info, warn};

use crate::checksum::checksum;
use crate::codes::{self, PIXELS, faults};
use crate::face::{Graphic as Drawn, Kind, Picture, Scheme, in_multi};
use crate::line::Line;
use crate::objects::{self, BLANK, CURRENT, Graphic, Message, graphic_status, status};
use crate::snmp::{self, Error, Name, Value};

/// How often a request is sent before the driver gives up.
const TRIES: usize = 4;
/// What a sign said counts for so long.
const FRESH: Duration = Duration::from_millis(2_500);
/// How often a sign is asked whether it is ready, and the pause between.
const LOOKS: usize = 10;
const PAUSE: Duration = Duration::from_millis(15);
/// How long a faulty sign that could not be made blank is left alone.
const BLANK_PAUSE: Duration = Duration::from_secs(30);

/// A7 of spec 040: high enough to replace anything, and for ever.
const ACTIVATION_PRIORITY: u8 = 255;
const FOR_EVER: u16 = u16::MAX;
/// A person at the sign can still replace it.
const RUN_TIME_PRIORITY: u8 = 128;
/// Who has written the messages and graphics.
const OWNER: &[u8] = b"Caudalis";
/// `local` of the control mode (5.7.1).
const LOCAL: i64 = 2;

/// Where a sign keeps the messages of the driver (5.6.8.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    /// It is still there after a loss of power.
    Changeable,
    /// It is not, and does not wear out.
    Volatile,
}

impl Memory {
    fn number(self) -> u8 {
        match self {
            Memory::Changeable => 3,
            Memory::Volatile => 4,
        }
    }
}

/// A sign. It has a secret in it, so it cannot be printed.
#[derive(Clone)]
pub struct SignConfig {
    /// Its name on the platform.
    pub device: DeviceId,
    /// What it can show.
    pub kind: Kind,
    /// The community name that may read and write.
    pub community: String,
    /// Where the driver puts its messages.
    pub memory: Memory,
    /// The messages there that belong to the driver.
    pub messages: RangeInclusive<u16>,
    /// The graphics that belong to the driver. A message sign needs none.
    pub graphics: RangeInclusive<u8>,
    /// How long to wait for an answer before asking again.
    pub answer_within: Duration,
}

impl SignConfig {
    /// Every value with a picture of its own.
    fn faces(&self) -> Vec<Vec<u8>> {
        let mut faces = Vec::new();
        for value in self.kind.values() {
            if let Ok(Picture::Pixels(pixels)) = self.kind.draw(&value) {
                faces.push(pixels);
            }
        }
        faces
    }

    /// Whether the driver can work with it.
    pub fn check(&self) -> Result<(), String> {
        let device = &self.device;
        self.kind.fits().map_err(|e| format!("{device}: {e}"))?;
        let (first, last) = (*self.messages.start(), *self.messages.end());
        if first == 0 || last <= first {
            return Err(format!("{device}: the driver needs two messages or more"));
        }
        // One more, for a face whose row has an old picture that is on the sign now.
        let faces = self.faces().len();
        let needed = if faces == 0 { 0 } else { faces + 1 };
        let graphics = self.graphics.clone().filter(|row| *row != 0).count();
        if graphics < needed {
            return Err(format!(
                "{device} needs {needed} graphics, and there are {graphics}"
            ));
        }
        Ok(())
    }
}

/// Why something came to nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Trouble {
    Silent,
    /// The sign does not do it, for a reason that an operator can read.
    Refused(String),
    /// The sign has lost a message or a picture that the driver relied on.
    Lost,
    /// It said something that no sign should.
    Nonsense,
    /// There was no time left to ask. It says nothing about the sign.
    Late,
}

impl From<Trouble> for Refused {
    fn from(trouble: Trouble) -> Self {
        Refused(match trouble {
            Trouble::Silent => "the sign does not answer".to_owned(),
            Trouble::Refused(reason) => reason,
            Trouble::Lost => "the sign has lost the message".to_owned(),
            Trouble::Late => "the sign needs more time".to_owned(),
            Trouble::Nonsense => "the sign gave an answer that makes no sense".to_owned(),
        })
    }
}

/// What does not change while a sign is on.
#[derive(Clone, Copy, Debug)]
struct Facts {
    pixels: i64,
    scheme: Scheme,
    block: usize,
}

/// What the sign last said of itself.
struct Heard {
    at: Uptime,
    /// The message on it, in MULTI. `None` if it cannot be read.
    shown: Option<String>,
    local: bool,
    /// What is wrong with it, if it is faulty (A10 of spec 040).
    fault: Option<String>,
}

/// Something that takes many exchanges. It goes on where it stopped, however often it is interrupted.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Task {
    /// Store the face with this index.
    Draw(usize),
    /// Store this message in this row.
    Write(u16, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// It may be there already.
    Look,
    Open,
    IsOpen,
    Describe,
    /// Only for a row that somebody else may have used: no beacon and no pixel service.
    Clear(usize),
    /// A part of the pixels, from 1.
    Fill(u8),
    Close,
    IsClosed,
}

/// Drives one sign.
pub struct Station<L> {
    config: SignConfig,
    line: L,
    clock: Arc<dyn Clock>,
    request: i32,
    facts: Option<Facts>,
    faces: Vec<Vec<u8>>,
    /// The faces that the sign has.
    drawn: BTreeSet<usize>,
    /// The face that is in the spare row, because its own was in use.
    spare: Option<usize>,
    /// The messages that the sign has, and when each was last used, as a count.
    written: BTreeMap<u16, (String, u64)>,
    /// Rows in which nothing is left of anybody else.
    clear: BTreeSet<u16>,
    uses: u64,
    task: Option<(Task, Step)>,
    /// The sign does not take the faces, so there is no use in going on.
    faces_refused: bool,
    /// A faulty sign could not be made blank, so that is not tried again before this time.
    blank_from: Option<Uptime>,
    heard: Option<Heard>,
    /// What it was last asked to show, and in which words. Two texts may look the same.
    asked: Option<(String, OutputValue)>,
    trouble: Option<Trouble>,
    /// How many requests in a row the sign has left without an answer, each for all the time it has for one.
    unanswered: usize,
}

impl<L: Line> Station<L> {
    /// Does nothing yet. [`SignConfig::check`] should have passed. `random` tells its requests from those of the
    /// driver that ran before.
    pub fn new(config: SignConfig, line: L, clock: Arc<dyn Clock>, random: u64) -> Self {
        Self {
            faces: config.faces(),
            config,
            line,
            clock,
            request: i32::try_from(random >> 34).unwrap_or(0),
            facts: None,
            drawn: BTreeSet::new(),
            spare: None,
            written: BTreeMap::new(),
            clear: BTreeSet::new(),
            uses: 0,
            task: None,
            faces_refused: false,
            blank_from: None,
            heard: None,
            asked: None,
            trouble: None,
            unanswered: 0,
        }
    }

    /// The sign's side of the line, for tests and simulations.
    pub fn line(&mut self) -> &mut L {
        &mut self.line
    }

    fn left(&self, until: Uptime) -> Duration {
        until.since(self.clock.now().uptime)
    }

    /// Sends a request until its answer comes. The sign is silent once it has left [`TRIES`] requests in a row
    /// without an answer, also if they were not all of one call. If the time is up before that, nothing is known of
    /// the sign, and nothing is forgotten.
    fn exchange(
        &mut self,
        request: impl Fn(&str, i32) -> Vec<u8>,
        until: Uptime,
    ) -> Result<Result<Vec<(Name, Value)>, Error>, Trouble> {
        // A request that nobody waits for may be carried out or not.
        if self.left(until) < self.config.answer_within {
            return Err(Trouble::Late);
        }
        self.request = self.request.wrapping_add(1) & i32::MAX;
        let datagram = request(&self.config.community, self.request);
        while self.unanswered < TRIES {
            if self.left(until).is_zero() {
                return Err(Trouble::Late);
            }
            if self.line.send(&datagram).is_err() {
                self.unanswered += 1;
                continue;
            }
            let wait = self.config.answer_within.min(self.left(until));
            let next = self.clock.now().uptime + wait;
            // An answer to an earlier request may still come.
            while !self.left(next).is_zero() {
                let within = self.left(next);
                let Ok(Some(bytes)) = self.line.receive(within) else {
                    break;
                };
                let answer = snmp::answer(&bytes, &self.config.community);
                if let Some(answer) = answer.filter(|answer| answer.id == self.request) {
                    self.unanswered = 0;
                    return Ok(answer.values);
                }
            }
            // The answer to a request that was cut short may be on its way.
            if wait < self.config.answer_within {
                return Err(Trouble::Late);
            }
            self.unanswered += 1;
        }
        self.unanswered = 0;
        // It may have been off, and may be another sign when it comes back.
        self.heard = None;
        self.facts = None;
        self.drawn.clear();
        self.written.clear();
        self.clear.clear();
        self.faces_refused = false;
        self.task = None;
        Err(Trouble::Silent)
    }

    /// Asks for objects. `Err` inside if the sign has one of them not.
    fn try_get(
        &mut self,
        names: &[Name],
        until: Uptime,
    ) -> Result<Result<Vec<Value>, Error>, Trouble> {
        let answer = self.exchange(|community, id| snmp::get(community, id, names), until)?;
        let Ok(values) = answer else {
            return Ok(answer.map(|_| Vec::new()));
        };
        if !values.iter().map(|(name, _)| name).eq(names) {
            return Err(Trouble::Nonsense);
        }
        Ok(Ok(values.into_iter().map(|(_, value)| value).collect()))
    }

    fn get(&mut self, names: &[Name], until: Uptime) -> Result<Vec<Value>, Trouble> {
        self.try_get(names, until)?.map_err(|error| {
            let reason = format!("the sign cannot tell its state: {error:?}");
            Trouble::Refused(reason)
        })
    }

    /// Asks for one number.
    fn number(&mut self, name: Name, until: Uptime) -> Result<i64, Trouble> {
        let values = self.get(&[name], until)?;
        let number = values.first().and_then(Value::number);
        number.ok_or(Trouble::Nonsense)
    }

    fn set(
        &mut self,
        bindings: &[(Name, Value)],
        until: Uptime,
    ) -> Result<Result<(), Error>, Trouble> {
        let answer = self.exchange(|community, id| snmp::set(community, id, bindings), until)?;
        Ok(answer.map(drop))
    }

    /// What the driver has to know before it can work with a sign.
    fn learn(&mut self, until: Uptime) -> Result<Facts, Trouble> {
        if let Some(facts) = self.facts {
            return Ok(facts);
        }
        let size = self.get(&[objects::height(), objects::width()], until)?;
        let [Some(rows), Some(columns)] = [0, 1].map(|n: usize| size.get(n)?.number()) else {
            return Err(Trouble::Nonsense);
        };
        let mut facts = Facts {
            pixels: rows.saturating_mul(columns),
            scheme: Scheme::Classic,
            block: 0,
        };
        if let Some(expected) = self.config.kind.size() {
            if (rows, columns) != (expected.0.into(), expected.1.into()) {
                return Err(Trouble::Refused(format!(
                    "the sign has {rows} by {columns} pixels, and not {} by {} as configured",
                    expected.0, expected.1
                )));
            }
            let names = [
                objects::colour_scheme(),
                objects::most_graphics(),
                objects::largest_graphic(),
                objects::block_size(),
            ];
            let unable = |why: &str| Trouble::Refused(format!("the sign cannot show faces: {why}"));
            let Ok(answer) = self.try_get(&names, until)? else {
                return Err(unable("it takes no graphics"));
            };
            let numbers: Vec<_> = answer.iter().filter_map(Value::number).collect();
            let [scheme, graphics, largest, block] = numbers[..] else {
                return Err(Trouble::Nonsense);
            };
            facts.scheme = match scheme {
                3 => Scheme::Classic,
                4 => Scheme::Full,
                _ => return Err(unable("it has one colour only")),
            };
            let last = self.own_row(self.faces.len());
            if graphics < i64::from(last) {
                return Err(unable(&format!("it has room for {graphics} graphics only")));
            }
            let size = Drawn::new(expected, facts.scheme, &vec![0; self.faces[0].len()]);
            let size = size.pixels.len();
            facts.block = usize::try_from(block).unwrap_or(0);
            let blocks = size.checked_div(facts.block).unwrap_or(usize::MAX);
            if i64::try_from(size).unwrap_or(i64::MAX) > largest || blocks >= 255 {
                return Err(unable(&format!("a graphic of {size} bytes is too large")));
            }
        }
        self.facts = Some(facts);
        Ok(facts)
    }

    /// Asks the sign how it is.
    fn ask(&mut self, until: Uptime) -> Result<(), Trouble> {
        let result = self.look(until);
        if result == Err(Trouble::Late) {
            // Of a sign that was silent when it was last asked, that is still what there is to say.
            let silent = self.trouble.clone().filter(|was| *was == Trouble::Silent);
            return Err(silent.unwrap_or(Trouble::Late));
        }
        let trouble = result.clone().err();
        if trouble != self.trouble {
            let device = self.config.device.as_str();
            match &trouble {
                Some(trouble) => {
                    let Refused(reason) = trouble.clone().into();
                    warn!(device, reason, "the sign is lost");
                }
                None => info!(device, "the sign answers"),
            }
            self.trouble = trouble;
        }
        result
    }

    fn look(&mut self, until: Uptime) -> Result<(), Trouble> {
        let result = self.learn(until).and_then(|facts| {
            let names = [
                objects::message(Message::Text, CURRENT, 1),
                objects::control_mode(),
                objects::errors(),
            ];
            let answer = self.get(&names, until)?;
            let [shown, mode, errors] = &answer[..] else {
                return Err(Trouble::Nonsense);
            };
            let (shown, mode, errors) = (shown.octets(), mode.number(), errors.number());
            let (Some(shown), Some(mode), Some(errors)) = (shown, mode, errors) else {
                return Err(Trouble::Nonsense);
            };
            // A few dark pixels do no harm.
            let failed = if errors & PIXELS == 0 {
                0
            } else {
                self.number(objects::failed_pixels(), until)?
            };
            let mut faults = faults(errors);
            if failed.saturating_mul(100) > facts.pixels {
                faults.push("failed pixels");
            }
            Ok(Heard {
                at: self.clock.now().uptime,
                shown: String::from_utf8(shown.to_vec()).ok(),
                local: mode == LOCAL,
                fault: (!faults.is_empty()).then(|| faults.join(", ")),
            })
        });
        match result {
            Err(Trouble::Late) => Err(Trouble::Late),
            result => {
                self.heard = None;
                self.heard = Some(result?);
                Ok(())
            }
        }
    }

    /// Makes a sign with a fault blank, which is what is safe on a sign that nobody can rely on (spec 043, A4).
    /// Says what became of it, in words for a refusal.
    fn make_blank(&mut self, until: Uptime) -> &'static str {
        let Some(heard) = &self.heard else {
            return "nobody knows what it shows";
        };
        if heard.shown.as_deref() == Some("") {
            return "it is blank";
        }
        // The driver never overrides that switch (A9 of spec 040).
        if heard.local {
            return "somebody at the sign has taken it over, and it shows what it did";
        }
        let device = self.config.device.clone();
        let done = self.learn(until).and_then(|facts| {
            match self.display(&Picture::Blank, facts, until) {
                // Once more, from the beginning.
                Err(Trouble::Lost) => self.display(&Picture::Blank, facts, until),
                other => other,
            }
        });
        match done {
            Ok(message) => {
                warn!(%device, "a sign with a fault was made blank");
                self.asked = Some((message, OutputValue::blank()));
                self.blank_from = None;
                "it was made blank"
            }
            Err(trouble) => {
                let Refused(reason) = trouble.into();
                warn!(%device, reason, "a sign with a fault could not be made blank");
                self.blank_from = Some(self.clock.now().uptime + BLANK_PAUSE);
                "it could not be made blank"
            }
        }
    }

    fn shown(&self) -> Option<&str> {
        self.heard.as_ref()?.shown.as_deref()
    }

    /// The row of the graphic with a face, which has the same number.
    fn row(&self, face: usize) -> u8 {
        self.own_row(if self.spare == Some(face) {
            self.faces.len()
        } else {
            face
        })
    }

    /// A row for each face, and then the spare one.
    fn own_row(&self, face: usize) -> u8 {
        let mut rows = self.config.graphics.clone().filter(|row| *row != 0);
        // There are enough, or the configuration would not have passed.
        rows.nth(face).unwrap_or(u8::MAX)
    }

    fn drawing(&self, face: usize, scheme: Scheme) -> Option<Drawn> {
        let size = self.config.kind.size()?;
        Some(Drawn::new(size, scheme, self.faces.get(face)?))
    }

    /// The message that shows a face. The sign compares the checksum with that of its pixels (6.4.8).
    fn message_with(&self, face: usize, scheme: Scheme) -> Option<String> {
        self.message_in(self.row(face), face, scheme)
    }

    fn message_in(&self, row: u8, face: usize, scheme: Scheme) -> Option<String> {
        let checksum = self.drawing(face, scheme)?.checksum(row);
        Some(format!("[g{row},1,1,{checksum:04X}]"))
    }

    /// The face that a message shows, also if it is one of the driver that ran before.
    fn face_in(&self, message: &str) -> Option<usize> {
        let scheme = self.facts?.scheme;
        let spare = self.own_row(self.faces.len());
        (0..self.faces.len()).find(|face| {
            [self.own_row(*face), spare]
                .into_iter()
                .any(|row| self.message_in(row, *face, scheme).as_deref() == Some(message))
        })
    }

    /// The words that have the sign show a picture. Blank has none.
    fn words(&self, picture: &Picture, facts: Facts) -> Result<String, Trouble> {
        match picture {
            Picture::Blank => Ok(String::new()),
            Picture::Text(lines) => Ok(in_multi(lines)),
            Picture::Pixels(_) => {
                let face = self.face_of(picture);
                let words = face.and_then(|face| self.message_with(face, facts.scheme));
                words.ok_or_else(|| Trouble::Refused("the sign has no such face".to_owned()))
            }
        }
    }

    /// Which face a picture is.
    fn face_of(&self, picture: &Picture) -> Option<usize> {
        let Picture::Pixels(pixels) = picture else {
            return None;
        };
        self.faces.iter().position(|face| face == pixels)
    }

    /// Returns the message that the sign shows then.
    fn display(
        &mut self,
        picture: &Picture,
        facts: Facts,
        until: Uptime,
    ) -> Result<String, Trouble> {
        if let Some(face) = self.face_of(picture)
            && !self.drawn.contains(&face)
        {
            self.finish(Task::Draw(face), until)?;
        }
        // Not before, because the picture may have gone to the spare row.
        let words = self.words(picture, facts)?;
        let message = words.as_str();
        let (memory, row, sum) = if message.is_empty() {
            // Row 128 of the blank messages has the priority 128, and no checksum (5.6.8.1).
            (BLANK, RUN_TIME_PRIORITY.into(), 0)
        } else {
            let row = self.row_for(message);
            if !self.has_written(row, message) {
                self.finish(Task::Write(row, message.to_owned()), until)?;
            }
            self.uses += 1;
            self.written.insert(row, (message.to_owned(), self.uses));
            (self.config.memory.number(), row, checksum_of(message))
        };
        // Until the sign says so, nobody knows whether it has carried this out.
        self.heard = None;
        let address = self.line.address();
        let code =
            codes::activation_code(FOR_EVER, ACTIVATION_PRIORITY, (memory, row, sum), address);
        if self
            .set(&[(objects::activate(), Value::Octets(code))], until)?
            .is_err()
        {
            return Err(self.why_not_activated(row, picture, until)?);
        }
        for _ in 0..LOOKS {
            self.ask(until)?;
            if self.shown() == Some(message) {
                return Ok(words);
            }
            self.pause(until);
        }
        Err(Trouble::Silent)
    }

    fn why_not_activated(
        &mut self,
        row: u16,
        picture: &Picture,
        until: Uptime,
    ) -> Result<Trouble, Trouble> {
        let names = [objects::activation_error(), objects::syntax_error()];
        let answer = self.get(&names, until)?;
        let numbers: Vec<_> = answer.iter().filter_map(Value::number).collect();
        let [error, syntax] = numbers[..] else {
            return Err(Trouble::Nonsense);
        };
        if !codes::is_lost(error, syntax) {
            return Ok(Trouble::Refused(codes::activation(error, syntax)));
        }
        self.written.remove(&row);
        self.clear.remove(&row);
        if let Some(face) = self.face_of(picture) {
            self.drawn.remove(&face);
        }
        Ok(Trouble::Lost)
    }

    /// Waits a little, and throws away what comes meanwhile: nobody has asked for it.
    fn pause(&mut self, until: Uptime) {
        let _ = self.line.receive(PAUSE.min(self.left(until)));
    }

    fn has_written(&self, row: u16, message: &str) -> bool {
        self.written.get(&row).is_some_and(|(m, _)| m == message)
    }

    /// The row that has a message, or the one that has not been used for longest.
    fn row_for(&self, message: &str) -> u16 {
        let mut written = self.written.iter();
        if let Some((row, _)) = written.find(|(_, (m, _))| m == message) {
            return *row;
        }
        if let Some((Task::Write(row, half), _)) = &self.task
            && half == message
        {
            return *row;
        }
        let used = |row: &u16| self.written.get(row).map_or(0, |(_, used)| *used);
        let rows = self.config.messages.clone();
        rows.min_by_key(used).unwrap_or(1)
    }

    /// Does a task, or goes on with it, to its end.
    fn finish(&mut self, task: Task, until: Uptime) -> Result<(), Trouble> {
        while !self.go_on(&task, until)? {}
        Ok(())
    }

    /// One exchange of a task. Returns whether it is done.
    fn go_on(&mut self, task: &Task, until: Uptime) -> Result<bool, Trouble> {
        let step = match self.task.take() {
            Some((old, step)) if old == *task => step,
            _ => match task {
                Task::Draw(_) => Step::Look,
                // A text that comes back is rare, and time is short.
                Task::Write(_, message) if message.starts_with("[g") => Step::Look,
                Task::Write(..) => Step::Open,
            },
        };
        let next = match task {
            Task::Draw(face) => self.draw(*face, step, until),
            Task::Write(row, message) => self.write(*row, message, step, until),
        };
        // A step that fails is not repeated by itself: the next attempt starts again.
        if next == Err(Trouble::Late) {
            self.task = Some((task.clone(), step));
        }
        match next? {
            Some(next) => {
                self.task = Some((task.clone(), next));
                Ok(false)
            }
            None => Ok(true),
        }
    }

    /// Stores a face as the document has it (4.2.2.6).
    fn draw(&mut self, face: usize, step: Step, until: Uptime) -> Result<Option<Step>, Trouble> {
        let facts = self.learn(until)?;
        let row = self.row(face);
        let drawing = self.drawing(face, facts.scheme).ok_or(Trouble::Nonsense)?;
        let refused = |what: &str| Trouble::Refused(format!("the sign does not take {what}"));
        let set = |column, value| (objects::graphic(column, row), value);
        let state = [
            objects::graphic(Graphic::Status, row),
            objects::graphic(Graphic::Checksum, row),
        ];
        let next = match step {
            Step::Look | Step::IsClosed => {
                let answer = self.try_get(&state, until)?;
                let Ok(answer) = answer else {
                    return Err(refused("this many graphics"));
                };
                let numbers: Vec<_> = answer.iter().filter_map(Value::number).collect();
                let [status, sum] = numbers[..] else {
                    return Err(Trouble::Nonsense);
                };
                let ready = matches!(
                    status,
                    graphic_status::READY | graphic_status::IN_USE | graphic_status::PERMANENT
                );
                if ready && sum == i64::from(drawing.checksum(row)) {
                    self.drawn.insert(face);
                    return Ok(None);
                }
                match (step, status) {
                    (_, graphic_status::CALCULATING) => {
                        self.pause(until);
                        step
                    }
                    (_, graphic_status::PERMANENT) => {
                        return Err(refused("a picture where it has one of its own"));
                    }
                    // Nobody can change what is on the sign now.
                    (_, graphic_status::IN_USE) if self.spare.is_none() => {
                        self.spare = Some(face);
                        Step::Look
                    }
                    (_, graphic_status::IN_USE) => {
                        return Err(Trouble::Refused(format!(
                            "graphic {row} is on the sign, and is not from the driver"
                        )));
                    }
                    (Step::Look, _) => Step::Open,
                    _ => return Err(refused("a picture")),
                }
            }
            Step::Open => {
                let open = set(Graphic::Status, Value::Number(graphic_status::MODIFY));
                let opened = self.set(&[open], until)?;
                opened.map_err(|_| refused("a picture"))?;
                Step::IsOpen
            }
            Step::IsOpen => {
                let status = self.number(objects::graphic(Graphic::Status, row), until)?;
                if status != graphic_status::MODIFYING {
                    return Err(refused("a picture"));
                }
                Step::Describe
            }
            Step::Describe => {
                let bindings = [
                    set(Graphic::Number, Value::Number(row.into())),
                    set(Graphic::Name, Value::Octets(OWNER.to_vec())),
                    set(Graphic::Height, Value::Number(drawing.rows.into())),
                    set(Graphic::Width, Value::Number(drawing.columns.into())),
                    set(Graphic::Type, Value::Number(drawing.scheme.number().into())),
                    set(Graphic::TransparentEnabled, Value::Number(0)),
                    set(
                        Graphic::TransparentColour,
                        Value::Octets(drawing.transparent()),
                    ),
                ];
                let described = self.set(&bindings, until)?;
                described.map_err(|_| refused("a picture of this size and number"))?;
                Step::Fill(1)
            }
            Step::Fill(block) => {
                let from = (usize::from(block) - 1) * facts.block;
                let rest = drawing.pixels.get(from..).unwrap_or_default();
                let part = rest.get(..facts.block).unwrap_or(rest);
                let pixels = Value::Octets(part.to_vec());
                let filled = self.set(&[(objects::block(row, block), pixels)], until)?;
                filled.map_err(|_| refused("the pixels of a picture"))?;
                if rest.len() > facts.block {
                    Step::Fill(block.saturating_add(1))
                } else {
                    Step::Close
                }
            }
            Step::Clear(_) => return Err(Trouble::Nonsense),
            Step::Close => {
                let close = set(Graphic::Status, Value::Number(graphic_status::USE));
                let closed = self.set(&[close], until)?;
                closed.map_err(|_| refused("a picture"))?;
                Step::IsClosed
            }
        };
        Ok(Some(next))
    }

    /// Stores a message as the document has it (4.2.3.2).
    fn write(
        &mut self,
        row: u16,
        message: &str,
        step: Step,
        until: Uptime,
    ) -> Result<Option<Step>, Trouble> {
        let memory = self.config.memory.number();
        let name = |column| objects::message(column, memory, row);
        let refused = || Trouble::Refused(format!("the sign does not take message {row}"));
        let next = match step {
            Step::Look | Step::IsClosed => {
                let names = [name(Message::Status), name(Message::Checksum)];
                let Ok(answer) = self.try_get(&names, until)? else {
                    return Err(refused());
                };
                let numbers: Vec<_> = answer.iter().filter_map(Value::number).collect();
                let [status, sum] = numbers[..] else {
                    return Err(Trouble::Nonsense);
                };
                if status == status::VALID && sum == i64::from(checksum_of(message)) {
                    self.uses += 1;
                    self.written.insert(row, (message.to_owned(), self.uses));
                    return Ok(None);
                }
                match (step, status) {
                    (Step::Look, _) => Step::Open,
                    (_, status::VALIDATING) => {
                        self.pause(until);
                        step
                    }
                    (_, status::VALID) => {
                        let reason = "the sign has another checksum for the message";
                        return Err(Trouble::Refused(reason.to_owned()));
                    }
                    _ => {
                        let names = [objects::validation_error(), objects::syntax_error()];
                        let answer = self.get(&names, until)?;
                        let numbers: Vec<_> = answer.iter().filter_map(Value::number).collect();
                        let [error, syntax] = numbers[..] else {
                            return Err(Trouble::Nonsense);
                        };
                        return Err(Trouble::Refused(codes::validation(error, syntax)));
                    }
                }
            }
            Step::Open => {
                self.written.remove(&row);
                let open = (name(Message::Status), Value::Number(status::MODIFY));
                self.set(&[open], until)?.map_err(|_| refused())?;
                Step::IsOpen
            }
            Step::IsOpen => {
                if self.number(name(Message::Status), until)? != status::MODIFYING {
                    return Err(refused());
                }
                Step::Describe
            }
            Step::Describe => {
                let bindings = [
                    (
                        name(Message::Text),
                        Value::Octets(message.as_bytes().to_vec()),
                    ),
                    (name(Message::Owner), Value::Octets(OWNER.to_vec())),
                    (
                        name(Message::Priority),
                        Value::Number(RUN_TIME_PRIORITY.into()),
                    ),
                ];
                self.set(&bindings, until)?.map_err(|_| refused())?;
                if self.clear.contains(&row) {
                    Step::Close
                } else {
                    Step::Clear(0)
                }
            }
            Step::Clear(which) => {
                let extras = [Message::Beacon, Message::PixelService];
                if let Some(extra) = extras.get(which) {
                    // A sign without such a thing says that there is none (4.2.3.2 g and h).
                    let _ = self.set(&[(name(*extra), Value::Number(0))], until)?;
                }
                if which + 1 < extras.len() {
                    Step::Clear(which + 1)
                } else {
                    self.clear.insert(row);
                    Step::Close
                }
            }
            Step::Fill(_) => return Err(Trouble::Nonsense),
            Step::Close => {
                let close = (name(Message::Status), Value::Number(status::VALIDATE));
                self.set(&[close], until)?.map_err(|_| refused())?;
                Step::IsClosed
            }
        };
        Ok(Some(next))
    }

    /// What would make the next change quick, if anything.
    fn missing(&self) -> Option<Task> {
        if let Some((task, _)) = &self.task {
            return Some(task.clone());
        }
        let facts = self.facts?;
        if let Some(face) = (0..self.faces.len()).find(|face| !self.drawn.contains(face)) {
            return Some(Task::Draw(face));
        }
        let mut rows = self.config.messages.clone();
        let row = rows.find(|row| !self.written.contains_key(row))?;
        let messages = (0..self.faces.len()).filter_map(|f| self.message_with(f, facts.scheme));
        let has = |message: &String| self.written.values().any(|(m, _)| m == message);
        let missing = messages.into_iter().find(|message| !has(message))?;
        Some(Task::Write(row, missing))
    }
}

/// Of a message without beacon and pixel service (5.6.8.5).
fn checksum_of(message: &str) -> u16 {
    checksum(message.bytes().chain([0, 0]))
}

impl<L: Line> Controller for Station<L> {
    fn show(
        &mut self,
        device: &DeviceId,
        value: &OutputValue,
        until: Uptime,
    ) -> Result<(), Refused> {
        if *device != self.config.device {
            return Err(Refused("there is no such sign".to_owned()));
        }
        let picture = self.config.kind.draw(value)?;
        // What the sign says now counts, so a fault that has just gone refuses nothing.
        self.ask(until)?;
        // A10 of spec 040, and A4 of spec 043. A faulty sign may not show what it is told, so it shows nothing: it is
        // made blank, and the value is refused. Blank itself is carried out as for any sign.
        let fault = self.heard.as_ref().and_then(|heard| heard.fault.clone());
        if let Some(fault) = fault.filter(|_| picture != Picture::Blank) {
            let became = self.make_blank(until);
            return Err(Refused(format!("the sign has a fault: {fault}; {became}")));
        }
        let facts = self.learn(until)?;
        let words = self.words(&picture, facts)?;
        let face = self.face_of(&picture);
        // The driver that ran before may have had the same face in another row.
        let already = self
            .shown()
            .filter(|shown| *shown == words || face.is_some() && self.face_in(shown) == face);
        let message = if let Some(shown) = already {
            shown.to_owned()
        } else {
            if self.heard.as_ref().is_some_and(|heard| heard.local) {
                let reason = "somebody at the sign has taken it over";
                return Err(Refused(reason.to_owned()));
            }
            match self.display(&picture, facts, until) {
                // Once more, from the beginning.
                Err(Trouble::Lost) => self.display(&picture, facts, until)?,
                other => other?,
            }
        };
        self.asked = Some((message, value.clone()));
        Ok(())
    }

    fn poll(&mut self, until: Uptime) -> Result<(), Refused> {
        self.ask(until)?;
        // A sign with a fault that still shows something is made blank, without anybody asking.
        let now = self.clock.now().uptime;
        let faulty = self
            .heard
            .as_ref()
            .is_some_and(|heard| heard.fault.is_some());
        if faulty && self.blank_from.is_none_or(|from| now >= from) {
            self.make_blank(until);
        }
        Ok(())
    }

    fn prepare(&mut self, until: Uptime) -> bool {
        // A sign in local control takes nothing.
        let local = self.heard.as_ref().is_none_or(|heard| heard.local);
        if self.faces_refused || local {
            return false;
        }
        let Some(task) = self.missing() else {
            return false;
        };
        // One exchange and no more, however much time there is: a value that is to be shown now waits behind this
        // (A15 of spec 040). Whoever calls comes back for the rest.
        match self.go_on(&task, until) {
            Ok(_) | Err(Trouble::Late) => true,
            Err(Trouble::Silent) => false,
            Err(trouble) => {
                // The operator has heard of a text that the sign does not take.
                if !matches!(&task, Task::Write(_, message) if !message.starts_with("[g")) {
                    let device = self.config.device.as_str();
                    let Refused(reason) = trouble.into();
                    warn!(device, reason, "the sign does not take its faces");
                    self.faces_refused = true;
                }
                false
            }
        }
    }

    fn signs(&self) -> Vec<Sign> {
        let now = self.clock.now().uptime;
        let heard = self.heard.as_ref();
        let heard = heard.filter(|heard| now.since(heard.at) < FRESH);
        let shown = heard.and_then(|heard| heard.shown.as_deref());
        let shows = shown.and_then(|shown| match &self.asked {
            Some((asked, value)) if asked == shown => Some(value.clone()),
            _ if shown.is_empty() => Some(OutputValue::blank()),
            _ => {
                let Some(face) = self.face_in(shown) else {
                    return self.config.kind.read(shown);
                };
                let pixels = Picture::Pixels(self.faces.get(face)?.clone());
                let is = |value: &OutputValue| self.config.kind.draw(value).as_ref() == Ok(&pixels);
                self.config.kind.values().into_iter().find(is)
            }
        });
        vec![Sign {
            device: self.config.device.clone(),
            shows,
            healthy: heard.is_some_and(|heard| heard.fault.is_none() && !heard.local),
        }]
    }
}
