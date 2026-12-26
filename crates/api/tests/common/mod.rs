//! The API on a node that exists only in memory, with a road that obeys.
#![allow(clippy::unwrap_used, dead_code)]

#[path = "../../../core/tests/common/mod.rs"]
pub mod bench;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use bench::{Bench, Disk, at};
use caudalis_api::{
    Api, ApiConfig, Client, ClientError, Operator, Operators, Role, Site, token_hash,
};
use caudalis_core::{Dispatch, SiteCore};
use caudalis_node::{NodeEvent, Stopped};
use caudalis_proto::{Message, Now};
use tokio::sync::{broadcast, oneshot};

type Action = Box<dyn FnOnce(&mut Node) + Send>;

/// The node behind the API.
pub struct Node {
    pub bench: Bench,
    /// What was sent and not obeyed yet.
    pub sent: Vec<Dispatch>,
    pub events: broadcast::Sender<NodeEvent>,
}

/// Runs the node on a thread of its own, as in earnest. Time stands still unless a test
/// lets it pass.
#[derive(Clone)]
pub struct Fake {
    actions: mpsc::Sender<Action>,
    events: broadcast::WeakSender<NodeEvent>,
}

impl Fake {
    pub fn new() -> Self {
        let (actions, inbox) = mpsc::channel::<Action>();
        let (events, _) = broadcast::channel(10_000);
        let weak = events.downgrade();
        std::thread::spawn(move || {
            let mut node = Node {
                bench: Bench::new(),
                sent: Vec::new(),
                events,
            };
            for action in inbox {
                action(&mut node);
                for alarm in node.bench.core.take_alarms() {
                    let _ = node.events.send(NodeEvent::Alarm(alarm));
                }
            }
        });
        Self {
            actions,
            events: weak,
        }
    }

    /// Does something to the node, and waits for it.
    pub fn with<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Node) -> T + Send + 'static,
    ) -> T {
        let (reply, answer) = mpsc::channel();
        let action: Action = Box::new(move |node| reply.send(action(node)).unwrap());
        self.actions.send(action).unwrap();
        answer.recv().unwrap()
    }

    /// The signs do what they were told, and say so.
    pub fn obey(&self) {
        self.with(|node| {
            let sent = std::mem::take(&mut node.sent);
            node.bench.obey(&sent);
        });
    }

    pub fn sent(&self) -> Vec<Dispatch> {
        self.with(|node| node.sent.clone())
    }
}

impl Site for Fake {
    type Log = Disk;

    async fn act<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut SiteCore<Disk>, Now) -> (T, Vec<Dispatch>) + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        let action: Action = Box::new(move |node| {
            let now = at(node.bench.now);
            let (result, dispatches) = action(&mut node.bench.core, now);
            node.sent.extend(dispatches);
            let _ = reply.send(result);
        });
        self.actions.send(action).map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }

    fn events(&self) -> Result<broadcast::Receiver<NodeEvent>, Stopped> {
        Ok(self.events.upgrade().ok_or(Stopped)?.subscribe())
    }

    fn tell(&self, event: NodeEvent) {
        if let Some(events) = self.events.upgrade() {
            let _ = events.send(event);
        }
    }
}

/// One person for each role. The token is the name of the role.
pub fn operators() -> Operators {
    let mut operators = Operators::default();
    for (token, role) in [
        ("viewer", Role::Viewer),
        ("probe", Role::Probe),
        ("operator", Role::Operator),
        ("supervisor", Role::Supervisor),
        ("administrator", Role::Administrator),
    ] {
        let name = format!("the {token}");
        assert!(operators.add(Operator { name, role }, token_hash(token)));
    }
    operators
}

pub struct Server {
    pub node: Fake,
    pub address: SocketAddr,
    api: Api,
}

impl Server {
    pub fn new() -> Self {
        Self::of(Fake::new())
    }

    pub fn of(node: Fake) -> Self {
        Self::with(node, None)
    }

    pub fn with(node: Fake, tls: Option<(PathBuf, PathBuf)>) -> Self {
        let config = ApiConfig {
            listen: ([127, 0, 0, 1], 0).into(),
            operators: operators(),
            tls,
            history: None,
            pages: None,
        };
        let api = Api::start(node.clone(), config).unwrap();
        Self {
            node,
            address: api.address(),
            api,
        }
    }

    pub fn client(&self, token: &str) -> Client {
        Client::new(self.address.to_string(), token)
    }

    /// Longer than the copy takes to follow the node.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
}

/// The status and code of a refusal.
pub fn refused<T: std::fmt::Debug>(answer: Result<T, ClientError>) -> (u16, String) {
    match answer {
        Err(ClientError::Refused(status, error)) => (status, error.code),
        other => panic!("not refused: {other:?}"),
    }
}

/// So that tests need not name the trait.
pub fn bytes(message: &impl Message) -> Vec<u8> {
    message.encode_to_vec()
}
