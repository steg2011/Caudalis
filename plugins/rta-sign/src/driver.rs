use std::collections::BTreeMap;
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use caudalis_host::Clock;
use caudalis_plugin_sdk::{Driver, Refused, Sign};
use caudalis_proto::field::OutputValue;
use caudalis_proto::{DeviceId, Uptime};

use crate::line::Line;
use crate::station::Station;

/// How often each controller is asked how its signs are.
const ASK_EVERY: Duration = Duration::from_millis(500);
/// How long an answer to that may take, and the storing of a face.
const ASK_WITHIN: Duration = Duration::from_millis(400);
/// How long a controller has to show a value. The contract of drivers leaves 200 ms.
const SHOW_WITHIN: Duration = Duration::from_millis(180);
const GIVE_UP: Duration = Duration::from_millis(200);

struct Request {
    device: DeviceId,
    value: OutputValue,
    until: Uptime,
    reply: Sender<Result<(), Refused>>,
}

/// The signs of one controller, as its thread last knew them.
type View = Arc<Mutex<Vec<Sign>>>;

/// Drives many controllers, each on a thread of its own, so that one that hangs holds up no other.
pub struct RtaSigns {
    stations: Vec<View>,
    signs: BTreeMap<DeviceId, Sender<Request>>,
    clock: Arc<dyn Clock>,
}

impl RtaSigns {
    /// Begins to talk to the controllers. It changes no display.
    pub fn start<L: Line + Send + 'static>(
        stations: Vec<Station<L>>,
        clock: Arc<dyn Clock>,
    ) -> io::Result<Self> {
        let mut driver = Self {
            stations: Vec::new(),
            signs: BTreeMap::new(),
            clock: clock.clone(),
        };
        for station in stations {
            let (requests, inbox) = channel();
            let signs = station.signs();
            let devices = signs.iter().map(|sign| sign.device.clone());
            driver
                .signs
                .extend(devices.map(|device| (device, requests.clone())));
            let view = View::new(Mutex::new(signs));
            driver.stations.push(view.clone());
            let clock = clock.clone();
            std::thread::Builder::new()
                .name("controller".to_owned())
                .spawn(move || run(station, &inbox, &view, &*clock))?;
        }
        Ok(driver)
    }
}

fn run<L: Line>(
    mut station: Station<L>,
    inbox: &Receiver<Request>,
    view: &View,
    clock: &dyn Clock,
) {
    let mut wait = Duration::ZERO;
    loop {
        let reply = match inbox.recv_timeout(wait) {
            Ok(request) => {
                // Whoever asked has given up if it waited behind others for too long.
                let late = clock.now().uptime >= request.until;
                let result = if late {
                    Err(Refused("the controller does not answer".to_owned()))
                } else {
                    station.show(&request.device, &request.value, request.until)
                };
                Some((request.reply, result))
            }
            Err(RecvTimeoutError::Timeout) => {
                let until = clock.now().uptime + ASK_WITHIN;
                let more = station.poll(until).is_ok() && station.prepare(until);
                wait = if more { Duration::ZERO } else { ASK_EVERY };
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        *view.lock().unwrap_or_else(PoisonError::into_inner) = station.signs();
        if let Some((reply, result)) = reply {
            // It may have given up.
            let _ = reply.send(result);
        }
    }
}

impl Driver for RtaSigns {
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
        to.send(request).map_err(|_| gone())?;
        answer.recv_timeout(GIVE_UP).map_err(|_| gone())?
    }

    fn signs(&mut self) -> Vec<Sign> {
        let views = self.stations.iter();
        views
            .flat_map(|view| view.lock().unwrap_or_else(PoisonError::into_inner).clone())
            .collect()
    }
}
