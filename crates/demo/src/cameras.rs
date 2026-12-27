//! The simulated camera server, and the integration that reads it (spec 045). They talk OPC UA over this machine's own network,
//! so any other OPC UA client can look at the cameras too.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use caudalis_camera_server::{CameraServer, NAMESPACE, Security as ServerSecurity};
use caudalis_cascade::{Cameras, read_config};
use caudalis_proto::demo::{Sight, SimulatedCamera, Traffic};
use caudalis_proto::plugin::Seen;
use tokio::sync::{mpsc, oneshot};
use tokio::time::MissedTickBehavior;

use crate::faults::NotDone;

const PLACES: &str = include_str!("../../../data/adelaide/cameras.csv");
/// The integration, as the nodes know it.
pub(crate) const PLUGIN: &str = "cascade";
const TELL_EVERY: Duration = Duration::from_secs(1);
const AGAIN_AFTER: Duration = Duration::from_millis(500);
/// What somebody can have a camera see, and what the server calls it.
const SIGHTS: [(&str, &str); 8] = [
    ("collision", "Collision"),
    ("stopped-vehicle", "StoppedVehicle"),
    ("wrong-way", "WrongWayDriver"),
    ("pedestrian", "Pedestrian"),
    ("fallen-object", "FallenObject"),
    ("fire", "Fire"),
    ("congestion", "Congestion"),
    ("slow-traffic", "SlowTraffic"),
];
const SERVER: &str = "server";
const LANES: usize = 8;

#[derive(Default)]
struct Camera {
    corridor: String,
    position_m: u32,
    off: bool,
    sees: BTreeMap<&'static str, BTreeSet<u32>>,
}

/// What somebody wants of the cameras.
pub(crate) enum Wish {
    /// Has a camera see something in these lanes, or be `off`. The camera `server` is the server itself.
    Set {
        camera: String,
        what: String,
        lanes: Vec<u32>,
        on: bool,
        done: oneshot::Sender<Result<(), NotDone>>,
    },
    /// Everything works and nobody sees anything.
    Repair(oneshot::Sender<()>),
    Show(oneshot::Sender<Traffic>),
}

struct Side {
    server: Option<CameraServer>,
    address: SocketAddr,
    off: bool,
    cameras: BTreeMap<String, Camera>,
}

fn places() -> BTreeMap<String, Camera> {
    let lines = PLACES.lines().skip(1);
    let cameras = lines.filter_map(|line| {
        let mut words = line.split(',');
        let (name, corridor) = (words.next()?, words.next()?);
        let camera = Camera {
            corridor: corridor.to_owned(),
            position_m: words.next()?.parse().ok()?,
            ..Camera::default()
        };
        Some((name.to_owned(), camera))
    });
    cameras.collect()
}

/// The configuration of the integration, as somebody would write it for this server.
fn configuration(address: SocketAddr, cameras: &BTreeMap<String, Camera>) -> String {
    let mut lines = vec![
        format!("server opc.tcp://{address}/"),
        "no-security".to_owned(),
        format!("namespace {NAMESPACE}"),
        "connected {camera}.Connected".to_owned(),
    ];
    lines.extend(SIGHTS.map(|(name, node)| format!("incident {name} {{camera}}.{node}")));
    lines.extend(
        cameras.iter().map(|(name, camera)| {
            format!("camera {name} {} {}", camera.corridor, camera.position_m)
        }),
    );
    lines.join("\n")
}

impl Side {
    /// Starts the server if it should run and does not.
    async fn serve(&mut self) {
        if self.off || self.server.is_some() {
            return;
        }
        let names: Vec<_> = self.cameras.keys().cloned().collect();
        // The port of the last one may not be free yet. Then this is tried again.
        let server = CameraServer::start(self.address, &names, &ServerSecurity::None).await;
        if let Ok(server) = server {
            self.server = Some(server);
            for name in names {
                self.apply(&name);
            }
        }
    }

    /// Has the server say what this camera sees.
    fn apply(&self, name: &str) {
        let Some((server, camera)) = self.server.as_ref().zip(self.cameras.get(name)) else {
            return;
        };
        // These cameras and nodes are there, because the server was started with them.
        let _ = server.set_connected(name, !camera.off);
        for (what, node) in SIGHTS {
            let lanes = camera.sees.get(what).map(|lanes| match lanes.is_empty() {
                true => vec![0],
                false => lanes
                    .iter()
                    .filter_map(|lane| i32::try_from(*lane).ok())
                    .collect(),
            });
            let _ = server.set_incident(name, node, &lanes.unwrap_or_default());
        }
    }

    fn set(&mut self, name: &str, what: &str, lanes: Vec<u32>, on: bool) -> Result<(), NotDone> {
        if name == SERVER && what == "off" {
            self.off = on;
            if on {
                self.server = None;
            }
            return Ok(());
        }
        let camera = self.cameras.get_mut(name).ok_or(NotDone::Unknown)?;
        if what == "off" {
            camera.off = on;
        } else {
            let sight = SIGHTS.iter().find(|(name, _)| *name == what);
            let (sight, _) = sight.ok_or(NotDone::Unknown)?;
            match on {
                true => {
                    _ = camera
                        .sees
                        .insert(sight, lanes.into_iter().take(LANES).collect())
                }
                false => _ = camera.sees.remove(sight),
            }
        }
        self.apply(name);
        Ok(())
    }

    fn repair(&mut self) {
        self.off = false;
        for camera in self.cameras.values_mut() {
            camera.off = false;
            camera.sees.clear();
        }
        for name in self.cameras.keys() {
            self.apply(name);
        }
    }

    fn show(&self) -> Traffic {
        let cameras = self.cameras.iter().map(|(name, camera)| SimulatedCamera {
            name: name.clone(),
            corridor: camera.corridor.clone(),
            position_m: camera.position_m,
            off: camera.off,
            sees: camera
                .sees
                .iter()
                .map(|(what, lanes)| Sight {
                    what: (*what).to_owned(),
                    lanes: lanes.iter().copied().collect(),
                })
                .collect(),
        });
        Traffic {
            cameras: cameras.collect(),
            loops: Vec::new(),
            camera_server_off: self.off,
            camera_server: format!("opc.tcp://{}/", self.address),
        }
    }

    fn grant(&mut self, wish: Wish) {
        // Whoever asked may have given up.
        match wish {
            Wish::Set {
                camera,
                what,
                lanes,
                on,
                done,
            } => _ = done.send(self.set(&camera, &what, lanes, on)),
            Wish::Repair(done) => {
                self.repair();
                _ = done.send(());
            }
            Wish::Show(shown) => _ = shown.send(self.show()),
        }
    }
}

/// Starts both. The integration is configured with the address that the server got.
async fn connect() -> std::io::Result<(Side, Cameras)> {
    let cameras = places();
    let names: Vec<_> = cameras.keys().cloned().collect();
    let any = SocketAddr::from(([127, 0, 0, 1], 0));
    let server = CameraServer::start(any, &names, &ServerSecurity::None).await;
    let server = server.map_err(std::io::Error::other)?;
    let config = read_config(&configuration(server.address(), &cameras));
    let watched = Cameras::new(config.map_err(std::io::Error::other)?);
    let side = Side {
        address: server.address(),
        server: Some(server),
        off: false,
        cameras,
    };
    Ok((side, watched))
}

/// Runs both on threads of their own, until nobody can wish for anything any more. `tell` gets what
/// the nodes are told, once a second.
pub(crate) fn start(
    mut wishes: mpsc::UnboundedReceiver<Wish>,
    mut tell: impl FnMut(Seen) + Send + 'static,
) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("cameras")
        .enable_all()
        .build()?;
    let (starts, started) = std::sync::mpsc::channel();
    let run = async move {
        let (mut side, watched) = match connect().await {
            Ok(both) => both,
            Err(error) => {
                // Whoever waits for it is still there.
                let _ = starts.send(Err(error));
                return;
            }
        };
        let _ = starts.send(Ok(()));
        let watching = watched.clone();
        tokio::spawn(async move { watching.watch().await });
        let mut second = tokio::time::interval(TELL_EVERY);
        second.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut again = tokio::time::interval(AGAIN_AFTER);
        again.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                wish = wishes.recv() => match wish {
                    Some(wish) => side.grant(wish),
                    None => return,
                },
                _ = second.tick() => tell(watched.seen()),
                _ = again.tick() => side.serve().await,
            }
        }
    };
    let thread = std::thread::Builder::new().name("cameras".to_owned());
    // The runtime ends there, too. That is not allowed where another one runs.
    thread.spawn(move || runtime.block_on(run))?;
    started.recv().map_err(std::io::Error::other)?
}
