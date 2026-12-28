use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use caudalis_host::{
    BadServer, BusUser, Clock, Incoming, Link, LinkConfig, NotAToken, Tls, check_server, random,
    subject, token,
};
use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{Attend, DriverStatus, Measured, Show, Shown};
use caudalis_proto::sign::{DriverSigns, SignLink};
use caudalis_proto::{DeviceId, Message, Uptime};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, warn};

use crate::{
    Answered, ControllerRejection, DriverLink, DriverStep, Loops, SignDriver, StationConfig,
};

/// How long the agent waits for its drivers when it starts (spec 007, A6).
const DRIVERS_WITHIN: Duration = Duration::from_secs(3);
const CAPACITY: usize = 256;

/// Which driver has which devices, and where they meet the agent.
#[derive(Clone, Debug, Default)]
pub struct DriversConfig {
    /// The bus server in this cabinet, as `host:port`.
    pub server: String,
    /// How to prove that this is the agent. `None` only in a lab.
    pub tls: Option<Tls>,
    /// The devices of each driver.
    pub drivers: BTreeMap<String, BTreeSet<DeviceId>>,
    /// Those that other field processors could drive too. Their drivers leave them alone until this one
    /// has the right to them (ADR 0022).
    pub shared: BTreeSet<DeviceId>,
    /// The detector stations that a driver reads (spec 045). Such a driver has no signs.
    pub stations: BTreeMap<DeviceId, StationConfig>,
}

impl DriversConfig {
    /// Every driver, with the signs and the stations that need it.
    pub fn needed(&self) -> BTreeMap<&str, Vec<&DeviceId>> {
        let mut needed: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for (driver, signs) in &self.drivers {
            needed.entry(driver).or_default().extend(signs);
        }
        for (id, station) in &self.stations {
            needed.entry(&station.driver).or_default().push(id);
        }
        needed
    }

    /// The drivers that read detectors.
    fn readers(&self) -> BTreeSet<&str> {
        let stations = self.stations.values();
        stations.map(|station| station.driver.as_str()).collect()
    }
}

/// Who may use the bus server of a cabinet, and for what (spec 010, A4). The agent is the user
/// `agent`.
pub fn cabinet_users(config: &DriversConfig) -> Vec<BusUser> {
    let mut agent = BusUser {
        name: "agent".into(),
        publish: Vec::new(),
        subscribe: Vec::new(),
    };
    let mut users = Vec::new();
    for (driver, devices) in &config.drivers {
        let shows = devices.iter().map(|device| subject::show(driver, device));
        let shown = devices.iter().map(|device| subject::shown(driver, device));
        agent.publish.extend(shows.clone());
        agent.publish.push(subject::attend(driver));
        agent.subscribe.push(subject::shown(driver, "*"));
        agent.subscribe.push(subject::driver_status(driver));
        agent.subscribe.push(subject::driver_signs(driver));
        users.push(BusUser {
            name: format!("driver-{driver}"),
            publish: shown
                .chain([
                    subject::driver_status(driver),
                    subject::driver_signs(driver),
                ])
                .collect(),
            subscribe: vec![subject::show(driver, "*"), subject::attend(driver)],
        });
    }
    for driver in config.readers() {
        agent.subscribe.push(subject::measured(driver));
        users.push(BusUser {
            name: format!("driver-{driver}"),
            publish: vec![subject::measured(driver)],
            subscribe: Vec::new(),
        });
    }
    users.insert(0, agent);
    users
}

/// The way to the drivers could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum DriversError {
    /// A name that cannot be used on the bus.
    #[error("identifier {0}")]
    Identifier(#[from] NotAToken),
    /// The address of the bus server is wrong.
    #[error(transparent)]
    Server(#[from] BadServer),
    /// Two drivers for one device.
    #[error("device {0} has two drivers")]
    Twice(DeviceId),
    /// No thread or no runtime.
    #[error("cannot start: {0}")]
    Start(#[from] io::Error),
}

/// One driver, and which of its devices the agent looks after.
struct Driven {
    link: DriverLink,
    /// `None` if all of them, for good.
    attended: Option<BTreeSet<DeviceId>>,
    /// What the driver said last of each.
    links: BTreeMap<DeviceId, SignLink>,
}

impl Driven {
    fn attend(&self) -> Option<Attend> {
        let devices = self.attended.as_ref()?.iter();
        Some(Attend {
            agent: self.link.agent(),
            device_ids: devices.map(|id| id.as_str().to_owned()).collect(),
        })
    }
}

type Links = Arc<Mutex<BTreeMap<String, Driven>>>;

fn lock(links: &Links) -> MutexGuard<'_, BTreeMap<String, Driven>> {
    links.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The signs of a cabinet behind driver processes. Has a thread for the bus, because the
/// agent waits for each answer.
pub struct RemoteSigns {
    clock: Arc<dyn Clock>,
    driver_of: BTreeMap<DeviceId, String>,
    links: Links,
    loops: Loops,
    link: Arc<Link>,
    answers: Receiver<Shown>,
    /// Ends the thread when dropped.
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// Tells which drivers run.
#[derive(Clone)]
pub struct Drivers(Links);

impl Drivers {
    /// Each driver, and whether it runs.
    pub fn up(&self, now: Uptime) -> Vec<(String, bool)> {
        let links = lock(&self.0);
        links
            .iter()
            .map(|(name, driven)| (name.clone(), driven.link.up(now)))
            .collect()
    }
}

impl RemoteSigns {
    /// For whoever wants to know about the drivers, once the agent has the signs.
    pub fn drivers(&self) -> Drivers {
        Drivers(self.links.clone())
    }

    /// What the drivers of detectors have measured, for the agent to read.
    pub fn loops(&self) -> Loops {
        self.loops.clone()
    }

    /// Connects, and waits a little for the drivers to be there.
    pub fn start(config: DriversConfig, clock: Arc<dyn Clock>) -> Result<Self, DriversError> {
        check_server(&config.server)?;
        let mut driver_of = BTreeMap::new();
        let mut links = BTreeMap::new();
        let mut subjects = Vec::new();
        let loops = Loops::new(&config.stations);
        for driver in config.readers() {
            subjects.push(subject::measured(token(driver)?));
        }
        for (driver, devices) in config.drivers {
            token(&driver)?;
            for device in &devices {
                token(device.as_str())?;
                if driver_of.insert(device.clone(), driver.clone()).is_some() {
                    return Err(DriversError::Twice(device.clone()));
                }
            }
            subjects.push(subject::shown(&driver, "*"));
            subjects.push(subject::driver_status(&driver));
            subjects.push(subject::driver_signs(&driver));
            let shares = devices.iter().any(|device| config.shared.contains(device));
            let own = devices.difference(&config.shared).cloned().collect();
            let driven = Driven {
                link: DriverLink::new(random(), devices),
                attended: shares.then_some(own),
                links: BTreeMap::new(),
            };
            links.insert(driver, driven);
        }
        let links = Arc::new(Mutex::new(links));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (inbox_sender, inbox) = mpsc::channel(CAPACITY);
        let bus = LinkConfig {
            id: 0,
            server: config.server,
            name: "field processor agent".into(),
            subjects,
            tls: config.tls,
        };
        let link = {
            let _context = runtime.enter();
            Arc::new(Link::open(bus, clock.clone(), inbox_sender))
        };
        let (answer_sender, answers) = sync_channel(1);
        let (all_up, up) = channel();
        let (stop, stopped) = oneshot::channel();
        let listener = Listener {
            clock: clock.clone(),
            links: links.clone(),
            loops: loops.clone(),
            link: link.clone(),
            answers: answer_sender,
            all_up: Some(all_up),
        };
        let thread = std::thread::Builder::new()
            .name("drivers".into())
            .spawn(move || runtime.block_on(listener.run(inbox, stopped)))?;
        if up.recv_timeout(DRIVERS_WITHIN).is_err() {
            warn!("some drivers are not running");
        }
        Ok(Self {
            clock,
            driver_of,
            links,
            loops,
            link,
            answers,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl SignDriver for RemoteSigns {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let unreachable = |reason: &str| ControllerRejection::Unreachable(reason.to_owned());
        let nobody = || unreachable("no driver has this device");
        let driver = self.driver_of.get(device).ok_or_else(nobody)?;
        let now = self.clock.now().uptime;
        let within = {
            let mut links = lock(&self.links);
            // One that came too late for the last request.
            while self.answers.try_recv().is_ok() {}
            let link = &mut links.get_mut(driver).ok_or_else(nobody)?.link;
            match link.show(now, device, value) {
                DriverStep::Shown => return Ok(()),
                DriverStep::Unreachable(reason) => return Err(unreachable(reason)),
                DriverStep::Ask(request, within) => {
                    // Sent while locked, so that a correction with a higher number cannot
                    // overtake it.
                    let subject = subject::show(driver, device);
                    self.link.send(subject, request.encode_to_vec());
                    within
                }
            }
        };
        // Not locked meanwhile, or no answer could be received. Only the one to this request
        // is passed on.
        let answer = self.answers.recv_timeout(within).ok();
        let mut links = lock(&self.links);
        let link = &mut links.get_mut(driver).ok_or_else(nobody)?.link;
        link.finish(value, answer.as_ref())
    }

    fn expect(&mut self, device: &DeviceId, value: &OutputValue) {
        let mut links = lock(&self.links);
        let driver = self.driver_of.get(device);
        if let Some(driven) = driver.and_then(|driver| links.get_mut(driver)) {
            driven.link.expect(device, value);
        }
    }

    fn healthy(&self, device: &DeviceId) -> bool {
        let now = self.clock.now().uptime;
        let links = lock(&self.links);
        let link = self.driver_of.get(device).and_then(|name| links.get(name));
        link.is_some_and(|driven| driven.link.healthy(now, device))
    }

    fn attend(&mut self, device: &DeviceId, held: bool) {
        let mut links = lock(&self.links);
        let Some((name, driven)) = self
            .driver_of
            .get(device)
            .and_then(|driver| Some((driver, links.get_mut(driver)?)))
        else {
            return;
        };
        if !held {
            driven.link.leave(device);
        }
        if let Some(attended) = &mut driven.attended {
            if held {
                attended.insert(device.clone());
            } else {
                attended.remove(device);
            }
        }
        // While locked, so that the driver hears of a device before it is asked to show something.
        if let Some(attend) = driven.attend() {
            self.link
                .send(subject::attend(name), attend.encode_to_vec());
        }
    }

    fn link(&self, device: &DeviceId) -> Option<SignLink> {
        let now = self.clock.now().uptime;
        let links = lock(&self.links);
        let name = self.driver_of.get(device)?;
        let driven = links.get(name)?;
        let mut link = driven.links.get(device)?.clone();
        // Without its driver there is no way to it.
        link.answers &= driven.link.up(now);
        Some(link)
    }

    fn ready(&self, device: &DeviceId) -> bool {
        let now = self.clock.now().uptime;
        let links = lock(&self.links);
        let driven = self.driver_of.get(device).and_then(|name| links.get(name));
        driven.is_some_and(|driven| driven.link.up(now))
    }
}

impl Drop for RemoteSigns {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Listener {
    clock: Arc<dyn Clock>,
    links: Links,
    loops: Loops,
    link: Arc<Link>,
    answers: SyncSender<Shown>,
    /// Told once every driver has been heard.
    all_up: Option<Sender<()>>,
}

impl Listener {
    async fn run(mut self, mut inbox: mpsc::Receiver<Incoming>, stopped: oneshot::Receiver<()>) {
        let listen = async {
            loop {
                self.tell_if_all_up();
                let Some(message) = inbox.recv().await else {
                    return;
                };
                self.on_message(message);
            }
        };
        tokio::select! {
            () = listen => {}
            _ = stopped => {}
        }
    }

    fn tell_if_all_up(&mut self) {
        let now = self.clock.now().uptime;
        if self.all_up.is_some() && lock(&self.links).values().all(|driven| driven.link.up(now)) {
            let _ = self.all_up.take().map(|all_up| all_up.send(()));
        }
    }

    fn on_message(&self, message: Incoming) {
        let subject = message.subject;
        let decoded = if let Some((driver, _)) = subject::driver_and_device(&subject) {
            Shown::decode(message.payload).map(|shown| self.on_answer(driver, shown))
        } else if let Some(driver) = subject::driver(&subject)
            && subject == subject::measured(driver)
        {
            let measured = Measured::decode(message.payload);
            measured.map(|measured| self.loops.on_measured(driver, &measured))
        } else if let Some(driver) = subject::driver(&subject)
            && subject == subject::driver_signs(driver)
        {
            DriverSigns::decode(message.payload).map(|signs| self.on_signs(driver, signs))
        } else {
            let driver = subject::driver(&subject).unwrap_or_default();
            DriverStatus::decode(message.payload).map(|status| self.on_status(driver, &status))
        };
        if let Err(error) = decoded {
            warn!(subject, %error, "undecodable message");
        }
    }

    fn on_answer(&self, driver: &str, answer: Shown) {
        let now = self.clock.now().uptime;
        let mut links = lock(&self.links);
        let Some(Driven { link, .. }) = links.get_mut(driver) else {
            return;
        };
        match link.on_answer(now, &answer) {
            // If there is no room, the agent has one already.
            Answered::Asked => drop(self.answers.try_send(answer)),
            Answered::Correction(next) => self.correct(driver, next),
            Answered::Nothing => debug!(driver, "an answer that nobody waits for"),
        }
    }

    fn on_signs(&self, driver: &str, signs: DriverSigns) {
        if let Some(driven) = lock(&self.links).get_mut(driver) {
            for mut link in signs.signs {
                driver.clone_into(&mut link.driver);
                driven.links.insert(DeviceId::new(&link.device_id), link);
            }
        }
    }

    fn on_status(&self, driver: &str, status: &DriverStatus) {
        let now = self.clock.now().uptime;
        let mut links = lock(&self.links);
        let Some(driven) = links.get_mut(driver) else {
            return;
        };
        // Again and again, because the driver may have started anew.
        if let Some(attend) = driven.attend() {
            self.link
                .send(subject::attend(driver), attend.encode_to_vec());
        }
        self.correct(driver, driven.link.on_status(now, status));
    }

    /// Call it while the links are locked, so that no request with a higher number overtakes.
    fn correct(&self, driver: &str, correction: Option<(DeviceId, Show)>) {
        if let Some((device, request)) = correction {
            self.link
                .send(subject::show(driver, &device), request.encode_to_vec());
        }
    }
}
