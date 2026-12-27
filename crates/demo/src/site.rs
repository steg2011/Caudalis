use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use caudalis_api::{GroupChange, Site};
use caudalis_core::{Dispatch, SiteCore};
use caudalis_fp_agent::DeviceKind;
use caudalis_host::{Clock, random};
use caudalis_node::{NodeEvent, Stopped};
use caudalis_noded::regroup;
use caudalis_proto::demo::{SignFace, Simulation};
use caudalis_proto::{DeviceId, FieldProcessorId, Now, Timestamp};
use caudalis_sim::{
    ADELAIDE_ROAD, Endpoint, Event, LinkProfile, SimLogDisk, World, WorldConfig, busy_hour,
};
use tokio::sync::{broadcast, oneshot};

use crate::controllers::{Controllers, Protocol};
use crate::faults::{Faults, NotDone};

/// Those that may be in control.
const NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];
/// How often the simulation catches up with the clock, if nobody asks for anything.
const STEP: Duration = Duration::from_millis(20);
/// How far it may fall behind, as when a laptop sleeps. More than this is left out.
const BEHIND: Duration = Duration::from_secs(5);
/// How long the platform takes to choose who has control, to hear of every sign, and to say who drives those that
/// several field processors could drive (ADR 0022).
const SETTLE: Duration = Duration::from_secs(110);
/// How many field processors on each side could take over the signs of one.
const NEIGHBOURS: usize = 2;

type Action = Box<dyn FnOnce(&mut Stage) + Send>;

/// The simulated world, and what the demonstration knows about it.
struct Stage {
    world: World,
    faults: Faults,
    controllers: Controllers,
    /// The road, as a file, and its version.
    road: (String, u64),
    /// The node whose operator API is served.
    node: Option<Endpoint>,
}

impl Stage {
    /// Goes on to the node in control, or stays while there is none. `None` if no node runs (spec 034,
    /// A11).
    fn connect(&mut self) -> Option<&Endpoint> {
        let runs = |node: &Endpoint| self.world.core(node).is_some();
        let stays = || self.node.clone().filter(runs);
        let any = || NODES.map(Endpoint::new).into_iter().find(runs);
        self.node = self.world.controller().or_else(stays).or_else(any);
        self.node.as_ref()
    }

    /// Gives both sites a road with another group. An installation has a new version for that, which goes to one
    /// site after the other (spec 036, A8).
    fn change_group(&mut self, signs: &[DeviceId], by_distance: bool) -> GroupChange {
        let (text, version) = &self.road;
        match regroup(text, signs, by_distance) {
            Ok((text, mut road, _)) => {
                road.version = version + 1;
                self.road = (text, road.version);
                self.world.load_road(road);
                GroupChange::Done(self.road.1)
            }
            Err(error) => GroupChange::Refused(error.problem),
        }
    }
}

/// The platform on the simulated motorways of Adelaide (spec 038), in real time, on a thread of its own. It stops
/// when the last of its clones is gone.
#[derive(Clone)]
pub struct Demo {
    actions: Sender<Action>,
    events: broadcast::WeakSender<NodeEvent>,
}

impl Demo {
    /// Starts it, and returns once it is in control of the signs.
    pub fn start(clock: Arc<dyn Clock>, protocol: Protocol) -> std::io::Result<Self> {
        let (actions, inbox) = channel();
        let (events, _) = broadcast::channel(1_000);
        let demo = Self {
            actions,
            events: events.downgrade(),
        };
        let thread = std::thread::Builder::new().name("world".to_owned());
        let (ready, started) = channel();
        thread.spawn(move || {
            let mut config = WorldConfig::adelaide(LinkProfile::steady(10));
            // The time it takes to settle has then passed as well, so that its clocks are right.
            let settled = clock.now().wall.as_millis();
            config.start =
                Timestamp::from_millis(settled.saturating_sub(SETTLE.as_millis() as u64));
            share_with_neighbours(&mut config);
            let version = config.road.version;
            let mut world = World::new(config.clone(), random());
            let controllers = Controllers::connect(&mut world, &clock, protocol);
            for (field, signs) in &config.fields {
                let guests = config.guests.get(field).into_iter().flatten();
                let services = controllers.services(signs.keys().chain(guests));
                world.install_manager(&Endpoint::new(field.as_str()), services);
            }
            let faults = Faults::new(&config, &world, &controllers);
            for station in world.stations() {
                let traffic = busy_hour(&station);
                world.set_traffic(&station, traffic);
            }
            world.run_for(SETTLE);
            // What happened before anybody could look is no news.
            world.take_history();
            // Whoever waits for it may have given up.
            let _ = ready.send(());
            let mut stage = Stage {
                world,
                faults,
                controllers,
                road: (ADELAIDE_ROAD.to_owned(), version),
                node: None,
            };
            stage.connect();
            run(stage, &*clock, &inbox, &events);
        })?;
        started.recv().map_err(std::io::Error::other)?;
        Ok(demo)
    }

    /// Breaks a part of the simulation, or repairs it.
    pub async fn set_fault(
        &self,
        part: String,
        fault: String,
        broken: bool,
    ) -> Result<Result<(), NotDone>, Stopped> {
        self.on(move |stage| {
            let Stage { world, faults, .. } = stage;
            faults.set(world, &part, &fault, broken)
        })
        .await
    }

    /// Repairs everything.
    pub async fn repair(&self) -> Result<(), Stopped> {
        self.on(|stage| stage.faults.repair(&mut stage.world)).await
    }

    /// Everything that can fail, and what has.
    pub async fn simulation(&self) -> Result<Simulation, Stopped> {
        self.on(|stage| {
            let node = stage.connect().map(|node| node.as_str().to_owned());
            stage.faults.show(&node.unwrap_or_default())
        })
        .await
    }

    /// What somebody in front of a sign sees. `None` if there is no such sign.
    pub async fn sign_face(&self, sign: DeviceId) -> Result<Option<SignFace>, Stopped> {
        self.on(move |stage| stage.controllers.face(&sign)).await
    }

    async fn on<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Stage) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        let action: Action = Box::new(move |stage| {
            let result = action(stage);
            // Whoever asked may have given up.
            let _ = reply.send(result);
        });
        self.actions.send(action).map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }
}

/// Puts the speed signs and the message signs on the network, where the next field processors along the road
/// can drive them too. Lane signs stay wired, and so do detectors. Nobody has published how the real ones are connected.
fn share_with_neighbours(config: &mut WorldConfig) {
    let number = |field: &FieldProcessorId| {
        let digits = field
            .as_str()
            .trim_start_matches(|c: char| !c.is_ascii_digit());
        digits.parse::<u32>().unwrap_or(u32::MAX)
    };
    let mut fields: Vec<_> = config.fields.keys().cloned().collect();
    fields.sort_by_key(number);
    let canary = config.road.canary.clone();
    for (at, field) in fields.iter().enumerate() {
        let near = at.saturating_sub(NEIGHBOURS)..(at + NEIGHBOURS + 1).min(fields.len());
        let others = near
            .filter(|other| *other != at)
            .filter_map(|other| fields.get(other));
        let signs = others
            .filter_map(|other| config.fields.get(other))
            .flatten();
        let networked = signs.filter(|(sign, device)| {
            device.kind != DeviceKind::Lane && Some(*sign) != canary.as_ref()
        });
        let guests = networked.map(|(sign, _)| sign.clone()).collect();
        config.guests.insert(field.clone(), guests);
    }
}

/// Keeps the simulation at the time of the clock, until nobody can ask for anything any more.
fn run(
    mut stage: Stage,
    clock: &dyn Clock,
    inbox: &Receiver<Action>,
    events: &broadcast::Sender<NodeEvent>,
) {
    let mut last = clock.now().uptime;
    loop {
        let action = match inbox.recv_timeout(STEP) {
            Ok(action) => Some(action),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = clock.now().uptime;
        stage.world.run_for(now.since(last).min(BEHIND));
        last = now;
        if let Some(action) = action {
            action(&mut stage);
        }
        // Nothing is kept, or a day would fill the memory.
        let node = stage.connect().cloned();
        for entry in stage.world.take_history() {
            if let Event::Alarm { node: at, alarm }
            | Event::AlarmNews {
                node: at,
                news: alarm,
            } = entry.event
                && Some(at) == node
            {
                // Nobody may be listening.
                let _ = events.send(NodeEvent::Alarm(alarm));
            }
        }
    }
}

impl Site for Demo {
    type Log = SimLogDisk;

    async fn act<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut SiteCore<SimLogDisk>, Now) -> (T, Vec<Dispatch>) + Send + 'static,
    ) -> Result<T, Stopped> {
        let answer = self.on(move |stage| {
            let node = stage.connect()?.clone();
            stage.world.act(&node, action)
        });
        match answer.await? {
            Some(answer) => Ok(answer),
            // No node runs. That is not the end of the demonstration, only no answer for now.
            None => std::future::pending().await,
        }
    }

    fn events(&self) -> Result<broadcast::Receiver<NodeEvent>, Stopped> {
        Ok(self.events.upgrade().ok_or(Stopped)?.subscribe())
    }

    fn tell(&self, event: NodeEvent) {
        if let Some(events) = self.events.upgrade() {
            let _ = events.send(event);
        }
    }

    fn can_change_groups(&self) -> bool {
        true
    }

    async fn change_group(
        &self,
        signs: Vec<DeviceId>,
        by_distance: bool,
    ) -> Result<GroupChange, Stopped> {
        self.on(move |stage| stage.change_group(&signs, by_distance))
            .await
    }
}
