use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_nats::connection::State;
use async_nats::{Client, ConnectErrorKind, ConnectOptions, Event, ServerAddr};
use caudalis_proto::{Bytes, Uptime};
use futures_util::StreamExt;
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, warn};

use crate::{Clock, Tls, random};

/// The subjects of the bus. A name in a subject must be a [`token`].
///
/// Commands, reports and replies go between a field processor and the gateway of the node
/// whose server it is connected to. What is for a node goes through that node's own server.
pub mod subject {
    use std::fmt::Display;

    /// Gateway to field processor: a command.
    pub fn command(field: impl Display) -> String {
        format!("field.{field}.command")
    }

    /// Gateway to field processor: the answer to a hello.
    pub fn welcome(field: impl Display) -> String {
        format!("field.{field}.welcome")
    }

    /// Field processor to gateway: a session begins or goes on. `*` for any of them.
    pub fn hello(field: impl Display) -> String {
        format!("field.{field}.hello")
    }

    /// Field processor to gateway: a reply to a command. `*` for any of them.
    pub fn ack(field: impl Display) -> String {
        format!("field.{field}.ack")
    }

    /// Field processor to gateway: the state of its devices. `*` for any of them.
    pub fn report(field: impl Display) -> String {
        format!("field.{field}.report")
    }

    /// Field processor to gateway: what its detectors measured. `*` for any of them.
    pub fn telemetry(field: impl Display) -> String {
        format!("field.{field}.telemetry")
    }

    /// The field processor that a message to a gateway is from.
    pub fn sender(subject: &str) -> Option<&str> {
        subject.strip_prefix("field.")?.split('.').next()
    }

    /// Core to a node's gateway: a command from the named node.
    pub fn node_command(node: impl Display, from: impl Display) -> String {
        format!("node.{node}.command.{from}")
    }

    /// Gateway to a node's core: a reply to a command.
    pub fn node_ack(node: impl Display) -> String {
        format!("node.{node}.ack")
    }

    /// Gateway to a node's core: a report.
    pub fn node_report(node: impl Display) -> String {
        format!("node.{node}.report")
    }

    /// Gateway to a node's core: what detectors measured.
    pub fn node_telemetry(node: impl Display) -> String {
        format!("node.{node}.telemetry")
    }

    /// Field processor to gateway: may I go on driving these (ADR 0022)? `*` for any of them.
    pub fn hold(field: impl Display) -> String {
        format!("field.{field}.hold")
    }

    /// Field processor to gateway: what its signs are (ADR 0024). `*` for any of them.
    pub fn signs(field: impl Display) -> String {
        format!("field.{field}.signs")
    }

    /// Gateway to a node's core: what the signs of a field processor are.
    pub fn node_signs(node: impl Display) -> String {
        format!("node.{node}.signs")
    }

    /// Driver to field processor: what its signs are, and whether they answer.
    pub fn driver_signs(driver: impl Display) -> String {
        format!("driver.{driver}.signs")
    }

    /// Gateway to field processor: the answer.
    pub fn held(field: impl Display) -> String {
        format!("field.{field}.held")
    }

    /// Gateway to a node's core: a field processor asks what it may drive.
    pub fn node_hold(node: impl Display) -> String {
        format!("node.{node}.hold")
    }

    /// Core to gateway: what a field processor may drive.
    pub fn node_held(node: impl Display, from: impl Display) -> String {
        format!("node.{node}.held.{from}")
    }

    /// Field processor to driver: show a value (spec 007, A2). `*` for any device.
    pub fn show(driver: impl Display, device: impl Display) -> String {
        format!("driver.{driver}.{device}.show")
    }

    /// Field processor to driver: the devices that it looks after (ADR 0022).
    pub fn attend(driver: impl Display) -> String {
        format!("driver.{driver}.attend")
    }

    /// Driver to field processor: it is shown, or not. `*` for any device.
    pub fn shown(driver: impl Display, device: impl Display) -> String {
        format!("driver.{driver}.{device}.shown")
    }

    /// Driver to field processor: the state of its signs.
    pub fn driver_status(driver: impl Display) -> String {
        format!("driver.{driver}.status")
    }

    /// Driver to field processor: what its detectors have counted (spec 045).
    pub fn measured(driver: impl Display) -> String {
        format!("driver.{driver}.measured")
    }

    /// The driver and the device in a subject about one device.
    pub fn driver_and_device(subject: &str) -> Option<(&str, &str)> {
        let mut parts = subject.strip_prefix("driver.")?.split('.');
        let (driver, device) = (parts.next()?, parts.next()?);
        parts.next().map(|_| (driver, device))
    }

    /// The driver that a message is from.
    pub fn driver(subject: &str) -> Option<&str> {
        subject.strip_prefix("driver.")?.split('.').next()
    }

    /// Integration to its node: an operation on its lease. `*` for any of them.
    pub fn plugin_lease(plugin: impl Display) -> String {
        format!("plugin.{plugin}.lease")
    }

    /// Node to integration: the answer.
    pub fn plugin_answer(plugin: impl Display) -> String {
        format!("plugin.{plugin}.answer")
    }

    /// Integration to its node: what its cameras see (spec 045). `*` for any of them.
    pub fn plugin_seen(plugin: impl Display) -> String {
        format!("plugin.{plugin}.seen")
    }

    /// The integration that a message to a node is from.
    pub fn plugin(subject: &str) -> Option<&str> {
        subject.strip_prefix("plugin.")?.split('.').next()
    }

    /// Manager of a field processor to gateway: how the machine is (spec 041). `*` for any of them.
    pub fn machine_report(field: impl Display) -> String {
        format!("manager.{field}.report")
    }

    /// Gateway to manager: the report has come.
    pub fn machine_heard(field: impl Display) -> String {
        format!("manager.{field}.heard")
    }

    /// Gateway to manager: an order.
    pub fn field_order(field: impl Display) -> String {
        format!("manager.{field}.order")
    }

    /// Manager to gateway: what came of an order. `*` for any of them.
    pub fn field_order_answer(field: impl Display) -> String {
        format!("manager.{field}.answer")
    }

    /// Core to a node's gateway: an order from the named node for the manager of a field processor.
    pub fn node_order(node: impl Display, from: impl Display) -> String {
        format!("node.{node}.order.{from}")
    }

    /// Gateway to a node's core: how a field processor is.
    pub fn node_machine(node: impl Display) -> String {
        format!("node.{node}.machine")
    }

    /// Gateway to a node's core: what came of an order.
    pub fn node_order_answer(node: impl Display) -> String {
        format!("node.{node}.answer")
    }

    /// Core to core: what operators have to know, and what they have acknowledged (spec 044).
    pub fn node_alarms(node: impl Display) -> String {
        format!("node.{node}.alarms")
    }

    /// Core to core: replication of the event log.
    pub fn node_peer(node: impl Display) -> String {
        format!("node.{node}.peer")
    }
}

/// An identifier that cannot be part of a subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotAToken(pub String);

impl std::error::Error for NotAToken {}

impl std::fmt::Display for NotAToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} is not made of letters, digits, '-' and '_'",
            self.0
        )
    }
}

/// Checks that an identifier can be part of a subject (spec 005, A11). A dot or a wildcard
/// in it would address somebody else.
pub fn token(id: &str) -> Result<&str, NotAToken> {
    let good = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !id.is_empty() && id.chars().all(good) {
        Ok(id)
    } else {
        Err(NotAToken(id.to_owned()))
    }
}

/// The address of a bus server that cannot be one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadServer(pub String);

impl std::error::Error for BadServer {}

impl std::fmt::Display for BadServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} is not the address of a server", self.0)
    }
}

/// Checks the address of a bus server. A link to a bad one would never connect.
pub fn check_server(server: &str) -> Result<(), BadServer> {
    match server.parse::<ServerAddr>() {
        Ok(address) if !address.host().is_empty() => Ok(()),
        _ => Err(BadServer(server.to_owned())),
    }
}

/// How often to check that the server still answers. It is given up after the third time.
const PING_EVERY: Duration = Duration::from_millis(500);
/// How long a connection may take to be made, unless somebody says otherwise.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1_000);
/// How long a message may wait to be sent (spec 005, A9).
const MAX_WAIT: Duration = Duration::from_millis(1_000);
/// How many messages may wait, in each direction.
const CAPACITY: usize = 4_096;

/// Where to connect, and what to listen to.
#[derive(Clone, Debug)]
pub struct LinkConfig {
    /// Comes back with every message received, to tell links with one inbox apart.
    pub id: u64,
    /// The server, as `host:port`.
    pub server: String,
    /// What to call this connection in the server's log.
    pub name: String,
    /// The subjects to receive.
    pub subjects: Vec<String>,
    /// How to prove who this is, and to find out who the server is. Without it the connection
    /// is open to everybody on the way, and the server believes any name.
    pub tls: Option<Tls>,
}

/// Somebody who may use a bus server, and for what (spec 010).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusUser {
    /// A DNS name in the certificate. The server takes the first that is a user, wherever it
    /// stands, so no certificate may have two of them.
    pub name: String,
    /// The subjects to send to.
    pub publish: Vec<String>,
    /// The subjects to receive.
    pub subscribe: Vec<String>,
}

/// The users as the variable `bus_users` of the server's configuration. They can do nothing else,
/// and nobody else can do anything.
///
/// It is a variable because a server without users lets everybody in. One that finds no such
/// variable, because the file is empty, does not start, or goes on with what it has.
///
/// Names and subjects must be made of [`token`]s.
pub fn bus_users(users: &[BusUser]) -> String {
    let list = |subjects: &[String]| {
        let quoted: Vec<_> = subjects.iter().map(|s| format!("\"{s}\"")).collect();
        // An empty list of what is allowed would allow everything.
        if quoted.is_empty() {
            "{ deny: [\">\"] }".to_owned()
        } else {
            format!("{{ allow: [{}] }}", quoted.join(", "))
        }
    };
    let mut text = "bus_users: [\n".to_owned();
    for user in users {
        text += &format!(
            "  {{\n    user: \"{}\"\n    permissions: {{\n      publish: {}\n      \
             subscribe: {}\n    }}\n  }}\n",
            user.name,
            list(&user.publish),
            list(&user.subscribe)
        );
    }
    text + "]\n"
}

/// A message received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    /// The `id` of the link it came through.
    pub link: u64,
    /// What it is, and for whom or from whom.
    pub subject: String,
    /// The encoded message.
    pub payload: Bytes,
}

struct Outgoing {
    subject: String,
    payload: Bytes,
    /// Too late from then on.
    before: Uptime,
}

/// A connection to one server, which it makes again whenever it is lost.
///
/// Closes when dropped.
#[derive(Debug)]
pub struct Link {
    queue: mpsc::Sender<Outgoing>,
    task: JoinHandle<()>,
    clock: Shared,
    /// Counts up when a connection is made and again when it is lost, so it is odd in between.
    connections: Arc<AtomicU64>,
}

struct Shared(Arc<dyn Clock>);

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clock")
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Link {
    /// Starts connecting, and returns at once. What is received goes to `inbox`.
    pub fn open(config: LinkConfig, clock: Arc<dyn Clock>, inbox: mpsc::Sender<Incoming>) -> Self {
        Self::open_within(config, CONNECT_TIMEOUT, clock, inbox)
    }

    /// The same, where a connection may take so long to be made. This is for those who come by the
    /// thousand: what they give up on the server has done in vain, and they only come again.
    pub fn open_within(
        config: LinkConfig,
        within: Duration,
        clock: Arc<dyn Clock>,
        inbox: mpsc::Sender<Incoming>,
    ) -> Self {
        let (queue, outgoing) = mpsc::channel(CAPACITY);
        let connections = Arc::<AtomicU64>::default();
        let made = connections.clone();
        let task = tokio::spawn(run(config, within, clock.clone(), outgoing, inbox, made));
        Self {
            queue,
            task,
            connections,
            clock: Shared(clock),
        }
    }

    /// Another number whenever a connection was made or lost. Then messages may have been lost.
    pub fn connections(&self) -> u64 {
        self.connections.load(Ordering::Relaxed)
    }

    /// Whether there is a connection to the server, as far as is known.
    pub fn connected(&self) -> bool {
        self.connections() % 2 == 1
    }

    /// Sends a message soon or not at all. Never waits.
    pub fn send(&self, subject: String, payload: impl Into<Bytes>) {
        self.send_before(subject, payload, Uptime::from_millis(u64::MAX));
    }

    /// The same, for a message that must not leave from the given moment on (spec 005, A10).
    pub fn send_before(&self, subject: String, payload: impl Into<Bytes>, before: Uptime) {
        let limit = self.clock.0.now().uptime + MAX_WAIT;
        let outgoing = Outgoing {
            subject,
            payload: payload.into(),
            before: before.min(limit),
        };
        if let Err(error) = self.queue.try_send(outgoing) {
            debug!(%error, "message dropped");
        }
    }
}

async fn run(
    config: LinkConfig,
    within: Duration,
    clock: Arc<dyn Clock>,
    mut outgoing: mpsc::Receiver<Outgoing>,
    inbox: mpsc::Sender<Incoming>,
    connections: Arc<AtomicU64>,
) {
    // What the log has already, so that a mistake is there once and not ten times a second.
    let said: Said = Arc::default();
    loop {
        // While there is no connection, nothing waits for one.
        let connection = tokio::select! {
            connection = connect(&config, within, &inbox, &said) => connection,
            () = discard(&mut outgoing) => return,
        };
        match connection {
            Ok((client, mut readers, mut lost)) => {
                connections.fetch_add(1, Ordering::Relaxed);
                loop {
                    tokio::select! {
                        _ = lost.changed() => break,
                        // A reader ends with its subscription.
                        Some(_) = readers.join_next() => break,
                        message = outgoing.recv() => match message {
                            Some(message) => publish(&client, clock.as_ref(), message).await,
                            None => return,
                        },
                    }
                }
                connections.fetch_add(1, Ordering::Relaxed);
            }
            Err(error) if is_outage(&error) => {
                debug!(server = config.server, %error, "cannot connect");
            }
            Err(error) => {
                if is_new(&said, error.to_string()) {
                    warn!(server = config.server, name = config.name, %error, "cannot connect");
                }
            }
        }
        let wait = Duration::from_millis(100 + random() % 200);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = discard(&mut outgoing) => return,
        }
    }
}

type Said = Arc<Mutex<BTreeSet<String>>>;

/// True the first time, and never again once there are many.
fn is_new(said: &Said, what: String) -> bool {
    let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
    said.len() < 20 && said.insert(what)
}

/// The server or the way to it is down, which others notice and report. Everything else is a
/// mistake that somebody must put right.
fn is_outage(error: &async_nats::Error) -> bool {
    let Some(error) = error.downcast_ref::<async_nats::ConnectError>() else {
        return false;
    };
    let source = std::error::Error::source(error);
    match error.kind() {
        ConnectErrorKind::TimedOut | ConnectErrorKind::Dns => true,
        // What TLS finds wrong is invalid data.
        ConnectErrorKind::Io => source
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .is_none_or(|error| error.kind() != ErrorKind::InvalidData),
        _ => false,
    }
}

/// Drops messages until the link is closed.
async fn discard(outgoing: &mut mpsc::Receiver<Outgoing>) {
    while let Some(message) = outgoing.recv().await {
        debug!(subject = message.subject, "message dropped");
    }
}

type Connection = (Client, JoinSet<()>, watch::Receiver<()>);

/// Connects once, and listens. The receiver changes when the connection is lost.
///
/// The client could connect again by itself. But it would go on trying after everybody who
/// wanted it has gone, and a field processor drops a link every few seconds while a site is
/// down.
async fn connect(
    config: &LinkConfig,
    within: Duration,
    inbox: &mpsc::Sender<Incoming>,
    said: &Said,
) -> Result<Connection, async_nats::Error> {
    let (loses, lost) = watch::channel(());
    let mut options = ConnectOptions::new();
    if let Some(tls) = &config.tls {
        options = options.require_tls(true).tls_client_config(tls.client()?);
    }
    let (said, server, name) = (said.clone(), config.server.clone(), config.name.clone());
    let options = options
        .name(&config.name)
        .max_reconnects(1)
        .ignore_discovered_servers()
        .ping_interval(PING_EVERY)
        .connection_timeout(within)
        .subscription_capacity(CAPACITY)
        .event_callback(move |event| {
            match event {
                Event::Disconnected | Event::Closed => loses.send_replace(()),
                // Such as a subject that this user may not use.
                Event::ServerError(error) if is_new(&said, error.to_string()) => {
                    warn!(server, name, %error, "the bus refuses something");
                }
                _ => {}
            }
            std::future::ready(())
        });
    let client = options.connect(&config.server).await?;
    // Stopped when dropped.
    let mut readers = JoinSet::new();
    for subject in &config.subjects {
        let messages = client.subscribe(subject.clone()).await?;
        readers.spawn(read(config.id, messages, inbox.clone()));
    }
    Ok((client, readers, lost))
}

async fn publish(client: &Client, clock: &dyn Clock, message: Outgoing) {
    // While there is no connection the client would keep the message for the next one.
    if client.connection_state() != State::Connected || clock.now().uptime >= message.before {
        debug!(subject = message.subject, "message dropped");
        return;
    }
    if let Err(error) = client.publish(message.subject, message.payload).await {
        warn!(%error, "message not sent");
    }
}

async fn read(link: u64, mut messages: async_nats::Subscriber, inbox: mpsc::Sender<Incoming>) {
    while let Some(message) = messages.next().await {
        let incoming = Incoming {
            link,
            subject: message.subject.to_string(),
            payload: message.payload,
        };
        if inbox.send(incoming).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use caudalis_proto::Now;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn a_name_cannot_address_somebody_else() {
        for good in ["fp1", "A-7_b"] {
            assert_eq!(token(good), Ok(good));
        }
        for bad in ["", "fp1.command", "*", ">", "fp 1", "fp1\r\n", "gantry/1"] {
            assert_eq!(token(bad), Err(NotAToken(bad.into())));
        }
        assert_eq!(subject::sender(&subject::ack("fp1")), Some("fp1"));
        assert_eq!(subject::sender(&subject::node_ack("a1")), None);
    }

    struct TestClock(Mutex<u64>);

    impl Clock for TestClock {
        fn now(&self) -> Now {
            Now {
                uptime: Uptime::from_millis(*self.0.lock().unwrap()),
                ..Now::default()
            }
        }
    }

    /// Reads what a client says, as a server that only greets and answers pings.
    async fn next_message(listener: &TcpListener, wanted: usize) -> Vec<String> {
        loop {
            if let Some(published) = serve_one(listener, wanted).await {
                return published;
            }
        }
    }

    /// Returns nothing if the client hangs up. The NATS client connects once more by itself
    /// after a loss, just as it is dropped.
    async fn serve_one(listener: &TcpListener, wanted: usize) -> Option<Vec<String>> {
        let (stream, _) = listener.accept().await.unwrap();
        greet(stream, wanted).await
    }

    async fn greet(stream: TcpStream, wanted: usize) -> Option<Vec<String>> {
        let mut stream = BufReader::new(stream);
        let info = r#"{"server_id":"x","server_name":"x","version":"2.12.0","go":"x","host":"x","port":1,"headers":true,"max_payload":1048576,"proto":1,"client_id":1}"#;
        let info = format!("INFO {info}\r\n");
        stream.write_all(info.as_bytes()).await.unwrap();
        let mut published = Vec::new();
        while published.len() < wanted {
            let mut line = String::new();
            if !stream
                .read_line(&mut line)
                .await
                .is_ok_and(|length| length > 0)
            {
                return None;
            }
            if line.starts_with("PING") {
                stream.write_all(b"PONG\r\n").await.ok()?;
            }
            if let Some(rest) = line.strip_prefix("PUB ") {
                published.push(rest.split(' ').next().unwrap().to_owned());
            }
        }
        Some(published)
    }

    /// Serves until a message comes. Until it is connected everything is dropped.
    async fn first_message(listener: &TcpListener, link: &Link) -> Vec<String> {
        let sends = async {
            loop {
                link.send("start".into(), &b""[..]);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            messages = next_message(listener, 1) => messages,
            () = sends => Vec::new(),
        }
    }

    /// AC10. The queue stands in for a process that froze between deciding and sending.
    #[tokio::test]
    async fn inv_02_a_message_past_its_time_is_not_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let clock = Arc::new(TestClock(Mutex::new(5_000)));
        let config = LinkConfig {
            id: 0,
            server: listener.local_addr().unwrap().to_string(),
            name: "test".into(),
            subjects: vec![],
            tls: None,
        };
        let (inbox, _received) = mpsc::channel(1);
        let link = Link::open(config, clock.clone(), inbox);
        assert_eq!(first_message(&listener, &link).await, ["start"]);

        // The connection above is closed, and a new one is made.
        let sent = tokio::join!(next_message(&listener, 2), async {
            tokio::time::sleep(Duration::from_millis(800)).await;
            let at = |ms| Uptime::from_millis(ms);
            link.send_before("fenced".into(), &b""[..], at(5_300));
            link.send_before("current".into(), &b""[..], at(5_301));
            link.send("waited".into(), &b""[..]);
            // No task has run since. The clock goes on before one does.
            *clock.0.lock().unwrap() = 5_300;
            tokio::time::sleep(Duration::from_millis(100)).await;
            link.send("late".into(), &b""[..]);
            *clock.0.lock().unwrap() = 6_300;
            tokio::time::sleep(Duration::from_millis(100)).await;
            link.send("last".into(), &b""[..]);
        });
        assert_eq!(sent.0, ["current", "waited"]);
    }

    /// Spec 018, AC6: a server to which everybody comes back at once.
    #[tokio::test]
    async fn a_slow_server_is_given_the_time_that_it_was_promised() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = LinkConfig {
            id: 0,
            server: listener.local_addr().unwrap().to_string(),
            name: "test".into(),
            subjects: vec![],
            tls: None,
        };
        let clock = Arc::new(TestClock(Mutex::new(0)));
        let (inbox, _received) = mpsc::channel(1);
        let within = CONNECT_TIMEOUT * 5;
        let link = Link::open_within(config, within, clock, inbox);
        // It takes longer than most may.
        let slow = async {
            let waits = listener.accept().await.unwrap();
            tokio::time::sleep(CONNECT_TIMEOUT * 3 / 2).await;
            greet(waits.0, 1).await
        };
        let sends = async {
            loop {
                link.send("start".into(), &b""[..]);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            messages = slow => assert_eq!(messages, Some(vec!["start".to_owned()])),
            () = sends => {}
        }
    }

    /// A field processor drops a link every few seconds while a site is down.
    #[tokio::test]
    async fn a_dropped_link_leaves_nothing_behind() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = LinkConfig {
            id: 0,
            server: listener.local_addr().unwrap().to_string(),
            name: "test".into(),
            subjects: vec!["a".into()],
            tls: None,
        };
        let clock = Arc::new(TestClock(Mutex::new(0)));
        let idle = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        for connected in [true, false] {
            let (inbox, _received) = mpsc::channel(1);
            let link = Link::open(config.clone(), clock.clone(), inbox);
            if connected {
                // Then the server goes away.
                first_message(&listener, &link).await;
            }
            // It tries again, and the server hangs up each time.
            for _ in 0..3 {
                drop(listener.accept().await.unwrap());
            }
            drop(link);
        }
        // Whatever was under way has a second to end.
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        while tokio::time::timeout(Duration::from_millis(1), listener.accept())
            .await
            .is_ok()
        {}
        let again = tokio::time::timeout(Duration::from_millis(1_000), listener.accept()).await;
        assert!(again.is_err(), "it still connects");
        let left = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        assert_eq!(left, idle);
    }

    #[test]
    fn a_bad_address_is_found_at_once() {
        assert_eq!(check_server("bus-a1:4222"), Ok(()));
        for bad in ["", "bus a1:4222", "http://bus:80"] {
            assert_eq!(check_server(bad), Err(BadServer(bad.into())));
        }
    }
}
