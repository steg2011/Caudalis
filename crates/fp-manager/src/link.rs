use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Incoming, Link, LinkConfig, Tls, subject};
use caudalis_proto::manage::{FieldOrder, FieldOrderAnswer, MachineReport};
use caudalis_proto::{FieldProcessorId, Message, SiteId, Uptime};
use tokio::sync::mpsc;
use tracing::{info, warn};

/// How long a server may say nothing. The next one is tried then.
const SILENT_AFTER: Duration = Duration::from_secs(16);
/// How long a connection may take to be made. After an outage everybody comes at once.
const PATIENCE: Duration = Duration::from_secs(8);

struct Site {
    id: SiteId,
    servers: Vec<String>,
    /// Counts the servers tried. The link has this number.
    tried: u64,
    link: Link,
    /// When a node behind it last answered, or the link was opened.
    heard_at: Uptime,
    /// A node has answered.
    up: bool,
}

/// The ways to the sites: to one server of each, and on to the next if no node answers there.
pub struct Sites {
    field: FieldProcessorId,
    tls: Option<Tls>,
    clock: Arc<dyn Clock>,
    inbox: mpsc::Sender<Incoming>,
    sites: Vec<Site>,
}

impl Sites {
    /// Starts connecting to each site. What comes goes to `inbox`.
    pub fn open(
        field: FieldProcessorId,
        sites: &BTreeMap<SiteId, Vec<String>>,
        tls: Option<Tls>,
        clock: Arc<dyn Clock>,
        inbox: mpsc::Sender<Incoming>,
    ) -> Self {
        let mut all = Self {
            field,
            tls,
            clock,
            inbox,
            sites: Vec::new(),
        };
        for (n, (id, servers)) in (0..).zip(sites) {
            // Each has numbers of its own.
            let tried = n << 32;
            all.sites.push(Site {
                id: id.clone(),
                servers: servers.clone(),
                tried,
                link: all.connect(servers, tried),
                heard_at: all.clock.now().uptime,
                up: false,
            });
        }
        all
    }

    fn connect(&self, servers: &[String], tried: u64) -> Link {
        let at = usize::try_from(tried & u64::from(u32::MAX)).unwrap_or_default();
        let server = servers.get(at % servers.len().max(1));
        let config = LinkConfig {
            id: tried,
            server: server.cloned().unwrap_or_default(),
            name: format!("manager of {}", self.field),
            subjects: vec![
                subject::field_order(&self.field),
                subject::machine_heard(&self.field),
            ],
            tls: self.tls.clone(),
        };
        Link::open_within(config, PATIENCE, self.clock.clone(), self.inbox.clone())
    }

    /// Tells every site how the machine is, and goes on to another server where nobody answers.
    pub fn report(&mut self, report: &MachineReport) {
        let now = self.clock.now().uptime;
        for n in 0..self.sites.len() {
            let Some(site) = self.sites.get(n) else {
                continue;
            };
            if now.since(site.heard_at) >= SILENT_AFTER {
                let tried = site.tried + 1;
                let link = self.connect(&site.servers, tried);
                if let Some(site) = self.sites.get_mut(n) {
                    if site.up {
                        warn!(site = %site.id, "site lost");
                    }
                    (site.tried, site.link) = (tried, link);
                    (site.heard_at, site.up) = (now, false);
                }
            }
        }
        self.send(&subject::machine_report(&self.field), report);
    }

    /// Tells every site what came of an order.
    pub fn answer(&self, answer: &FieldOrderAnswer) {
        self.send(&subject::field_order_answer(&self.field), answer);
    }

    fn send(&self, subject: &str, message: &impl Message) {
        let message = message.encode_to_vec();
        for site in &self.sites {
            site.link.send(subject.to_owned(), message.clone());
        }
    }

    /// Takes what came from a site. Returns an order, if it is one.
    pub fn on_message(&mut self, message: Incoming) -> Option<FieldOrder> {
        let now = self.clock.now().uptime;
        let site = self.sites.iter_mut().find(|s| s.tried == message.link)?;
        site.heard_at = now;
        if !std::mem::replace(&mut site.up, true) {
            info!(site = %site.id, "connected");
        }
        if message.subject != subject::field_order(&self.field) {
            return None;
        }
        let order = FieldOrder::decode(message.payload);
        order
            .inspect_err(|error| warn!(%error, "undecodable order"))
            .ok()
    }

    /// The sites, and whether each can be reached.
    pub fn up(&self) -> impl Iterator<Item = (&SiteId, bool)> {
        self.sites.iter().map(|site| (&site.id, site.up))
    }
}
