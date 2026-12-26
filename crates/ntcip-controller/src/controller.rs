use std::time::Duration;

use caudalis_proto::{Now, Uptime};

use crate::activation::{BLANK, Code, Current, End, Id, Refused};
use crate::codes::{activation, fault, memory, mode, source, syntax, validation};
use crate::face::Face;
use crate::graphics::Graphics;
use crate::messages::{Messages, Place, TEST};
use crate::model::{ControllerConfig, Panel};
use crate::multi::{Defaults, compose};
use crate::page::turned_to;
use crate::requests::Outcome;
use crate::snmp::{Operation, Request, Status};

/// A sign controller behind a UDP port.
#[derive(Clone, Debug)]
pub struct Controller {
    config: ControllerConfig,
    pub(crate) panel: Panel,
    pub(crate) messages: Messages,
    pub(crate) graphics: Graphics,
    pub(crate) defaults: Defaults,
    pub(crate) current: Current,

    /// dmsControlMode, and the switch in the cabinet.
    pub(crate) mode: u8,
    local_switch: bool,

    /// The last message that was activated, and the outcome of the last attempt.
    pub(crate) activated: Code,
    pub(crate) activation_code: Code,
    pub(crate) activation_error: u8,
    pub(crate) validation_error: u8,
    /// They are the same objects for validation and activation.
    pub(crate) syntax_error: u8,
    pub(crate) syntax_position: u16,

    pub(crate) events: Events,
    /// Whether a SET has asked for a reset.
    pub(crate) reset: bool,

    /// When the last message of a management station came, or the timer started again.
    heard: Option<Uptime>,
    /// The last time that anybody told it.
    seen: Uptime,
    /// Whether it has already done something about the silence.
    lost: bool,

    /// Bits of shortErrorStatus: what somebody has broken, and what it found out by itself.
    broken: u16,
    pub(crate) failed_pixels: u16,
    pub(crate) message_error: bool,
    communications_error: bool,
}

/// The messages for special occasions (5.7.8 to 5.7.15).
#[derive(Clone, Debug)]
pub(crate) struct Events {
    pub short_power: Id,
    pub long_power: Id,
    pub reset: Id,
    pub comm_loss: Id,
    pub power_loss: Id,
    pub end_duration: Id,
    /// dmsShortPowerLossTime, in seconds.
    pub short_power_time: u16,
    /// dmsTimeCommLoss, in minutes. The document has no default. 0 turns it off.
    pub comm_loss_time: u16,
}

/// What happens by itself, in the order in which it does if the time is the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    GraphicReady(u8),
    MessageChecked(Place),
    MessageOver,
    Silence,
}

impl Controller {
    /// A controller that has just been installed, with a blank sign. Nothing it does is left to
    /// chance, so `random` changes nothing yet.
    pub fn new(config: ControllerConfig, _random: u64) -> Self {
        let panel = Panel::new(config.model, config.colours);
        let defaults = Defaults::new(&panel);
        let mut controller = Self {
            messages: Messages::new(
                config.changeable_messages,
                config.volatile_messages,
                config.busy,
            ),
            graphics: Graphics::new(panel, config.graphics, config.graphic_block, config.busy),
            current: Current::blank(defaults.clone()),
            config,
            panel,
            defaults,
            mode: mode::CENTRAL,
            local_switch: false,
            activated: [0; 12],
            activation_code: [0; 12],
            activation_error: activation::NONE,
            validation_error: validation::NONE,
            syntax_error: syntax::NONE,
            syntax_position: 0,
            events: Events {
                short_power: BLANK,
                long_power: BLANK,
                reset: BLANK,
                comm_loss: BLANK,
                power_loss: BLANK,
                end_duration: BLANK,
                short_power_time: 0,
                comm_loss_time: 0,
            },
            reset: false,
            heard: None,
            seen: Uptime::default(),
            lost: false,
            broken: 0,
            failed_pixels: 0,
            message_error: false,
            communications_error: false,
        };
        let fits = compose(TEST, &panel, &controller.defaults, &controller.graphics).is_ok();
        controller.messages.permanent = if fits { TEST } else { b"" };
        controller.activate_by_itself(BLANK, source::POWER_RECOVERY, Uptime::default());
        controller
    }

    /// Takes a datagram, and returns the answer if it gets one. It is always the central that
    /// sends them. There is no local port.
    pub fn receive(&mut self, now: Now, datagram: &[u8]) -> Option<Vec<u8>> {
        self.catch_up(now.uptime);
        let request = Request::read(datagram)?;
        if request.community != self.config.community.as_bytes() {
            return None;
        }
        self.heard = Some(now.uptime);
        self.lost = false;
        let outcome = match request.operation {
            Operation::Get => self.get(&request.bindings, now.uptime),
            Operation::GetNext => self.get_next(&request.bindings, now.uptime),
            // The answer repeats the request, and has to fit (RFC 1157, 4.1.5).
            Operation::Set if request.too_big(&request.bindings) => {
                Outcome::Refused(Status::TooBig, 0)
            }
            Operation::Set => self.set(&request.bindings, now.uptime),
        };
        // Whatever takes no time is done before the next request.
        self.catch_up(now.uptime);
        Some(match outcome {
            Outcome::Answer(bindings) => request.answer(&bindings),
            Outcome::Refused(status, index) => request.refuse(status, index),
        })
    }

    /// What somebody in front of the sign sees now.
    ///
    /// The sign is dark without power and at a critical temperature. All the rest goes on as if
    /// it were not (5.7.3).
    pub fn face(&self, now: Now) -> Face {
        let mut at = self.clone();
        at.catch_up(now.uptime);
        let dark = [fault::POWER, fault::CRITICAL_TEMPERATURE];
        let dark = dark.iter().any(|bit| at.broken >> bit & 1 == 1);
        let shown = now.uptime.since(at.current.since).as_millis() as u64;
        let page = turned_to(&at.current.pages, shown).filter(|_| !dark);
        let size = usize::from(at.panel.rows) * usize::from(at.panel.columns);
        Face {
            rows: at.panel.rows,
            columns: at.panel.columns,
            pixels: page.map_or_else(|| vec![0; size], |(page, time)| page.paint(&at.panel, time)),
            lines: page.map_or_else(Vec::new, |(page, time)| page.read(time)),
        }
    }

    /// Breaks something, or repairs it: a bit of shortErrorStatus, from 1 to 14. Other numbers
    /// do nothing. Power (2) and the critical temperature (11) leave the sign dark. The error of
    /// the controller (8) also sets bit 0 of controllerErrorStatus. Repairing pixels (5),
    /// messages (7) or communications (1) also ends what the controller found out by itself.
    pub fn set_error(&mut self, bit: u8, on: bool) {
        if !(1..=fault::LAST).contains(&bit) {
            return;
        }
        if on {
            self.broken |= 1 << bit;
            return;
        }
        self.broken &= !(1 << bit);
        match bit {
            fault::COMMUNICATIONS => self.communications_error = false,
            fault::PIXEL => self.failed_pixels = 0,
            fault::MESSAGE => self.message_error = false,
            _ => {}
        }
    }

    /// pixelFailureTableNumRows. The pixel bit of shortErrorStatus is set with more than 0.
    pub fn set_failed_pixels(&mut self, rows: u16) {
        self.failed_pixels = rows;
    }

    /// Turns the switch in the cabinet (4.3.3). In local control everything that central wants
    /// to set is refused, until it overrides that.
    ///
    /// The timer for the loss of communications starts again when central gets control back. This
    /// takes no time, so it does so from the last moment that the controller knows of.
    pub fn set_local(&mut self, local: bool) {
        self.local_switch = local;
        match (local, self.mode) {
            (true, mode::CENTRAL) => self.mode = mode::LOCAL,
            (true, _) => {}
            (false, before) => {
                self.mode = mode::CENTRAL;
                if before == mode::LOCAL {
                    self.start_timer(self.seen);
                }
            }
        }
    }

    /// Somebody at the sign activates a message of their own. It goes into the last free row of
    /// volatile memory. The switch must be in local control: otherwise it is refused, as 4.3.3
    /// says.
    pub fn show_locally(&mut self, multi: &str, priority: u8, now: Now) -> Result<(), Refused> {
        self.catch_up(now.uptime);
        self.activate_locally(multi.as_bytes(), priority, now.uptime)
    }

    /// The power goes and comes back at once. Volatile messages are lost. Changeable messages,
    /// graphics and everything that was set stay. The outage is a short one, unless
    /// dmsShortPowerLossTime is 0: then all are long (5.7.10).
    pub fn restart(&mut self, now: Now) {
        self.catch_up(now.uptime);
        let message = if self.events.short_power_time > 0 {
            self.events.short_power
        } else {
            self.events.long_power
        };
        self.start(message, source::POWER_RECOVERY, now.uptime);
    }

    /// How it was set up.
    pub fn config(&self) -> &ControllerConfig {
        &self.config
    }

    /// shortErrorStatus.
    ///
    /// Reading: the document does not say when a loss of communications is over. C.3.11.4 reads
    /// the bit with the second request after it. Here it goes when central has activated a
    /// message, or after a restart.
    pub(crate) fn errors(&self) -> u16 {
        self.broken
            | u16::from(self.communications_error) << fault::COMMUNICATIONS
            | u16::from(self.failed_pixels > 0) << fault::PIXEL
            | u16::from(self.message_error) << fault::MESSAGE
    }

    /// controllerErrorStatus.
    pub(crate) fn controller_errors(&self) -> u8 {
        (self.broken >> fault::CONTROLLER & 1) as u8
    }

    pub(crate) fn communications_are_back(&mut self) {
        self.communications_error = false;
    }

    pub(crate) fn start_timer(&mut self, now: Uptime) {
        self.heard = Some(now);
        self.lost = false;
    }

    /// Comes up again after a loss of power or a reset. Reading: a reset loses the volatile
    /// messages too. The current buffer stays, or the messages could not point to it.
    pub(crate) fn start(&mut self, message: Id, source: u8, now: Uptime) {
        self.messages.clear(memory::VOLATILE);
        self.mode = if self.local_switch {
            mode::LOCAL
        } else {
            mode::CENTRAL
        };
        self.communications_error = false;
        self.start_timer(now);
        self.activate_by_itself(message, source, now);
    }

    /// The next thing that happens by itself.
    fn next(&self) -> Option<(Uptime, Event)> {
        let graphic = self.graphics.next_due();
        let message = self.messages.next_due();
        let over = match self.current.end {
            End::At(end) => Some((end, Event::MessageOver)),
            _ => None,
        };
        // The time is the longest that is still in order (5.7.13), so it takes a moment more.
        let minutes = u64::from(self.events.comm_loss_time);
        let silence = Duration::from_millis(minutes * 60_000 + 1);
        let silent = self
            .heard
            .filter(|_| minutes > 0 && !self.lost && self.mode != mode::LOCAL)
            .map(|heard| (heard + silence, Event::Silence));
        [
            graphic.map(|(due, index)| (due, Event::GraphicReady(index))),
            message.map(|(due, place)| (due, Event::MessageChecked(place))),
            over,
            silent,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Lets everything happen that has become due until now.
    fn catch_up(&mut self, now: Uptime) {
        self.seen = self.seen.max(now);
        self.heard.get_or_insert(now);
        while let Some((due, event)) = self.next().filter(|(due, _)| *due <= now) {
            match event {
                Event::GraphicReady(index) => self.graphics.finish(index),
                Event::MessageChecked(place) => self.validate(place),
                Event::MessageOver => {
                    self.current.end = End::Over;
                    let message = self.events.end_duration;
                    self.activate_by_itself(message, source::END_DURATION, due);
                }
                Event::Silence => {
                    self.lost = true;
                    let message = self.events.comm_loss;
                    self.activate_by_itself(message, source::COMM_LOSS, due);
                    self.communications_error = true;
                }
            }
        }
    }

    /// Sets how long the message on the sign stays (5.7.4). With 0 it ends at once.
    pub(crate) fn set_remaining(&mut self, minutes: u16, now: Uptime) {
        self.current.end = End::after(minutes, now);
    }
}
