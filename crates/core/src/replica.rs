use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_proto::log::peer_message::Body;
use caudalis_proto::log::{
    Corridor, CorridorHash, CorridorRequest, Event, Hashes, LogRecord, PeerMessage, Records,
    Standing, Status,
};
use caudalis_proto::{BadEvent, EventId, Message, NodeId, SiteId, Uptime};
use tracing::{error, info, warn};

use crate::log::{EVENT_BYTES, EventLog, MESSAGE_BYTES};
use crate::{Alarm, Extent, LogStore, LogStoreError, Projection, Said};

/// Settings of one node's copy of the event log.
#[derive(Clone, Debug)]
pub struct ReplicaConfig {
    /// This node.
    pub node: NodeId,
    /// Every other node, with its site.
    pub peers: BTreeMap<NodeId, SiteId>,
    /// How often to tell the others how far the log goes.
    pub status_every: Duration,
    /// How often the active node sends its hashes (INV-23).
    pub compare_every: Duration,
    /// How long a returning node waits for one that does not answer. Also how long it must
    /// have been alone to count as returning (INV-24).
    pub join_timeout: Duration,
    /// How often to try an event before setting it aside (INV-25).
    pub max_tries: u32,
    /// The most events to send at once.
    pub batch: usize,
}

impl ReplicaConfig {
    /// The default settings.
    pub fn new(node: NodeId, peers: BTreeMap<NodeId, SiteId>) -> Self {
        Self {
            node,
            peers,
            status_every: Duration::from_millis(200),
            compare_every: Duration::from_secs(5),
            join_timeout: Duration::from_secs(10),
            max_tries: 3,
            batch: 100,
        }
    }
}

/// How long the last word from a node counts as news when control is about to go there.
const RECENT: Duration = Duration::from_secs(1);

/// How long a node may lack events that it knows of before it counts as one that has been
/// away (INV-24).
const MAX_LAG: Duration = Duration::from_secs(2);

/// How long nothing may come in, not even what a node sends to itself.
const MAX_SILENCE: Duration = Duration::from_millis(2_500);

/// More time than this between two ticks means that the program did not run.
const TICK: Duration = Duration::from_millis(100);

/// The most events to process at one tick, so that a long log does not hold up the rest.
const PER_TICK: usize = 200;

#[derive(Clone, Debug, Default)]
struct Peer {
    heard_at: Option<Uptime>,
    /// How far its log went at last word.
    extent: Extent,
    ready: bool,
    /// How far its log went when it answered this node's present question.
    answer: Option<Extent>,
    /// The assignment that brought the road that it runs for good, as far as it has said.
    road: Option<u64>,
    /// What it runs and has found.
    standing: Option<Standing>,
}

/// What a node knows of another.
#[derive(Clone, Debug)]
pub struct Other<'a> {
    /// The other node.
    pub node: &'a NodeId,
    /// Where it is.
    pub site: &'a SiteId,
    /// `None` if it has not been heard yet.
    pub heard_at: Option<Uptime>,
    /// It has caught up.
    pub ready: bool,
    /// It has every event that this node has.
    pub complete: bool,
    /// What it runs, if it says so.
    pub standing: Option<&'a Standing>,
}

/// One node's copy of the event log, and the picture it builds from it.
///
/// It does no I/O but through its store. Give it the messages of other nodes, call
/// [`on_tick`](Self::on_tick) often, and pass on what [`take_messages`](Self::take_messages)
/// returns.
#[derive(Clone, Debug)]
pub struct Replica<S> {
    config: ReplicaConfig,
    log: EventLog<S>,
    projection: Projection,
    /// Events not yet in the projection, with how often each was tried.
    queue: BTreeMap<EventId, u32>,
    /// Events set aside for good.
    dead: BTreeSet<EventId>,
    peers: BTreeMap<NodeId, Peer>,
    /// Asked of every node on returning. New each time.
    question: u64,
    returned_at: Uptime,
    /// When each other site was last heard.
    heard_at: BTreeMap<SiteId, Uptime>,
    /// Since when this node has lacked something, and how far it must get.
    behind: Option<(Uptime, Extent)>,
    /// The same moment for operators. Starting over does not make it a later one.
    lacking_since: Option<Uptime>,
    /// Parts of one corridor that have come.
    parts: Vec<Corridor>,
    /// See [`tell_road`](Self::tell_road).
    road: Option<u64>,
    /// See [`tell_standing`](Self::tell_standing).
    standing: Standing,
    started_at: Uptime,
    /// The operator knows that the disk fails.
    disk_failed: bool,
    ticked_at: Uptime,
    /// How long nothing has come in, not even from itself.
    silence: Duration,
    /// It has been longer than [`MAX_SILENCE`].
    deaf: bool,
    ready: bool,
    next_status: Uptime,
    next_compare: Uptime,
    outbox: Vec<(NodeId, PeerMessage)>,
    alarms: Vec<Alarm>,
}

impl<S: LogStore> Replica<S> {
    /// Starts from what is on disk. `boot` must be random and new each time.
    pub fn start(
        config: ReplicaConfig,
        store: S,
        boot: u64,
        now: Uptime,
    ) -> Result<Self, LogStoreError> {
        let (log, tries) = EventLog::load(store)?;
        let tried = |id: &EventId| (*id, tries.get(id).copied().unwrap_or_default());
        let queue = log.records().map(|(id, _)| tried(id)).collect();
        let peers = config.peers.keys();
        let sites = config.peers.values();
        Ok(Self {
            peers: peers.map(|p| (p.clone(), Peer::default())).collect(),
            heard_at: sites.map(|site| (site.clone(), now)).collect(),
            behind: None,
            lacking_since: None,
            parts: Vec::new(),
            road: None,
            standing: Standing::default(),
            started_at: now,
            ticked_at: now,
            silence: Duration::ZERO,
            deaf: false,
            disk_failed: false,
            log,
            projection: Projection::default(),
            queue,
            dead: BTreeSet::new(),
            question: boot.max(1),
            returned_at: now,
            ready: false,
            next_status: now,
            next_compare: now + config.compare_every,
            outbox: Vec::new(),
            alarms: Vec::new(),
            config,
        })
    }

    /// The node this copy is on.
    pub fn node(&self) -> &NodeId {
        &self.config.node
    }

    /// The picture so far.
    pub fn projection(&self) -> &Projection {
        &self.projection
    }

    /// The picture, for tests that damage it.
    pub fn projection_mut(&mut self) -> &mut Projection {
        &mut self.projection
    }

    /// How far the log goes.
    pub fn extent(&self) -> &Extent {
        self.log.extent()
    }

    /// An event in the log.
    pub fn event(&self, id: EventId) -> Option<&LogRecord> {
        self.log.get(id)
    }

    /// Has it caught up since it last returned? If not it may not take the lease or serve
    /// operators (INV-24).
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Events that were set aside (INV-25).
    pub fn dead_letters(&self) -> &BTreeSet<EventId> {
        &self.dead
    }

    /// The name that the next event of an epoch will get.
    pub(crate) fn next_event(&self, epoch: u64) -> EventId {
        self.log.next(epoch)
    }

    /// Writes an event. Only the holder of the lease may, under its epoch.
    pub(crate) fn write(&mut self, epoch: u64, event: &Event) -> Result<EventId, BadEvent> {
        event.check()?;
        let size = event.encoded_len();
        if size > EVENT_BYTES {
            return Err(BadEvent::TooLarge(size));
        }
        let id = self.log.next(epoch);
        let record = LogRecord {
            id: Some(id.into()),
            event: event.encode_to_vec().into(),
        };
        self.projection.apply(&record)?;
        self.log.write(record.clone());
        let records = Records {
            records: vec![record],
        };
        for peer in self.config.peers.keys().cloned().collect::<Vec<_>>() {
            self.send(&peer, Body::Records(records.clone()));
        }
        Ok(id)
    }

    fn send(&mut self, to: &NodeId, body: Body) {
        let message = PeerMessage {
            node_id: self.config.node.as_str().to_owned(),
            body: Some(body),
        };
        self.outbox.push((to.clone(), message));
    }

    /// Sends a message to every other node.
    pub(crate) fn send_to_all(&mut self, body: &Body) {
        let peers: Vec<_> = self.peers.keys().cloned().collect();
        for peer in peers {
            self.send(&peer, body.clone());
        }
    }

    /// Whether this is one of the other nodes.
    pub(crate) fn knows(&self, node: &str) -> bool {
        self.peers.contains_key(&NodeId::new(node))
    }

    fn send_status(&mut self, to: &NodeId, answer: u64) {
        let answered = self.peers.get(to).is_some_and(|p| p.answer.is_some());
        let status = Status {
            last: self.log.extent().to_proto(),
            ready: self.ready,
            question: if self.ready || answered {
                0
            } else {
                self.question
            },
            answer,
            road_assignment: self.road,
            standing: Some(self.standing.clone()),
        };
        self.send(to, Body::Status(status));
    }

    /// The first operator events after those that somebody has, who knows the last of each
    /// epoch: at most `limit`, and as many as go into one message.
    pub fn events_after(&self, known: &BTreeMap<u64, u64>, limit: usize) -> Vec<LogRecord> {
        self.log.missing_from(&Extent::from(known.clone()), limit)
    }

    /// When this node started.
    pub fn started_at(&self) -> Uptime {
        self.started_at
    }

    /// The assignment that brought the road that this node runs, for the others. `None` while
    /// it may go back to another.
    pub fn tell_road(&mut self, assignment: Option<u64>) {
        self.road = assignment;
    }

    /// Whether the next tick tells the others how this node is.
    pub(crate) fn status_due(&self, now: Uptime) -> bool {
        now >= self.next_status
    }

    /// What this node runs and has found, for the gate of the node in control (ADR 0015).
    pub(crate) fn tell_standing(&mut self, standing: Standing) {
        self.standing = standing;
    }

    /// What the nodes of a site have said of themselves just now.
    pub(crate) fn standings(
        &self,
        now: Uptime,
        site: &SiteId,
    ) -> BTreeMap<NodeId, Result<Said, String>> {
        let there = self.config.peers.iter().filter(|(_, at)| *at == site);
        let said = there.map(|(id, _)| {
            let peer = self.peers.get(id);
            let recent = |p: &&Peer| p.heard_at.is_some_and(|at| now.since(at) < RECENT);
            let said = peer.filter(recent).map(|peer| Said {
                ready: peer.ready,
                standing: peer.standing.clone(),
            });
            let said = said.ok_or_else(|| format!("nothing heard for {RECENT:?}"));
            (id.clone(), said)
        });
        said.collect()
    }

    /// The other nodes and their sites, with when each was last heard, whether it has caught up, whether
    /// it has every event that this one has, and what it runs.
    pub fn others(&self) -> impl Iterator<Item = Other<'_>> {
        self.config.peers.iter().map(|(node, site)| {
            let peer = self.peers.get(node);
            Other {
                node,
                site,
                heard_at: peer.and_then(|peer| peer.heard_at),
                ready: peer.is_some_and(|peer| peer.ready),
                complete: peer.is_some_and(|peer| peer.extent.covers(self.extent())),
                standing: peer.and_then(|peer| peer.standing.as_ref()),
            }
        })
    }

    /// The other nodes, and what they last said about the road that they run for good.
    pub fn roads(&self) -> impl Iterator<Item = (&SiteId, Option<u64>)> {
        let peers = self.config.peers.iter();
        peers.map(|(id, site)| (site, self.peers.get(id).and_then(|peer| peer.road)))
    }

    /// Takes a message from another node. `active` says whether this node holds the lease.
    pub fn on_message(&mut self, now: Uptime, message: &PeerMessage, active: bool) {
        let from = NodeId::new(&message.node_id);
        if from == self.config.node {
            self.silence = Duration::ZERO;
            if std::mem::take(&mut self.deaf) {
                info!(node = %from, "the bus is back");
                self.returning(now);
            }
            return;
        }
        let Some(site) = self.config.peers.get(&from) else {
            warn!(node = %from, "message from an unknown node");
            return;
        };
        let heard_at = self.heard_at.insert(site.clone(), now).unwrap_or(now);
        if now.since(heard_at) >= self.config.join_timeout {
            info!(node = %self.config.node, %site, "a site is back after silence");
            self.returning(now);
        }
        if let Some(peer) = self.peers.get_mut(&from) {
            peer.heard_at = Some(now);
        }
        match &message.body {
            Some(Body::Status(status)) => self.on_status(&from, status),
            Some(Body::Records(records)) => {
                let news = self.log.accept(&records.records);
                self.queue.extend(news.iter().map(|id| (*id, 0)));
                if !news.is_empty() {
                    // It may have more, and may be waiting to hear.
                    self.send_status(&from, 0);
                }
            }
            Some(Body::Hashes(hashes)) if !active => self.on_hashes(&from, hashes),
            // While an event waits, the picture does not go as far as the log.
            Some(Body::CorridorRequest(request)) if active && self.queue.is_empty() => {
                self.rebuild(&request.corridor);
                let records = self.projection.corridor(&request.corridor);
                let parts = split(records);
                for (part, records) in (0..).zip(&parts) {
                    let corridor = Corridor {
                        corridor: request.corridor.clone(),
                        last: self.log.extent().to_proto(),
                        records: records.clone(),
                        part,
                        parts: parts.len() as u32,
                    };
                    self.send(&from, Body::Corridor(corridor));
                }
            }
            Some(Body::Corridor(corridor)) if !active && self.level_with(&corridor.last) => {
                let Some(records) = self.collect(corridor) else {
                    return;
                };
                let (name, records) = (&corridor.corridor, &records);
                // INV-25: what was set aside is never tried again.
                if records.iter().any(|r| self.dead.contains(&r.event_id())) {
                    return;
                }
                let changed = self.projection.replace_corridor(name, records);
                info!(corridor = %name, changed, "corridor fetched from the active node");
            }
            // From a later release, or for the other role.
            _ => {}
        }
    }

    /// Puts the parts of a corridor together. Returns its records once all have come.
    fn collect(&mut self, corridor: &Corridor) -> Option<Vec<LogRecord>> {
        if corridor.parts <= 1 {
            return Some(corridor.records.clone());
        }
        let whole = |c: &Corridor| (c.corridor.clone(), c.last.clone(), c.parts);
        if self.parts.first().map(whole) != Some(whole(corridor)) {
            self.parts.clear();
        }
        if self.parts.iter().all(|part| part.part != corridor.part) {
            self.parts.push(corridor.clone());
        }
        if self.parts.len() < corridor.parts as usize {
            return None;
        }
        let mut parts = std::mem::take(&mut self.parts);
        parts.sort_by_key(|part| part.part);
        Some(parts.into_iter().flat_map(|part| part.records).collect())
    }

    fn on_status(&mut self, from: &NodeId, status: &Status) {
        let extent = Extent::from(status.last.as_slice());
        let missing = self.log.missing_from(&extent, self.config.batch);
        if let Some(peer) = self.peers.get_mut(from) {
            if status.answer == self.question {
                peer.answer = Some(extent.clone());
            }
            peer.extent = extent;
            peer.ready = status.ready;
            peer.road = status.road_assignment;
            peer.standing.clone_from(&status.standing);
        }
        if status.question != 0 {
            self.send_status(from, status.question);
        }
        if !missing.is_empty() {
            self.send(from, Body::Records(Records { records: missing }));
        }
    }

    /// Starts over as a node that has been away.
    fn returning(&mut self, now: Uptime) {
        info!(node = %self.config.node, "catching up");
        self.ready = false;
        self.behind = None;
        self.returned_at = now;
        self.question = self.question.wrapping_add(1).max(1);
        self.next_status = now;
        for peer in self.peers.values_mut() {
            peer.answer = None;
        }
    }

    /// Is this node's picture complete, up to exactly this point?
    fn level_with(&self, last: &[caudalis_proto::log::EventId]) -> bool {
        self.queue.is_empty() && *self.log.extent() == Extent::from(last)
    }

    fn on_hashes(&mut self, from: &NodeId, hashes: &Hashes) {
        let set_aside: BTreeSet<EventId> = hashes.set_aside.iter().map(EventId::from).collect();
        // The operator knows of what was set aside. It is not drift, and must not be fetched.
        if !self.level_with(&hashes.last) || set_aside != self.dead {
            return;
        }
        let theirs = hashes.corridors.iter();
        let theirs: BTreeMap<_, _> = theirs.map(|c| (c.corridor.clone(), c.hash)).collect();
        let ours = self.projection.hashes();
        let corridors: BTreeSet<_> = theirs.keys().chain(ours.keys()).collect();
        for corridor in corridors {
            if theirs.get(corridor) != ours.get(corridor) {
                self.drift(corridor);
                let corridor = corridor.clone();
                self.send(from, Body::CorridorRequest(CorridorRequest { corridor }));
            }
        }
    }

    fn drift(&mut self, corridor: &str) {
        error!(node = %self.config.node, corridor, "projections differ");
        let corridor = corridor.into();
        self.alarms.push(Alarm::Drift { corridor });
    }

    /// Builds one corridor again from the log.
    fn rebuild(&mut self, corridor: &str) {
        let mut fresh = Projection::default();
        for (id, record) in self.log.records() {
            if !self.dead.contains(id) && !self.queue.contains_key(id) {
                // It was read before.
                let _ = fresh.apply(record);
            }
        }
        let records = fresh.corridor(corridor);
        if self.projection.replace_corridor(corridor, &records) {
            self.drift(corridor);
        }
    }

    /// Does what is due.
    pub fn on_tick(&mut self, now: Uptime, active: bool) {
        self.log.save();
        self.process();
        self.listen(now);
        self.watch_health(now);
        if !self.ready && !self.deaf && self.caught_up(now) {
            info!(node = %self.config.node, extent = %self.log.extent(), "caught up");
            self.ready = true;
        }
        let peers: Vec<_> = self.config.peers.keys().cloned().collect();
        if now >= self.next_status {
            self.next_status = now + self.config.status_every;
            for peer in &peers {
                self.send_status(peer, 0);
            }
            self.outbox.push((self.config.node.clone(), self.to_self()));
        }
        if active && now >= self.next_compare && self.queue.is_empty() {
            self.next_compare = now + self.config.compare_every;
            let hashes = self.projection.hashes().into_iter();
            let hashes = Hashes {
                last: self.log.extent().to_proto(),
                corridors: hashes
                    .map(|(corridor, hash)| CorridorHash { corridor, hash })
                    .collect(),
                set_aside: self.dead.iter().map(|id| (*id).into()).collect(),
            };
            for peer in &peers {
                self.send(peer, Body::Hashes(hashes.clone()));
            }
        }
    }

    /// What this node sends itself to learn whether anything comes in.
    fn to_self(&self) -> PeerMessage {
        PeerMessage {
            node_id: self.config.node.as_str().to_owned(),
            body: None,
        }
    }

    /// Notices that nothing comes in (spec 005, A18). Such a node hears no reply and no
    /// report, and does not know what the others do.
    fn listen(&mut self, now: Uptime) {
        // A program that was frozen has not listened either.
        let since = now.since(self.ticked_at).min(TICK);
        self.ticked_at = now;
        self.silence += since;
        if self.silence >= MAX_SILENCE && !self.deaf {
            error!(node = %self.config.node, "nothing comes in over the bus");
            self.deaf = true;
            self.returning(now);
            self.alarms.push(Alarm::BusLost);
        }
    }

    /// Every other node, how long ago it was heard, and how far its log went then.
    pub fn peers(&self, now: Uptime) -> impl Iterator<Item = (&NodeId, Option<Duration>, &Extent)> {
        let ago = move |peer: &Peer| peer.heard_at.map(|at| now.since(at));
        self.peers
            .iter()
            .map(move |(id, peer)| (id, ago(peer), &peer.extent))
    }

    /// For how long this node has lacked an event that it knows of, or not worked it in. Zero if
    /// it has them all.
    pub fn behind(&self, now: Uptime) -> Duration {
        let since = self.lacking_since;
        since.map(|since| now.since(since)).unwrap_or_default()
    }

    /// Whether nothing comes in. Such a node must not be in control.
    pub fn deaf(&self) -> bool {
        self.deaf
    }

    /// Notices that this node cannot keep up, or cannot save.
    fn watch_health(&mut self, now: Uptime) {
        let failing = self.log.failing();
        if failing && !self.disk_failed {
            self.alarms.push(Alarm::LogDiskFailed);
        }
        self.disk_failed = failing;
        let ours = self.log.extent();
        let there = |goal: &Extent| self.queue.is_empty() && ours.covers(goal);
        // A node that has been silent for so long is not waited for (spec 004, A9), and neither is what
        // only it had: nobody can send that. A node that went on waiting would start over each time it
        // was ready, and a site that has lost the other could not take control, or keep its operators.
        let silent = self.config.join_timeout;
        let heard = |peer: &&Peer| peer.heard_at.is_some_and(|at| now.since(at) < silent);
        let can_come = |goal: &Extent| {
            let has = |peer: &Peer| peer.extent.covers(goal);
            !self.queue.is_empty() || self.peers.values().filter(heard).any(has)
        };
        let lacks = |goal: &Extent| !there(goal) && can_come(goal);
        let mut too_long = false;
        if let Some((since, goal)) = self.behind.take_if(|(_, goal)| lacks(goal)) {
            too_long = self.ready && now.since(since) >= MAX_LAG;
            self.behind = Some((since, goal));
        } else {
            let extents = self.peers.values().filter(heard).map(|peer| &peer.extent);
            let goal = extents.chain([ours]).find(|goal| !there(goal));
            // What it lacked before is here now, if it has not just started over.
            let same = self.lacking_since.filter(|_| self.behind.is_none());
            self.behind = goal.map(|goal| (now, goal.clone()));
            self.lacking_since = self.behind.as_ref().map(|_| same.unwrap_or(now));
        }
        if too_long {
            self.returning(now);
        }
    }

    /// Tries the events that are waiting, once each.
    fn process(&mut self) {
        let waiting: Vec<_> = self.queue.iter().take(PER_TICK).collect();
        let waiting: Vec<_> = waiting.into_iter().map(|(id, n)| (*id, *n)).collect();
        for (id, tries) in waiting {
            if tries >= self.config.max_tries {
                self.set_aside(id, "it stopped the process every time");
                continue;
            }
            // Saved first: this try may be the end of the process (INV-25).
            let tries = tries + 1;
            if !self.log.trying(id, tries) {
                return;
            }
            let result = match self.log.get(id) {
                Some(record) => self.projection.apply(record),
                None => Ok(()),
            };
            match result {
                Ok(()) => {
                    self.queue.remove(&id);
                    self.log.processed(id);
                }
                Err(error) if tries >= self.config.max_tries => {
                    self.set_aside(id, &error.to_string());
                }
                Err(error) => {
                    warn!(%error, event = %id, tries, "event not processed");
                    self.queue.insert(id, tries);
                }
            }
        }
    }

    fn set_aside(&mut self, id: EventId, reason: &str) {
        error!(node = %self.config.node, event = %id, reason, "event set aside");
        self.queue.remove(&id);
        self.dead.insert(id);
        let reason = reason.to_owned();
        self.alarms.push(Alarm::EventSetAside { event: id, reason });
    }

    /// Has it got everything there is to get (spec 004, A9)?
    fn caught_up(&self, now: Uptime) -> bool {
        let waited = |since: Uptime| now.since(since) >= self.config.join_timeout;
        let extent = self.log.extent();
        self.queue.is_empty()
            && self.peers.values().all(|peer| {
                let heard_at = peer.heard_at.unwrap_or_default().max(self.returned_at);
                peer.answer.as_ref().is_some_and(|a| extent.covers(a))
                    || waited(heard_at)
                    // It is heard, but does not hear the question.
                    || (waited(self.returned_at) && extent.covers(&peer.extent))
            })
    }

    /// Is a node at this site ready to take over? With `level`, it must also have every
    /// event that this node has.
    pub(crate) fn can_take_over(&self, now: Uptime, site: &SiteId, level: bool) -> bool {
        let mut peers = self.peers.iter();
        peers.any(|(node, peer)| {
            self.config.peers.get(node) == Some(site)
                && peer.ready
                && peer.heard_at.is_some_and(|at| now.since(at) < RECENT)
                && (!level || peer.extent.covers(self.log.extent()))
        })
    }

    /// Takes the messages to send.
    pub fn take_messages(&mut self) -> Vec<(NodeId, PeerMessage)> {
        std::mem::take(&mut self.outbox)
    }

    /// Takes the alarms raised since the last call.
    pub fn take_alarms(&mut self) -> Vec<Alarm> {
        std::mem::take(&mut self.alarms)
    }
}

/// Splits records into as many parts as it takes messages. At least one.
fn split(records: Vec<LogRecord>) -> Vec<Vec<LogRecord>> {
    let mut parts = vec![Vec::new()];
    let mut room = MESSAGE_BYTES;
    for record in records {
        let size = record.encoded_len();
        if size > room {
            parts.push(Vec::new());
            room = MESSAGE_BYTES;
        }
        room = room.saturating_sub(size);
        if let Some(part) = parts.last_mut() {
            part.push(record);
        }
    }
    parts
}
