use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use caudalis_proto::plugin::{Camera, Detection, Incident, Seen};
use opcua::client::{Client, ClientBuilder, DataChangeCallback, IdentityToken, Session};
use opcua::types::{
    DataValue, EndpointDescription, MessageSecurityMode, MonitoredItemCreateRequest, NodeId,
    TimestampsToReturn, UserTokenPolicy, Variant,
};
use tracing::{info, warn};

use crate::config::{Config, Security};

const APPLICATION: &str = "urn:caudalis:cascade";
/// How often the server sends what has changed.
const PUBLISH_EVERY: Duration = Duration::from_millis(250);
/// The server says after so many of these that nothing has changed.
const KEEP_ALIVE: u32 = 8;
/// The server forgets us after so many of these.
const LIFETIME: u32 = 240;
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// How many nodes to ask for at once.
const AT_ONCE: usize = 500;
/// How many changes the server may send at once, and the longest array that we read.
const CHANGES: u32 = 1_000;
const ARRAY: usize = 10_000;
/// More lanes than any road has.
const LANES: usize = 16;

/// What a node of the server says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Connected,
    Sees(Incident),
}

/// Reads one node. `None` if it says nothing that can be used.
fn lanes_of(what: What, value: &DataValue) -> Option<Vec<u32>> {
    if value.status.is_some_and(|status| !status.is_good()) {
        return None;
    }
    match (what, value.value.as_ref()?) {
        // As if it saw something in no lane.
        (What::Connected, Variant::Boolean(connected)) => connected.then(Vec::new),
        (What::Sees(_), Variant::Array(array)) if array.values.len() <= LANES => {
            let lanes = array.values.iter().map(|lane| match lane {
                Variant::Int32(lane) => u32::try_from(*lane).ok(),
                _ => None,
            });
            lanes.collect()
        }
        _ => None,
    }
}

#[derive(Debug, Default)]
struct State {
    /// Why nothing is known of the cameras.
    failure: String,
    /// What each node says last, by the place of its camera in the configuration. `None` if it makes no sense.
    said: BTreeMap<(usize, What), Option<Vec<u32>>>,
}

/// What the cameras see now. Clones share it.
#[derive(Clone, Debug)]
pub struct Cameras {
    config: Arc<Config>,
    state: Arc<Mutex<State>>,
}

impl Cameras {
    /// Nothing is known yet. [`Cameras::watch`] asks the server.
    pub fn new(config: Config) -> Self {
        let state = State {
            failure: "The camera server has not answered yet".to_owned(),
            ..State::default()
        };
        Self {
            config: Arc::new(config),
            state: Arc::new(Mutex::new(state)),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Each change is a single one, so it is whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// All of it, for the nodes.
    pub fn seen(&self) -> Seen {
        let state = self.state();
        if !state.failure.is_empty() {
            return Seen {
                failure: state.failure.clone(),
                cameras: Vec::new(),
            };
        }
        let cameras = self.config.cameras.iter().enumerate();
        let cameras = cameras.map(|(at, camera)| {
            let said = |what| state.said.get(&(at, what)).and_then(Option::as_ref);
            let connected = said(What::Connected).is_some();
            let kinds = self.config.incidents.keys();
            // A camera of which only some is known must not look as if all were quiet.
            let healthy = connected && kinds.clone().all(|kind| said(What::Sees(*kind)).is_some());
            let sees = kinds.filter(|_| connected);
            let sees = sees.filter_map(|kind| Some((*kind, said(What::Sees(*kind))?)));
            let detections = sees.filter(|(_, lanes)| !lanes.is_empty());
            let detections = detections.map(|(kind, lanes)| {
                let lanes: BTreeSet<_> = lanes.iter().copied().filter(|lane| *lane > 0).collect();
                Detection {
                    incident: kind.into(),
                    lanes: lanes.into_iter().collect(),
                }
            });
            Camera {
                camera_id: camera.id.clone(),
                corridor: camera.corridor.clone(),
                position_m: camera.position_m,
                healthy,
                detections: detections.collect(),
            }
        });
        Seen {
            failure: String::new(),
            cameras: cameras.collect(),
        }
    }

    /// Keeps up with the server, for ever.
    pub async fn watch(&self) {
        loop {
            let Err(why) = self.session().await;
            let news = {
                let mut state = self.state();
                let news = state.failure != why;
                *state = State {
                    failure: why.clone(),
                    ..State::default()
                };
                news
            };
            if news {
                warn!(
                    server = self.config.server,
                    why, "the cameras are not known"
                );
            }
            tokio::time::sleep(AGAIN_AFTER).await;
        }
    }

    fn client(&self) -> Result<Client, String> {
        let builder = ClientBuilder::new()
            .application_name("Caudalis")
            .application_uri(APPLICATION)
            .product_uri(APPLICATION)
            // A new session begins with everything as it is now, which an old one might not.
            .session_retry_limit(0)
            .recreate_subscriptions(false)
            .keep_alive_interval(Duration::from_secs(2))
            .max_failed_keep_alive_count(2)
            .request_timeout(ANSWER_WITHIN)
            .max_array_length(ARRAY)
            .trust_server_certs(false);
        let builder = match &self.config.security {
            Security::None => builder,
            Security::Encrypted(directory) => {
                builder.create_sample_keypair(true).pki_dir(directory)
            }
        };
        builder.client().map_err(|problems| problems.join(", "))
    }

    /// One session. It ends only with a failure, which is for an operator to read.
    async fn session(&self) -> Result<std::convert::Infallible, String> {
        let (policy, mode) = match self.config.security {
            Security::None => ("None", MessageSecurityMode::None),
            Security::Encrypted(_) => ("Basic256Sha256", MessageSecurityMode::SignAndEncrypt),
        };
        let mut client = self.client()?;
        let server = self.config.server.as_str();
        let endpoint: EndpointDescription =
            (server, policy, mode, UserTokenPolicy::anonymous()).into();
        let silent = |_| "The camera server does not answer".to_owned();
        let found = client.connect_to_matching_endpoint(endpoint, IdentityToken::Anonymous);
        let found = tokio::time::timeout(CONNECT_WITHIN, found).await;
        let found = found.map_err(silent)?;
        let (session, events) = found.map_err(|error| {
            let status = error.status();
            format!("The camera server does not answer: {status}")
        })?;
        let mut running = Running(events.spawn());
        let subscribed = async {
            session.wait_for_connection().await;
            self.subscribe(&session).await
        };
        let ended = |status: String| format!("The camera server has ended the session: {status}");
        tokio::select! {
            done = tokio::time::timeout(CONNECT_WITHIN, subscribed) => done.map_err(silent)??,
            status = &mut running.0 => {
                return Err(ended(status.map_or_else(|e| e.to_string(), |status| status.to_string())));
            }
        }
        self.state().failure.clear();
        info!(
            server,
            cameras = self.config.cameras.len(),
            "the cameras are known"
        );
        let status = (&mut running.0).await;
        let status = status.map_or_else(|error| error.to_string(), |status| status.to_string());
        Err(ended(status))
    }

    /// Has the server tell every node now and whenever it changes. Returns once all have been told.
    async fn subscribe(&self, session: &Session) -> Result<(), String> {
        let failed = |error: opcua::types::Error| {
            format!("The camera server refuses to tell: {}", error.status())
        };
        let namespaces = session.read_namespace_array().await.map_err(failed)?;
        let namespace = namespaces
            .get_index(&self.config.namespace)
            .ok_or_else(|| {
                format!(
                    "The camera server has no namespace {}",
                    self.config.namespace
                )
            })?;
        let mut nodes = HashMap::new();
        for (at, camera) in self.config.cameras.iter().enumerate() {
            let kinds = self.config.incidents.iter();
            let kinds = kinds.map(|(kind, pattern)| (What::Sees(*kind), pattern));
            for (what, pattern) in kinds.chain([(What::Connected, &self.config.connected)]) {
                let node = NodeId::new(namespace, Config::node(pattern, camera));
                nodes.insert(node, (at, what));
            }
        }
        let mut asked: Vec<_> = nodes.keys().cloned().collect();
        asked.sort_by_key(|node| nodes.get(node).copied());
        let state = self.state.clone();
        let known = nodes.clone();
        let changed = DataChangeCallback::new(move |value, item| {
            if let Some((at, what)) = known.get(&item.item_to_monitor().node_id) {
                let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                state.said.insert((*at, *what), lanes_of(*what, &value));
            }
        });
        let subscription = session
            .create_subscription(
                PUBLISH_EVERY,
                LIFETIME,
                KEEP_ALIVE,
                CHANGES,
                0,
                true,
                changed,
            )
            .await
            .map_err(failed)?;
        for some in asked.chunks(AT_ONCE) {
            let items = some.iter().cloned().map(MonitoredItemCreateRequest::from);
            let made = session
                .create_monitored_items(subscription, TimestampsToReturn::Neither, items.collect())
                .await
                .map_err(failed)?;
            for (node, item) in some.iter().zip(made) {
                if !item.result.status_code.is_good()
                    && let Some(key) = nodes.get(node)
                {
                    warn!(%node, status = %item.result.status_code, "the camera server does not have this node");
                    self.state().said.insert(*key, None);
                }
            }
        }
        // The first value of each comes by itself.
        while self.state().said.len() < nodes.len() {
            tokio::time::sleep(PUBLISH_EVERY / 5).await;
        }
        Ok(())
    }
}

/// The task of a session, which must not go on without it.
struct Running(tokio::task::JoinHandle<opcua::types::StatusCode>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}
