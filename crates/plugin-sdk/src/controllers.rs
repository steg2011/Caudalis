use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use caudalis_host::Clock;
use caudalis_proto::field::OutputValue;
use caudalis_proto::sign::SignLink;
use caudalis_proto::{DeviceId, Uptime};

use crate::{Driver, Refused, Sign};

/// How often each controller is asked how its signs are.
const ASK_EVERY: Duration = Duration::from_millis(500);
/// How long an answer to that may take, and the storing of a face.
const ASK_WITHIN: Duration = Duration::from_millis(400);
/// How long a controller has to show a value. The contract of drivers leaves 200 ms.
const SHOW_WITHIN: Duration = Duration::from_millis(180);
const GIVE_UP: Duration = Duration::from_millis(200);

/// What the thread of a controller is told.
enum Told {
    Show(Request),
    /// Whether anybody here looks after its signs (ADR 0022).
    Attend(bool),
}

struct Request {
    device: DeviceId,
    value: OutputValue,
    until: Uptime,
    reply: Sender<Result<(), Refused>>,
}

/// One controller and its signs. Every call waits for the line, but for no longer than until the time it is told.
pub trait Controller {
    /// Has a sign show a value, and returns once the controller says that it does.
    fn show(
        &mut self,
        device: &DeviceId,
        value: &OutputValue,
        until: Uptime,
    ) -> Result<(), Refused>;

    /// Asks the controller how its signs are.
    fn poll(&mut self, until: Uptime) -> Result<(), Refused>;

    /// Does a part of what makes the next change quick, such as storing a face. It changes no display. Returns
    /// whether there may be more to do.
    fn prepare(&mut self, until: Uptime) -> bool;

    /// Every sign, as the controller last said.
    fn signs(&self) -> Vec<Sign>;

    /// How it talks to each sign, and whether the controller answers (ADR 0024).
    fn links(&self) -> Vec<SignLink> {
        Vec::new()
    }

    /// Gives up the connection and forgets everything about the controller, because the driver of another
    /// field processor may talk to it from now on. A later call begins anew.
    fn leave(&mut self);
}

/// The signs of one controller and the way to them, as its thread last knew them.
type View = Arc<Mutex<(Vec<Sign>, Vec<SignLink>)>>;

/// Drives many controllers, each on a thread of its own, so that one that hangs holds up no other.
pub struct Controllers {
    views: Vec<View>,
    signs: BTreeMap<DeviceId, Sender<Told>>,
    clock: Arc<dyn Clock>,
}

impl Controllers {
    /// Begins to talk to the controllers. It changes no display.
    pub fn start<C: Controller + Send + 'static>(
        controllers: Vec<C>,
        clock: Arc<dyn Clock>,
    ) -> io::Result<Self> {
        let mut driver = Self {
            views: Vec::new(),
            signs: BTreeMap::new(),
            clock: clock.clone(),
        };
        for controller in controllers {
            let (requests, inbox) = channel();
            let signs = controller.signs();
            let devices = signs.iter().map(|sign| sign.device.clone());
            driver
                .signs
                .extend(devices.map(|device| (device, requests.clone())));
            let view = View::new(Mutex::new((signs, controller.links())));
            driver.views.push(view.clone());
            let clock = clock.clone();
            std::thread::Builder::new()
                .name("controller".to_owned())
                .spawn(move || run(controller, &inbox, &view, &*clock))?;
        }
        Ok(driver)
    }
}

fn run<C: Controller>(mut controller: C, inbox: &Receiver<Told>, view: &View, clock: &dyn Clock) {
    // By then the field processor has said which signs it looks after, if it does not look after all.
    let mut wait = ASK_EVERY;
    let mut attended = true;
    loop {
        let told = if attended {
            inbox.recv_timeout(wait)
        } else {
            inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let reply = match told {
            Ok(Told::Attend(now)) => {
                if attended && !now {
                    controller.leave();
                }
                (attended, wait) = (now, Duration::ZERO);
                None
            }
            Ok(Told::Show(request)) if !attended => {
                let nobody = "this field processor does not look after the sign";
                Some((request.reply, Err(Refused(nobody.to_owned()))))
            }
            Ok(Told::Show(request)) => {
                // Whoever asked has given up if it waited behind others for too long.
                let late = clock.now().uptime >= request.until;
                let result = if late {
                    Err(Refused("the controller does not answer".to_owned()))
                } else {
                    controller.show(&request.device, &request.value, request.until)
                };
                Some((request.reply, result))
            }
            Err(RecvTimeoutError::Timeout) => {
                let until = clock.now().uptime + ASK_WITHIN;
                let more = controller.poll(until).is_ok() && controller.prepare(until);
                wait = if more { Duration::ZERO } else { ASK_EVERY };
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let known = (controller.signs(), controller.links());
        *view.lock().unwrap_or_else(PoisonError::into_inner) = known;
        if let Some((reply, result)) = reply {
            // It may have given up.
            let _ = reply.send(result);
        }
    }
}

impl Driver for Controllers {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), Refused> {
        let to = self.signs.get(device);
        let to = to.ok_or_else(|| Refused("there is no such sign".to_owned()))?;
        let (reply, answer) = channel();
        let request = Request {
            device: device.clone(),
            value: value.clone(),
            until: self.clock.now().uptime + SHOW_WITHIN,
            reply,
        };
        let gone = || Refused("the controller does not answer in time".to_owned());
        to.send(Told::Show(request)).map_err(|_| gone())?;
        answer.recv_timeout(GIVE_UP).map_err(|_| gone())?
    }

    fn attend(&mut self, devices: &BTreeSet<DeviceId>) {
        // A controller with several signs is needed as long as one of them is.
        for view in &self.views {
            let (signs, _) = &*view.lock().unwrap_or_else(PoisonError::into_inner);
            let needed = signs.iter().any(|sign| devices.contains(&sign.device));
            if let Some(to) = signs.first().and_then(|sign| self.signs.get(&sign.device)) {
                // It is gone only if the driver is.
                let _ = to.send(Told::Attend(needed));
            }
        }
    }

    fn signs(&mut self) -> Vec<Sign> {
        let views = self.views.iter();
        views
            .flat_map(|view| {
                let known = view.lock().unwrap_or_else(PoisonError::into_inner);
                known.0.clone()
            })
            .collect()
    }

    fn links(&mut self) -> Vec<SignLink> {
        let views = self.views.iter();
        views
            .flat_map(|view| {
                let known = view.lock().unwrap_or_else(PoisonError::into_inner);
                known.1.clone()
            })
            .collect()
    }
}
