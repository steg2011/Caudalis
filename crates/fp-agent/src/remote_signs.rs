use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use caudalis_host::{
    BadServer, Clock, Incoming, Link, LinkConfig, NotAToken, check_server, random, subject, token,
};
use caudalis_proto::field::OutputValue;
use caudalis_proto::plugin::{DriverStatus, Show, Shown};
use caudalis_proto::{DeviceId, Message};
use tokio::sync::{mpsc, oneshot};
use tracing::warn;

use crate::{ControllerRejection, DriverLink, DriverStep, SignDriver};

/// How long the agent waits for a driver (spec 007, A3).
const ANSWER_WITHIN: Duration = Duration::from_millis(300);
/// How long the agent waits for its drivers when it starts (spec 007, A6).
const DRIVERS_WITHIN: Duration = Duration::from_secs(3);
const CAPACITY: usize = 256;

/// Which driver has which devices, and where they meet the agent.
#[derive(Clone, Debug, Default)]
pub struct DriversConfig {
    /// The bus server in this cabinet, as `host:port`.
    pub server: String,
    /// The devices of each driver.
    pub drivers: BTreeMap<String, BTreeSet<DeviceId>>,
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

type Links = Arc<Mutex<BTreeMap<String, DriverLink>>>;

fn lock(links: &Links) -> MutexGuard<'_, BTreeMap<String, DriverLink>> {
    links.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The signs of a cabinet behind driver processes. Has a thread for the bus, because the
/// agent waits for each answer.
pub struct RemoteSigns {
    clock: Arc<dyn Clock>,
    driver_of: BTreeMap<DeviceId, String>,
    links: Links,
    link: Arc<Link>,
    answers: Receiver<Shown>,
    /// Ends the thread when dropped.
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl RemoteSigns {
    /// Connects, and waits a little for the drivers to be there.
    pub fn start(config: DriversConfig, clock: Arc<dyn Clock>) -> Result<Self, DriversError> {
        check_server(&config.server)?;
        let agent = random();
        let mut driver_of = BTreeMap::new();
        let mut links = BTreeMap::new();
        let mut subjects = Vec::new();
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
            links.insert(driver, DriverLink::new(agent, devices));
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
        };
        let link = {
            let _context = runtime.enter();
            Arc::new(Link::open(bus, clock.clone(), inbox_sender))
        };
        let (answer_sender, answers) = channel();
        let (all_up, up) = channel();
        let (stop, stopped) = oneshot::channel();
        let listener = Listener {
            clock: clock.clone(),
            links: links.clone(),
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
            link,
            answers,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    fn ask(&self, driver: &str, device: &DeviceId, request: &Show) -> Option<Shown> {
        // What is left from requests that were given up.
        while self.answers.try_recv().is_ok() {}
        self.link
            .send(subject::show(driver, device), request.encode_to_vec());
        let end = self.clock.now().uptime + ANSWER_WITHIN;
        loop {
            let left = end.since(self.clock.now().uptime);
            match self.answers.recv_timeout(left) {
                Ok(answer) if DriverLink::matches(request, &answer) => return Some(answer),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

impl SignDriver for RemoteSigns {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        let refused = |reason: &str| ControllerRejection(reason.to_owned());
        let Some(driver) = self.driver_of.get(device) else {
            return Err(refused("no driver has this device"));
        };
        let now = self.clock.now().uptime;
        let step = lock(&self.links)
            .get_mut(driver)
            .map(|link| link.show(now, device, value));
        let request = match step {
            Some(DriverStep::Shown) => return Ok(()),
            Some(DriverStep::Ask(request)) => request,
            Some(DriverStep::Refuse(reason)) => return Err(refused(reason)),
            None => return Err(refused("no driver has this device")),
        };
        // Not locked meanwhile, or no answer could be received.
        let answer = self.ask(driver, device, &request);
        let mut links = lock(&self.links);
        let link = links.get_mut(driver);
        link.map_or(Ok(()), |link| link.answered(device, value, answer.as_ref()))
            .map_err(ControllerRejection)
    }

    fn healthy(&self, device: &DeviceId) -> bool {
        let now = self.clock.now().uptime;
        let links = lock(&self.links);
        let link = self.driver_of.get(device).and_then(|name| links.get(name));
        link.is_some_and(|link| link.healthy(now, device))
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
    link: Arc<Link>,
    answers: Sender<Shown>,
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
        if self.all_up.is_some() && lock(&self.links).values().all(|link| link.up(now)) {
            let _ = self.all_up.take().map(|all_up| all_up.send(()));
        }
    }

    fn on_message(&self, message: Incoming) {
        let subject = message.subject;
        let decoded = if subject::driver_and_device(&subject).is_some() {
            Shown::decode(message.payload).map(|shown| drop(self.answers.send(shown)))
        } else {
            let driver = subject::driver(&subject).unwrap_or_default();
            DriverStatus::decode(message.payload).map(|status| self.on_status(driver, &status))
        };
        if let Err(error) = decoded {
            warn!(subject, %error, "undecodable message");
        }
    }

    fn on_status(&self, driver: &str, status: &DriverStatus) {
        let now = self.clock.now().uptime;
        let mut links = lock(&self.links);
        let Some(link) = links.get_mut(driver) else {
            return;
        };
        for (device, request) in link.on_status(now, status) {
            // Sent while locked, so that a request with a higher number cannot overtake it.
            self.link
                .send(subject::show(driver, &device), request.encode_to_vec());
        }
    }
}
