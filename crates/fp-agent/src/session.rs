use std::time::Duration;

use caudalis_proto::Uptime;

/// How often to say hello.
const HELLO_EVERY: Duration = Duration::from_millis(500);
/// How long a gateway may be silent before the connection is given up.
const DEAD_AFTER: Duration = Duration::from_secs(2);
/// The shortest wait before the next connection.
const MIN_WAIT_MS: u64 = 100;
/// The spread of the first wait. It doubles with every failure in a row.
const FIRST_SPREAD_MS: u64 = 400;
/// How often it doubles at most, which gives 6.4 s.
const MAX_DOUBLINGS: u32 = 4;

/// What a [`SiteSession`] asks to be done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStep {
    /// Connect to the server with this number under this session ID.
    Open(usize, u64),
    /// Say hello on the connection.
    Hello(u64),
    /// The session is over. Tell the agent.
    Down,
    /// Close the connection.
    Close,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Closed {
        retry_at: Uptime,
    },
    Open {
        id: u64,
        hello_at: Uptime,
        /// When the gateway was last heard, or the connection was begun.
        heard_at: Uptime,
        /// The gateway has answered.
        up: bool,
    },
}

/// Keeps one connection to one site: to a gateway that answers, on whichever of the site's
/// servers there is one (spec 005, A8).
///
/// It does no I/O. A server that accepts connections but has no gateway behind it counts as
/// gone.
#[derive(Clone, Debug)]
pub struct SiteSession {
    servers: usize,
    /// The server to try, or that it is connected to.
    server: usize,
    state: State,
    /// Failures since the last session.
    failures: u32,
}

impl SiteSession {
    /// Starts unconnected, with the given number of servers to choose from.
    pub fn new(servers: usize, now: Uptime) -> Self {
        Self {
            servers,
            server: 0,
            state: State::Closed { retry_at: now },
            failures: 0,
        }
    }

    /// The server and the session ID, if the gateway there has answered.
    pub fn up(&self) -> Option<(usize, u64)> {
        match self.state {
            State::Open { id, up: true, .. } => Some((self.server, id)),
            _ => None,
        }
    }

    /// Does what is due, in the order returned. `random` spreads a fleet's connections, and
    /// `next_id` names a new session.
    pub fn on_tick(
        &mut self,
        now: Uptime,
        random: u64,
        next_id: impl FnOnce() -> u64,
    ) -> Vec<SessionStep> {
        match &mut self.state {
            State::Open { heard_at, up, .. } if now.since(*heard_at) >= DEAD_AFTER => {
                let was_up = *up;
                self.back_off(now, random);
                if was_up {
                    vec![SessionStep::Down, SessionStep::Close]
                } else {
                    vec![SessionStep::Close]
                }
            }
            State::Open { id, hello_at, .. } if now >= *hello_at => {
                *hello_at = now + HELLO_EVERY;
                vec![SessionStep::Hello(*id)]
            }
            State::Closed { retry_at } if now >= *retry_at && self.servers > 0 => {
                let id = next_id();
                self.state = State::Open {
                    id,
                    hello_at: now,
                    heard_at: now,
                    up: false,
                };
                vec![SessionStep::Open(self.server, id)]
            }
            _ => Vec::new(),
        }
    }

    /// The gateway has answered a hello. Returns true if that begins the session.
    pub fn on_welcome(&mut self, now: Uptime, session: u64) -> bool {
        match &mut self.state {
            State::Open {
                id, heard_at, up, ..
            } if *id == session => {
                *heard_at = now;
                self.failures = 0;
                !std::mem::replace(up, true)
            }
            _ => false,
        }
    }

    /// Moves to the next server after a random wait, so that a fleet does not reconnect all
    /// at once.
    fn back_off(&mut self, now: Uptime, random: u64) {
        self.server = (self.server + 1) % self.servers.max(1);
        let spread = FIRST_SPREAD_MS << self.failures.min(MAX_DOUBLINGS);
        self.failures += 1;
        let wait = Duration::from_millis(MIN_WAIT_MS + random % spread);
        self.state = State::Closed {
            retry_at: now + wait,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a session against two servers. `answers` says whether a gateway answers there.
    fn run(random: u64, answers: impl Fn(u64, usize) -> bool) -> Vec<(u64, SessionStep)> {
        let at = Uptime::from_millis;
        let mut session = SiteSession::new(2, at(0));
        let mut steps = Vec::new();
        let mut ids = 0;
        let mut server = 0;
        for ms in (0..30_000).step_by(20) {
            let next = || {
                ids += 1;
                ids
            };
            for step in session.on_tick(at(ms), random, next) {
                match step {
                    SessionStep::Open(at, _) => server = at,
                    SessionStep::Hello(id) if answers(ms, server) => {
                        session.on_welcome(at(ms), id);
                    }
                    _ => {}
                }
                steps.push((ms, step));
            }
        }
        steps
    }

    fn opened(steps: &[(u64, SessionStep)]) -> Vec<(u64, usize)> {
        let opened = steps.iter().filter_map(|(ms, step)| match step {
            SessionStep::Open(server, _) => Some((*ms, *server)),
            _ => None,
        });
        opened.collect()
    }

    #[test]
    fn moves_to_the_other_server_when_the_gateway_goes_silent() {
        let steps = run(0, |ms, server| server == 1 || ms < 5_000);
        // The last answer came at 4.52 s. The hellos go on, but the server stays silent.
        assert_eq!(opened(&steps), [(0, 0), (6_620, 1)]);
        let down = steps
            .iter()
            .position(|(_, step)| *step == SessionStep::Down);
        let down = down.unwrap();
        assert_eq!(steps[down].0, 6_520);
        assert_eq!(steps[down + 1].1, SessionStep::Close);
    }

    #[test]
    fn waits_longer_after_every_failure_but_not_for_ever() {
        let steps = run(u64::MAX, |_, _| false);
        let opened = opened(&steps);
        assert_eq!(
            opened.iter().map(|(_, s)| *s % 2).collect::<Vec<_>>()[..3],
            [0, 1, 0]
        );
        let waits: Vec<_> = opened.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(waits.is_sorted(), "{waits:?}");
        assert!(
            waits[0] < 2_600 && waits.iter().all(|w| *w <= 8_520),
            "{waits:?}"
        );
        // It never was up, so there is nothing to tell the agent.
        assert!(steps.iter().all(|(_, step)| *step != SessionStep::Down));
    }

    #[test]
    fn an_answer_to_an_earlier_connection_counts_for_nothing() {
        let at = Uptime::from_millis;
        let mut session = SiteSession::new(1, at(0));
        session.on_tick(at(0), 0, || 1);
        session.on_tick(at(2_000), 0, || 2);
        session.on_tick(at(2_100), 0, || 2);
        assert!(!session.on_welcome(at(2_200), 1));
        assert_eq!(session.up(), None);
        assert!(session.on_welcome(at(2_300), 2));
        assert!(!session.on_welcome(at(2_400), 2));
        assert_eq!(session.up(), Some((0, 2)));
    }
}
