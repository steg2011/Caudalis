use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use caudalis_api::Site;
use caudalis_core::{Dispatch, SiteCore};
use caudalis_host::{Clock, random};
use caudalis_node::{NodeEvent, Stopped};
use caudalis_proto::{DeviceId, Now};
use caudalis_sim::{Endpoint, Event, LinkProfile, SimLogDisk, World, WorldConfig, busy_hour};
use tokio::sync::{broadcast, oneshot};

/// The node whose operator API is served.
const NODE: &str = "a1";
/// How often the simulation catches up with the clock, if nobody asks for anything.
const STEP: Duration = Duration::from_millis(20);
/// How far it may fall behind, as when a laptop sleeps. More than this is left out.
const BEHIND: Duration = Duration::from_secs(5);
/// How long the platform takes to choose who has control and to hear of every sign.
const SETTLE: Duration = Duration::from_secs(20);

type Action = Box<dyn FnOnce(&mut World) + Send>;

/// The platform on a simulated South Eastern Freeway, in real time, on a thread of its own. It stops
/// when the last of its clones is gone.
#[derive(Clone)]
pub struct Demo {
    actions: Sender<Action>,
    events: broadcast::WeakSender<NodeEvent>,
}

impl Demo {
    /// Starts it, and returns once it is in control of the signs.
    pub fn start(clock: Arc<dyn Clock>) -> std::io::Result<Self> {
        let (actions, inbox) = channel();
        let (events, _) = broadcast::channel(1_000);
        let demo = Self {
            actions,
            events: events.downgrade(),
        };
        let thread = std::thread::Builder::new().name("world".to_owned());
        let (ready, started) = channel();
        thread.spawn(move || {
            let mut config = WorldConfig::sef(LinkProfile::steady(10));
            config.start = clock.now().wall;
            let mut world = World::new(config, random());
            for station in world.stations() {
                let traffic = busy_hour(&station);
                world.set_traffic(&station, traffic);
            }
            world.run_for(SETTLE);
            // What happened before anybody could look is no news.
            world.take_history();
            // Whoever waits for it may have given up.
            let _ = ready.send(());
            run(world, &*clock, &inbox, &events);
        })?;
        started.recv().map_err(std::io::Error::other)?;
        Ok(demo)
    }

    /// Makes a sign fail, or repairs it. False if there is no such sign.
    pub async fn set_failed(&self, sign: DeviceId, failed: bool) -> Result<bool, Stopped> {
        self.on(move |world| {
            let known = world.devices().iter().any(|(device, _)| *device == sign);
            if known {
                world.set_dark(&sign, failed);
            }
            known
        })
        .await
    }

    async fn on<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut World) -> T + Send + 'static,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        let action: Action = Box::new(move |world| {
            let result = action(world);
            // Whoever asked may have given up.
            let _ = reply.send(result);
        });
        self.actions.send(action).map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }
}

/// Keeps the simulation at the time of the clock, until nobody can ask for anything any more.
fn run(
    mut world: World,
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
        world.run_for(now.since(last).min(BEHIND));
        last = now;
        if let Some(action) = action {
            action(&mut world);
        }
        // Nothing is kept, or a day would fill the memory.
        for entry in world.take_history() {
            if let Event::Alarm { node, alarm } = entry.event
                && node.as_str() == NODE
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
        let answer = self.on(move |world| world.act(&Endpoint::new(NODE), action));
        answer.await?.ok_or(Stopped)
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
