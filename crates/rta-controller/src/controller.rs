use caudalis_proto::{Now, Uptime};

use crate::application::Application;
use crate::codes::{Refusal, fault, mi};
use crate::commands::Answer;
use crate::face::Face;
use crate::link::{Line, Packet, ack_packet, data_packet, nak_packet, read};
use crate::model::ControllerConfig;
use crate::password::{Seeds, password};

/// A sign controller at the end of a line.
#[derive(Clone, Debug)]
pub struct Controller {
    config: ControllerConfig,
    seeds: Seeds,
    line: Line,
    /// The seed that waits for its password.
    seed: Option<u8>,
    session: Option<Session>,
    /// When the last packet came (timer T1).
    heard: Uptime,
    last: Option<Exchange>,
    application: Application,
}

/// The sequence numbers of a session (3.3.2.1). The text and the example in 3.5 do not agree
/// on what N(R) is. As in the example: the number that the next packet of the other side must
/// have.
#[derive(Clone, Copy, Debug)]
struct Session {
    /// The N(S) that the next packet of the master must have.
    expected: u8,
    /// The N(S) of our next data packet.
    next: u8,
}

/// The last packet that was carried out, and what was answered.
#[derive(Clone, Debug)]
struct Exchange {
    packet: Vec<u8>,
    ack: Vec<u8>,
    /// The number of the data packet that answered, and the packet.
    sent: u8,
    data: Vec<u8>,
    /// Whether the same packet once more means that the answer was lost. Without a session the
    /// numbers say nothing, and it is a new command.
    numbered: bool,
}

/// The number after this one: 0 comes only once, at the start of a session.
fn after(number: u8) -> u8 {
    number.checked_add(1).unwrap_or(1)
}

impl Controller {
    /// A controller that has just been installed. `random` seeds the password seeds: the same
    /// number gives the same seeds.
    pub fn new(mut config: ControllerConfig, random: u64) -> Self {
        config.signs.truncate(u8::MAX.into());
        Self {
            application: Application::new(&config.signs),
            config,
            seeds: Seeds(random),
            line: Line::default(),
            seed: None,
            session: None,
            heard: Uptime::default(),
            last: None,
        }
    }

    /// Takes whatever bytes came over the line, in pieces of any size, and returns what it
    /// sends back.
    pub fn receive(&mut self, now: Now, bytes: &[u8]) -> Vec<u8> {
        self.catch_up(now);
        let mut answer = Vec::new();
        for byte in bytes {
            if let Some(packet) = self.line.push(*byte) {
                answer.extend(self.packet(now, packet));
            }
        }
        answer
    }

    /// What somebody in front of the sign sees now. A message changes its frames with time, and
    /// a plan with the clock. None if there is no such sign.
    ///
    /// A sign is dark when it is disabled or without power, or when it or the controller has a
    /// fault that leaves nothing to see: a power failure (01) or that of the display driver (11
    /// hex). With all other faults it goes on.
    pub fn face(&self, sign: u8, now: Now) -> Option<Face> {
        self.application.face(sign, now)
    }

    /// How it was set up.
    pub fn config(&self) -> &ControllerConfig {
        &self.config
    }

    /// Whether a master has a session with it.
    pub fn online(&self, now: Now) -> bool {
        self.session.is_some() && now.uptime.since(self.heard) < self.config.session_timeout
    }

    /// A fault of a sign (a code of Appendix C.2), or 0 when it is repaired. `sign` 0 is the
    /// controller itself. A sign can have several faults, and 0 ends them all, except that it
    /// does not turn on what the master turned off.
    pub fn set_fault(&mut self, sign: u8, code: u8, now: Now) {
        self.catch_up(now);
        if code == 0 {
            self.application.repair(sign, now);
        } else {
            self.application.fault(sign, code, true, now);
        }
    }

    /// Somebody at the cabinet has taken over with the facility switch, or given it back. Until
    /// then every command that changes what signs show is refused with application error 10
    /// hex. The controller reports it as a fault, with the time at which it next hears
    /// something.
    pub fn set_facility_switch(&mut self, on: bool) {
        self.application.facility_switch = on;
    }

    /// The power went off and came back. The session is gone and the signs are blank. What is
    /// stored survives: frames, messages and plans, the plans that are enabled, the clock, the
    /// faults and their log, and whether signs are disabled, dimmed or turned off. So a sign
    /// with an enabled plan shows that again when it is time.
    pub fn restart(&mut self) {
        self.line.clear();
        self.close();
        self.last = None;
        self.application.error = 0;
        for sign in &mut self.application.signs {
            sign.order = None;
        }
    }

    fn close(&mut self) {
        self.session = None;
        self.seed = None;
    }

    /// Notices what happened since the last time.
    fn catch_up(&mut self, now: Now) {
        self.application.catch_up(now);
        if self.session.is_some() && !self.online(now) {
            self.close();
            self.last = None;
            // It happened when the timer ran out, not now.
            let ended = self.heard + self.config.session_timeout;
            let ago = now.uptime.since(ended);
            let then = Now {
                wall: now.wall - ago,
                uptime: ended,
            };
            let code = fault::COMMUNICATIONS_TIME_OUT;
            self.application.fault(0, code, true, then);
        }
    }

    fn packet(&mut self, now: Now, packet: Vec<u8>) -> Vec<u8> {
        let own = self.config.address;
        match read(&packet) {
            Packet::Data {
                sent,
                received,
                address,
                message,
            } if address == own => {
                self.heard = now.uptime;
                self.data(now, packet, sent, received, &message)
            }
            // A message to all is carried out, without an answer and without numbers. 3.3.2.1
            // says that they are checked and also that they are ignored, and only the second
            // agrees with a master that does not count them.
            Packet::Data {
                address, message, ..
            } if Some(address) == self.config.broadcast => {
                self.heard = now.uptime;
                self.carry_out(now, &message);
                Vec::new()
            }
            Packet::Nak { received, address } if address == own => {
                self.heard = now.uptime;
                // Only our data packet can be meant. In a session it must be the one that the
                // master waits for.
                let again = |last: &&Exchange| !last.numbered || last.sent == received;
                let last = self.last.as_ref().filter(again);
                last.map_or_else(Vec::new, |last| last.data.clone())
            }
            // Where several controllers share the line, only the one that was meant answers. If
            // the address was damaged too, the master finds out by its timer.
            Packet::Damaged {
                address: Some(address),
            } if address == own => self.nak(),
            _ => Vec::new(),
        }
    }

    fn nak(&self) -> Vec<u8> {
        let expected = self.session.map_or(0, |session| session.expected);
        nak_packet(expected, self.config.address)
    }

    /// A data packet with our address.
    fn data(
        &mut self,
        now: Now,
        packet: Vec<u8>,
        sent: u8,
        received: u8,
        message: &[u8],
    ) -> Vec<u8> {
        let lost = |last: &&Exchange| last.numbered && last.packet == packet;
        if let Some(last) = self.last.as_ref().filter(lost) {
            return [&last.ack[..], &last.data].concat();
        }
        let code = message.first().copied();
        // The start of a session has no numbers, also where there is a session already.
        let session = self.session.filter(|_| code != Some(mi::START_SESSION));
        let (own_sent, own_received) = match session {
            Some(Session { expected, next }) => {
                if (sent, received) != (expected, next) {
                    return self.nak();
                }
                let expected = after(expected);
                self.session = Some(Session {
                    expected,
                    next: after(next),
                });
                (next, expected)
            }
            None => (0, 0),
        };
        let reply = self.carry_out(now, message);
        let address = self.config.address;
        let exchange = Exchange {
            packet,
            ack: ack_packet(own_received, address),
            sent: own_sent,
            data: data_packet(own_sent, own_received, address, &reply),
            // A password opens a session, and the same one again must not be a new command in
            // it.
            numbered: session.is_some() || code == Some(mi::PASSWORD),
        };
        let answer = [&exchange.ack[..], &exchange.data].concat();
        self.last = Some(exchange);
        answer
    }

    /// Carries out an application message and returns the one that answers.
    fn carry_out(&mut self, now: Now, message: &[u8]) -> Vec<u8> {
        let code = message.first().copied().unwrap_or(0);
        let result = self.answer(now, message);
        let asks_for_status = matches!(code, mi::HEARTBEAT_POLL | mi::EXTENDED_STATUS_REQUEST);
        match &result {
            Ok(_) if asks_for_status => {}
            Ok(_) => self.application.error = 0,
            Err(refusal) => self.application.error = *refusal as u8,
        }
        match result {
            Ok(Answer::Acknowledge) => vec![mi::ACKNOWLEDGE, code],
            Ok(Answer::Status) => self.application.status(self.session.is_some(), now),
            Ok(Answer::Data(reply)) => reply,
            Err(refusal) => vec![mi::REJECT, code, refusal as u8],
        }
    }

    fn answer(&mut self, now: Now, message: &[u8]) -> Result<Answer, Refusal> {
        let code = *message.first().ok_or(Refusal::Length)?;
        let alone = message.len() == 1;
        match code {
            mi::HEARTBEAT_POLL if alone => Ok(Answer::Status),
            mi::START_SESSION if alone => {
                self.close();
                let seed = self.seeds.draw();
                self.seed = Some(seed);
                Ok(Answer::Data(vec![mi::PASSWORD_SEED, seed]))
            }
            mi::HEARTBEAT_POLL | mi::START_SESSION => Err(Refusal::Length),
            mi::PASSWORD if self.seed.is_some() => self.password(now, message),
            // Without a session everything else is refused, whatever it is (3.6.3.1).
            _ if self.session.is_none() => Err(Refusal::OffLine),
            // Nobody asked for a password.
            mi::PASSWORD => Err(Refusal::Syntax),
            mi::END_SESSION if alone => {
                self.close();
                Ok(Answer::Acknowledge)
            }
            mi::END_SESSION => Err(Refusal::Length),
            _ => self.application.command(message, now),
        }
    }

    fn password(&mut self, now: Now, message: &[u8]) -> Result<Answer, Refusal> {
        let [_, given @ ..] = message else {
            return Err(Refusal::Length);
        };
        let given = <[u8; 2]>::try_from(given).map_err(|_| Refusal::Length)?;
        let ControllerConfig {
            seed_offset,
            password_offset,
            ..
        } = self.config;
        // A seed is good for one try.
        let seed = self.seed.take().ok_or(Refusal::OffLine)?;
        if u16::from_be_bytes(given) != password(seed, seed_offset, password_offset) {
            return Err(Refusal::WrongPassword);
        }
        self.session = Some(Session {
            expected: 0,
            next: 0,
        });
        let code = fault::COMMUNICATIONS_TIME_OUT;
        self.application.fault(0, code, false, now);
        Ok(Answer::Acknowledge)
    }
}
