use std::time::Duration;

use caudalis_proto::Timestamp;

use crate::{Endpoint, Rng};

/// How long a server may be silent before the client gives it up.
const DEAD_AFTER: Duration = Duration::from_millis(2_000);

/// One NATS connection from a field processor to a site, as the NATS client library would
/// keep it: connected to one of the site's nodes, moving to another when that one dies.
#[derive(Clone, Debug)]
pub struct Session {
    servers: Vec<Endpoint>,
    next: usize,
    retry_at: Timestamp,
    connections: u64,
    connected: Option<Connection>,
}

#[derive(Clone, Debug)]
struct Connection {
    server: Endpoint,
    /// Which start of the server process this is with. A restarted server has no memory of it.
    boot: u64,
    last_heard: Timestamp,
}

/// A change in a session, as the client sees it. The number identifies the connection, and
/// goes up with each one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionChange {
    /// Connected to this server.
    Up(Endpoint, u64),
    /// The connection to this server is over.
    Down(Endpoint, u64),
}

impl Session {
    /// Creates a session that has yet to connect.
    pub fn new(servers: Vec<Endpoint>, now: Timestamp) -> Self {
        Self {
            servers,
            next: 0,
            retry_at: now,
            connections: 0,
            connected: None,
        }
    }

    /// The server it is connected to.
    pub fn server(&self) -> Option<&Endpoint> {
        self.connected.as_ref().map(|c| &c.server)
    }

    /// Closes the connection, as when the client process ends.
    pub fn close(&mut self, now: Timestamp) -> Option<SessionChange> {
        self.retry_at = now;
        let connection = self.connected.take()?;
        Some(SessionChange::Down(connection.server, self.connections))
    }

    /// Checks the connection, or tries the next server if one is due. `boot_of` gives the
    /// present boot of a server that is running and can be reached.
    pub fn on_tick(
        &mut self,
        now: Timestamp,
        rng: &mut Rng,
        boot_of: impl Fn(&Endpoint) -> Option<u64>,
    ) -> Option<SessionChange> {
        if let Some(connection) = &mut self.connected {
            let boot = boot_of(&connection.server);
            if boot == Some(connection.boot) {
                connection.last_heard = now;
                return None;
            }
            // A reachable server that has restarted refuses the old connection at once.
            if boot.is_none() && now.since(connection.last_heard) < DEAD_AFTER {
                return None;
            }
            let change = self.close(now);
            self.back_off(now, rng);
            return change;
        }
        if now < self.retry_at {
            return None;
        }
        let server = self.servers.get(self.next)?.clone();
        match boot_of(&server) {
            Some(boot) => {
                self.connected = Some(Connection {
                    server: server.clone(),
                    boot,
                    last_heard: now,
                });
                self.connections += 1;
                Some(SessionChange::Up(server, self.connections))
            }
            None => {
                self.back_off(now, rng);
                None
            }
        }
    }

    /// Moves to the next server after a random wait, so that a fleet does not reconnect all
    /// at once.
    fn back_off(&mut self, now: Timestamp, rng: &mut Rng) {
        self.next = (self.next + 1) % self.servers.len().max(1);
        self.retry_at = now + Duration::from_millis(rng.between(100, 500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_to_the_other_server_and_notices_a_restart() {
        let mut rng = Rng::new(1);
        let mut session = Session::new(vec!["a1".into(), "a2".into()], Timestamp::default());
        let mut changes = Vec::new();
        for ms in 0..10_000 {
            // a1 dies at 1 s. a2 restarts at 8 s.
            let boot_of = |server: &Endpoint| match server.as_str() {
                "a1" => (ms < 1_000).then_some(1),
                _ => Some(if ms < 8_000 { 1 } else { 2 }),
            };
            let now = Timestamp::from_millis(ms);
            changes.extend(session.on_tick(now, &mut rng, boot_of).map(|c| (ms, c)));
        }
        use SessionChange::{Down, Up};
        let kinds: Vec<_> = changes.iter().map(|(_, c)| c.clone()).collect();
        let expected = [
            Up("a1".into(), 1),
            Down("a1".into(), 1),
            Up("a2".into(), 2),
            Down("a2".into(), 2),
            Up("a2".into(), 3),
        ];
        assert_eq!(kinds, expected);
        assert!((2_900..3_100).contains(&changes[1].0), "{changes:?}");
        assert_eq!(changes[3].0, 8_000);
    }
}
