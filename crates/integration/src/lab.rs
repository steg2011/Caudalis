use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use caudalis_api::{self as api, Api, ApiConfig, Role, token_hash};
use caudalis_core::{HoldTimes, ReplicaConfig, SiteConfig};
use caudalis_fp_agent::host::{FieldConfig, FieldEvent, FieldHandle};
use caudalis_fp_agent::{AgentConfig, ControllerRejection, Detectors, Reading, SignDriver};
use caudalis_host::{BusUser, Tls, bus_users, subject};
use caudalis_lease::Scope;
use caudalis_node::{NodeAddress, NodeConfig, NodeEvent, NodeHandle};
use caudalis_proto::field::OutputValue;
use caudalis_proto::{DeviceId, FieldProcessorId};
use caudalis_sim::{LinkProfile, WorldConfig};
use etcd_client::{Certificate, Client, ConnectOptions, Identity, TlsOptions};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{broadcast, oneshot};

use crate::{CROWD, Docker, Event, Links, Pki, Record, pki};

pub const NODES: [&str; 4] = ["a1", "a2", "b1", "b2"];
pub const WITNESS: &str = "w";
/// The machines with an etcd member.
pub const ETCD: [&str; 5] = ["a1", "a2", "b1", "b2", WITNESS];

const ETCD_IMAGE: &str = "gcr.io/etcd-development/etcd:v3.6.7";
pub const NATS_IMAGE: &str = "nats:2.12.15-alpine";

/// Where this machine reaches servers, as every test runs on one.
const HERE: [&str; 2] = ["localhost", "127.0.0.1"];

/// The two nodes of a site.
pub fn site_of(node: &str) -> [&'static str; 2] {
    if node.starts_with('a') {
        ["a1", "a2"]
    } else {
        ["b1", "b2"]
    }
}

/// A new directory for the disks of one installation.
pub fn free_dir() -> PathBuf {
    let name = format!("caudalis-lab-{:x}", caudalis_host::random());
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir(&dir).unwrap();
    dir
}

/// The token of the operator that every node knows.
const TOKEN: &str = "kim's secret";

/// The integration that the nodes know.
pub const PLUGIN: &str = "single";

/// Signs that show whatever they are asked to.
#[derive(Clone)]
struct Signs(Record);

impl SignDriver for Signs {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        self.0.add(Event::Showed {
            device: device.clone(),
            value: value.clone(),
        });
        Ok(())
    }

    fn healthy(&self, _: &DeviceId) -> bool {
        true
    }
}

/// A program on a thread of its own, with its own runtime, so that it can be stopped at any
/// point as if killed.
struct Process {
    kill: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Process {
    fn spawn(name: &str, main: impl Future<Output = ()> + Send + 'static) -> Self {
        let (kill, killed) = oneshot::channel();
        let run = move || {
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async {
                tokio::select! {
                    () = main => {}
                    _ = killed => {}
                }
            });
            runtime.shutdown_background();
        };
        let thread = std::thread::Builder::new().name(name.to_owned());
        Self {
            kill: Some(kill),
            thread: Some(thread.spawn(run).unwrap()),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(kill) = self.kill.take() {
            let _ = kill.send(());
        }
        if let Some(thread) = self.thread.take() {
            let ended = thread.join();
            if !std::thread::panicking() {
                ended.expect("the program ran to its end");
            }
        }
    }
}

/// Detector stations that measure what a test sets. Until then, free traffic.
#[derive(Clone, Default)]
struct Stations(Arc<Mutex<BTreeMap<DeviceId, Reading>>>);

impl Detectors for Stations {
    fn read(&mut self, station: &DeviceId) -> Option<Reading> {
        let free = Reading {
            vehicles: 50,
            speed_kmh: 98,
            occupancy_permille: 80,
        };
        let set = self.0.lock().unwrap().get(station).copied();
        Some(set.unwrap_or(free))
    }
}

/// A running node.
pub struct NodeProcess {
    pub handle: NodeHandle,
    /// Where its operator API listens.
    pub api: SocketAddr,
    _process: Process,
}

struct FieldProcess {
    handle: Arc<FieldHandle<Signs>>,
    _process: Process,
}

/// The whole installation.
pub struct Lab {
    pub docker: Docker,
    pub links: Links,
    pub record: Record,
    /// Of this harness: the proxies and the operators.
    pub runtime: Runtime,
    dir: PathBuf,
    /// For the bus and the API, and for etcd.
    pub pki: Pki,
    pub etcd_pki: Pki,
    world: WorldConfig,
    /// How many field processors there are beside those of `world` (spec 018, A3).
    crowd: usize,
    /// Where each machine finds each etcd member and each bus server.
    etcd: BTreeMap<(String, &'static str), String>,
    bus: BTreeMap<(String, &'static str), String>,
    nodes: Arc<Mutex<BTreeMap<&'static str, NodeProcess>>>,
    fields: Mutex<BTreeMap<FieldProcessorId, FieldProcess>>,
    stations: Stations,
    /// Machines without power.
    off: Mutex<BTreeSet<&'static str>>,
    /// Whether a test has asked a bus server for more than it gives.
    pub greedy: AtomicBool,
    /// Containers of bus servers that were stopped.
    busless: Mutex<Vec<String>>,
}

impl Lab {
    /// Starts etcd and the bus, and prepares the rest.
    pub fn new() -> Self {
        Self::with_crowd(0)
    }

    /// The same, where the nodes and the bus know so many more field processors.
    pub fn with_crowd(crowd: usize) -> Self {
        let mut runtime = Builder::new_multi_thread();
        let runtime = runtime.worker_threads(2).enable_all().build().unwrap();
        let dir = free_dir();
        let mut lab = Self {
            pki: Pki::new(dir.join("pki"), &["a", "b"]),
            etcd_pki: Pki::new(dir.join("etcd-pki"), &["a", "b", WITNESS]),
            docker: Docker::new(),
            links: Links::default(),
            record: Record::default(),
            runtime,
            dir,
            world: WorldConfig::small(LinkProfile::steady(0)),
            crowd,
            etcd: BTreeMap::new(),
            bus: BTreeMap::new(),
            nodes: Arc::default(),
            fields: Mutex::default(),
            stations: Stations::default(),
            off: Mutex::default(),
            greedy: AtomicBool::new(false),
            busless: Mutex::default(),
        };
        // Short enough for a test. Longer than any interruption.
        lab.world.algorithm_timeout = Duration::from_secs(6);
        lab.world.claim_hold = Duration::from_secs(8);
        lab.start_etcd();
        for node in NODES {
            lab.pki.issue(&node[..1], &format!("node-{node}"), &[]);
            lab.pki.issue(&node[..1], &format!("bus-{node}"), &HERE);
            lab.pki.issue(&node[..1], &format!("api-{node}"), &HERE);
            lab.etcd_pki.issue(&node[..1], &format!("node-{node}"), &[]);
        }
        for field in lab.world.fields.keys() {
            lab.pki.issue("a", &format!("field-{field}"), &[]);
        }
        if crowd > 0 {
            lab.pki.issue("a", &format!("field-{CROWD}"), &[]);
        }
        lab.pki.issue("b", &format!("plugin-{PLUGIN}"), &[]);
        std::thread::scope(|scope| {
            for node in NODES {
                let lab = &lab;
                scope.spawn(move || lab.start_bus(node));
            }
        });
        let fields = lab.world.fields.keys().map(|field| field.as_str());
        let machines: Vec<_> = NODES.into_iter().chain(fields).map(str::to_owned).collect();
        for from in machines {
            for to in ETCD {
                let container = format!("etcd-{to}");
                let etcd = lab.links.proxy(&from, to, &container, 2_379);
                let url = format!("https://{}", lab.runtime.block_on(etcd));
                lab.etcd.insert((from.clone(), to), url);
            }
            for to in NODES {
                let container = format!("nats-{to}");
                let bus = lab.links.proxy(&from, to, &container, 4_222);
                let bus = lab.runtime.block_on(bus).to_string();
                lab.bus.insert((from.clone(), to), bus);
            }
        }
        lab
    }

    /// Puts signs on the network, where every field processor can drive them (ADR 0022). The times are short, but longer
    /// than the claim hold here. Call it before anything starts.
    pub fn share(&mut self, networked: impl Fn(&DeviceId) -> bool) {
        self.world = self.world.clone().on_the_network(networked);
        self.world.hold = HoldTimes {
            lasts: Duration::from_secs(10),
            margin: Duration::from_secs(2),
            home_after: Duration::from_secs(5),
        };
    }

    fn start_bus(&self, node: &str) {
        let (name, users) = (format!("bus-{node}"), bus_users(&self.bus_users(node)));
        let config = format!("{name}.conf");
        std::fs::write(self.pki.dir().join(&config), pki::bus_config(&name, &users)).unwrap();
        let volume = format!("{}:/pki:ro", self.pki.dir().display());
        let container = format!("nats-{node}");
        let args = ["--config", &format!("/pki/{config}")];
        self.docker
            .run_with(&container, &["--volume", &volume], NATS_IMAGE, &args);
        self.find(&container);
    }

    fn bus_users(&self, node: &str) -> Vec<BusUser> {
        let ids = NODES.map(|id| {
            let (site, bus) = (id[..1].into(), String::new());
            (id.into(), NodeAddress { site, bus })
        });
        let mut users = caudalis_node::bus_users(&NodeConfig {
            nodes: ids.into(),
            ..self.config_without_addresses(node)
        });
        if self.crowd > 0 {
            // All of the crowd come with one certificate, as 5,000 would take minutes to make.
            let said = [
                subject::hello,
                subject::ack,
                subject::report,
                subject::telemetry,
            ];
            users.push(BusUser {
                name: format!("field-{CROWD}"),
                publish: said.map(|subject| subject("*")).into(),
                subscribe: vec![subject::command("*"), subject::welcome("*")],
            });
        }
        users
    }

    /// What the bus servers refused to users that they know.
    pub fn refused_by_bus(&self) -> Vec<String> {
        let mut refused = Vec::new();
        for node in NODES {
            let log = self.docker.all_logs(&format!("nats-{node}"));
            let lines = log.lines().filter(|line| line.contains("Violation"));
            refused.extend(lines.map(str::to_owned));
        }
        refused
    }

    fn start_etcd(&self) {
        for member in ETCD {
            let also = [&HERE[..], &[self.docker.gateway.as_str()]].concat();
            self.etcd_pki
                .issue(&member[..1], &format!("etcd-{member}"), &also);
        }
        let volume = format!("{}:/pki:ro", self.etcd_pki.dir().display());
        let peers = ETCD.map(|member| {
            let container = format!("etcd-{member}");
            let gateway = &self.docker.gateway;
            let proxy = self
                .links
                .proxy_for_containers(gateway, member, &container, 2_380);
            (member, format!("https://{}", self.runtime.block_on(proxy)))
        });
        let cluster = peers
            .each_ref()
            .map(|(member, url)| format!("{member}={url}"));
        let cluster = cluster.join(",");
        std::thread::scope(|scope| {
            for (member, url) in &peers {
                let (cluster, volume) = (&cluster, &volume);
                scope.spawn(move || {
                    let certificate = format!("=/pki/etcd-{member}.pem");
                    let key = format!("=/pki/etcd-{member}.key");
                    let args = [
                        "etcd",
                        "--name",
                        member,
                        "--data-dir=/etcd-data",
                        "--listen-client-urls=https://0.0.0.0:2379",
                        "--advertise-client-urls=https://127.0.0.1:2379",
                        "--listen-peer-urls=https://0.0.0.0:2380",
                        "--initial-advertise-peer-urls",
                        url,
                        "--initial-cluster",
                        cluster,
                        "--heartbeat-interval=100",
                        "--election-timeout=500",
                        "--tls-min-version=TLS1.3",
                        "--client-cert-auth",
                        "--trusted-ca-file=/pki/ca.pem",
                        &format!("--cert-file{certificate}"),
                        &format!("--key-file{key}"),
                        "--peer-client-cert-auth",
                        "--peer-trusted-ca-file=/pki/ca.pem",
                        &format!("--peer-cert-file{certificate}"),
                        &format!("--peer-key-file{key}"),
                    ];
                    let container = format!("etcd-{member}");
                    let options = ["--volume", volume];
                    self.docker
                        .run_with(&container, &options, ETCD_IMAGE, &args);
                    self.find(&container);
                });
            }
        });
    }

    /// Notes where a container is now.
    fn find(&self, container: &str) {
        let address = self.docker.address(container);
        self.links.set_address(container, address);
    }

    /// Where a machine finds the bus server of a node.
    pub fn bus_seen_from(&self, machine: &str, node: &'static str) -> String {
        self.bus[&(machine.to_owned(), node)].clone()
    }

    /// Where the bus servers are, without a proxy.
    pub fn bus_servers(&self) -> BTreeMap<&'static str, String> {
        let at = |node| (node, self.docker.address(&format!("nats-{node}")));
        NODES.map(at).into()
    }

    /// The members as one machine sees them: its own, its neighbour's, the witness, then
    /// the other site's.
    pub fn etcd_seen_from(&self, node: &str) -> Vec<String> {
        let mut members = vec![node];
        members.extend(site_of(node).into_iter().filter(|n| *n != node));
        members.push(WITNESS);
        members.extend(NODES.into_iter().filter(|n| !site_of(node).contains(n)));
        let url = |to: &str| {
            let mut all = self.etcd.iter();
            let found = all.find(|((from, member), _)| from == node && *member == to);
            found.unwrap().1.clone()
        };
        members.into_iter().map(url).collect()
    }

    /// How a node proves to etcd who it is.
    pub fn etcd_tls(&self, node: &str) -> Option<Tls> {
        Some(self.etcd_pki.of(&format!("node-{node}")))
    }

    /// Talks to one member directly.
    pub async fn etcd_client(&self, member: &str) -> Client {
        let pem = self.etcd_pki.of("node-a1").read().unwrap();
        let tls = TlsOptions::new()
            // Asked at its own address, which is not in the certificate.
            .domain_name("localhost")
            .ca_certificate(Certificate::from_pem(&pem.authorities))
            .identity(Identity::from_pem(&pem.certificate, &pem.key));
        let address = self.docker.address(&format!("etcd-{member}"));
        let options = ConnectOptions::new().with_tls(tls);
        let url = format!("https://{address}:2379");
        Client::connect([url], Some(options)).await.unwrap()
    }

    /// Makes the member on this machine the leader of etcd. Waits until there is a quorum.
    pub fn lead_etcd_from(&self, machine: &str) {
        self.runtime.block_on(async {
            let mut wanted = self.etcd_client(machine).await;
            for _ in 0..100 {
                if let Ok(status) = wanted.status().await
                    && status.leader() != 0
                {
                    let id = status.header().unwrap().member_id();
                    if status.leader() == id {
                        return;
                    }
                    // Only the leader can hand over.
                    for member in ETCD {
                        let mut member = self.etcd_client(member).await;
                        if member.move_leader(id).await.is_ok() {
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("etcd has no leader: {}", self.docker.logs("etcd-a1"));
        });
    }

    fn node_config(&self, node: &'static str) -> NodeConfig {
        let nodes = NODES.map(|id| {
            let bus = self.bus[&(node.to_owned(), id)].clone();
            let site = id[..1].into();
            (id.into(), NodeAddress { site, bus })
        });
        NodeConfig {
            nodes: nodes.into(),
            etcd: self.etcd_seen_from(node),
            ..self.config_without_addresses(node)
        }
    }

    fn config_without_addresses(&self, node: &str) -> NodeConfig {
        let routes = self.world.fields.iter().flat_map(|(field, devices)| {
            let stations = self.world.stations.get(field).into_iter().flatten();
            let devices = devices.keys().chain(stations).cloned();
            devices.map(|device| (device, field.clone()))
        });
        let crowd = (0..self.crowd).flat_map(|number| {
            let devices = [crate::sign(number), crate::station(number)];
            devices.map(|device| (DeviceId::new(device), crate::field(number)))
        });
        NodeConfig {
            id: node.into(),
            nodes: BTreeMap::new(),
            etcd: Vec::new(),
            tls: Some(self.pki.of(&format!("node-{node}"))),
            etcd_tls: self.etcd_tls(node),
            scope: Scope("network".into()),
            road: self.world.road.clone(),
            routes: routes.chain(crowd).collect(),
            log: self.dir.join(format!("{node}.log")),
            site: SiteConfig {
                plan_timeout: self.world.plan_timeout,
                hold: self.world.hold,
                shadow_steps: self.world.shadow_steps,
                ..SiteConfig::default()
            },
            plugins: [PLUGIN.to_owned()].into(),
        }
    }

    /// Starts a node's own program. Its etcd member and bus server run already.
    pub fn start_node(&self, node: &'static str) {
        self.start_node_as(node, false);
    }

    /// The same, as a node of a lab or of a production network.
    pub fn start_node_as(&self, node: &'static str, lab: bool) {
        self.start_node_with(node, |site| site.lab = lab);
    }

    /// The same, with other settings, or as another release.
    pub fn start_node_with(&self, node: &'static str, change: impl FnOnce(&mut SiteConfig)) {
        let (mut config, record) = (self.node_config(node), self.record.clone());
        let tls = self.pki.of(&format!("api-{node}"));
        change(&mut config.site);
        let (ready, handle) = std::sync::mpsc::channel();
        let main = async move {
            let started = caudalis_node::start(config, record.clock.clone()).await;
            let (handle, runner) = started.unwrap();
            let mut operators = api::Operators::default();
            let operator = api::Operator {
                name: "kim".into(),
                role: Role::Supervisor,
            };
            operators.add(operator, token_hash(TOKEN));
            let api = ApiConfig {
                listen: ([127, 0, 0, 1], 0).into(),
                operators,
                tls: Some((tls.certificate, tls.key)),
                history: None,
                pages: None,
            };
            // It goes when this program goes.
            let api = Api::start(handle.clone(), api).unwrap();
            let mut events = handle.events().unwrap();
            ready.send((handle, api.address())).unwrap();
            let watch = async {
                loop {
                    let node = node.to_owned();
                    match events.recv().await {
                        Ok(NodeEvent::Authority { epoch, until }) => {
                            record.add(Event::Authority { node, epoch, until });
                        }
                        Ok(NodeEvent::Ended { epoch }) => record.add(Event::Ended { node, epoch }),
                        Ok(NodeEvent::Alarm(alarm)) => record.add(Event::Alarm { node, alarm }),
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(n)) => panic!("lost {n} events"),
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
            };
            tokio::join!(runner.run(), watch);
        };
        let process = Process::spawn(node, main);
        let (handle, api) = handle.recv().expect("the node starts");
        self.record.note(format!("{node} started"));
        let process = NodeProcess {
            handle,
            api,
            _process: process,
        };
        self.nodes.lock().unwrap().insert(node, process);
    }

    pub fn start_nodes(&self) {
        for node in NODES {
            self.start_node(node);
        }
    }

    /// Talks to the operator API of a node that runs.
    pub fn client(&self, node: &str) -> Option<api::Client> {
        let nodes = self.nodes.lock().unwrap();
        let address = nodes.get(node)?.api;
        let client = api::Client::new(address.to_string(), TOKEN);
        Some(client.trusting(self.pki.dir().join("ca.pem")))
    }

    /// The program only. Its etcd member and bus server run on.
    pub fn kill_program(&self, node: &'static str) {
        self.nodes.lock().unwrap().remove(node);
        self.record.note(format!("{node} killed"));
    }

    /// Everything on a machine goes at once, and nobody is told.
    pub fn power_off(&self, machine: &'static str) {
        let everybody: Vec<_> = self.machines();
        let everybody: Vec<_> = everybody.iter().map(String::as_str).collect();
        self.links.set_cut(&[machine], &everybody, true);
        self.record.note(format!("{machine} off"));
        self.off.lock().unwrap().insert(machine);
        self.nodes.lock().unwrap().remove(machine);
        for service in ["etcd", "nats"] {
            if service == "etcd" || machine != WITNESS {
                self.docker.kill(&format!("{service}-{machine}"));
            }
        }
    }

    /// Stops the bus server on a node. The rest of the machine runs on.
    pub fn stop_bus(&self, node: &str) {
        let container = format!("nats-{node}");
        self.docker.kill(&container);
        self.record.note(format!("{container} killed"));
        self.busless.lock().unwrap().push(container);
    }

    /// Mends every link, and starts every machine and program that does not run.
    pub fn mend(&self) {
        for container in std::mem::take(&mut *self.busless.lock().unwrap()) {
            self.docker.start(&container);
            self.find(&container);
        }
        let off = std::mem::take(&mut *self.off.lock().unwrap());
        for machine in off {
            for service in ["etcd", "nats"] {
                if service == "etcd" || machine != WITNESS {
                    let container = format!("{service}-{machine}");
                    self.docker.start(&container);
                    self.find(&container);
                }
            }
        }
        let everybody: Vec<_> = self.machines();
        let everybody: Vec<_> = everybody.iter().map(String::as_str).collect();
        self.links.set_cut(&everybody, &everybody, false);
        self.record.note("everything mended");
        for node in NODES {
            if self.node(node).is_none() {
                self.start_node(node);
            }
        }
    }

    /// Every machine, field processors included.
    pub fn machines(&self) -> Vec<String> {
        let fields = self.world.fields.keys().map(|f| f.as_str());
        ETCD.into_iter().chain(fields).map(str::to_owned).collect()
    }

    /// Every sign.
    pub fn sign_names(&self) -> Vec<String> {
        let signs = self.world.fields.values().flat_map(|signs| signs.keys());
        signs.map(|sign| sign.as_str().to_owned()).collect()
    }

    /// Every field processor.
    pub fn field_names(&self) -> Vec<String> {
        let fields = self.world.fields.keys();
        fields.map(|f| f.as_str().to_owned()).collect()
    }

    /// The devices of a field processor.
    pub fn devices_of(&self, field: &FieldProcessorId) -> Vec<DeviceId> {
        self.world.fields[field].keys().cloned().collect()
    }

    /// Stops the whole program of a node, its network connections included, as a
    /// hypervisor may.
    pub fn freeze(&self, node: &str, duration: Duration) {
        self.record.note(format!("{node} frozen for {duration:?}"));
        let handle = self.node(node).expect("it runs");
        self.runtime.spawn(async move {
            let _ = handle.ask(move |_, _| std::thread::sleep(duration)).await;
        });
    }

    pub fn node(&self, node: &str) -> Option<NodeHandle> {
        let nodes = self.nodes.lock().unwrap();
        nodes.get(node).map(|node| node.handle.clone())
    }

    pub fn start_fields(&self) {
        for field in self.world.fields.keys() {
            self.start_field(field);
        }
    }

    pub fn start_field(&self, field: &FieldProcessorId) {
        let servers = |site: &str| {
            let at = NODES.into_iter().filter(|node| node.starts_with(site));
            at.map(|node| self.bus[&(field.as_str().to_owned(), node)].clone())
                .collect()
        };
        let guests = self.world.guests.values().flatten();
        let shared: BTreeSet<_> = guests.cloned().collect();
        let all = self.world.fields.values().flatten();
        let mut devices = self.world.fields[field].clone();
        devices.extend(
            all.filter(|(id, _)| shared.contains(*id))
                .map(|(id, device)| (id.clone(), device.clone())),
        );
        let config = FieldConfig {
            agent: AgentConfig {
                id: field.clone(),
                devices,
                expiry_tolerance: Duration::ZERO,
                algorithm_timeout: self.world.algorithm_timeout,
                claim_hold: self.world.claim_hold,
                snapshot_every: Duration::from_secs(5),
                shared,
                most: caudalis_fp_agent::MOST_DEVICES,
            },
            stations: self.world.stations.get(field).cloned().unwrap_or_default(),
            sites: ["a", "b"].map(|site| (site.into(), servers(site))).into(),
            tls: Some(self.pki.of(&format!("field-{field}"))),
            state: self.dir.join(format!("{field}.state")),
            buffer: Duration::from_secs(3_600),
        };
        let (record, field) = (self.record.clone(), field.clone());
        let driver = Signs(record.clone());
        let stations = Box::new(self.stations.clone());
        let started =
            caudalis_fp_agent::host::start(config, driver, stations, record.clock.clone());
        let (handle, runner) = started.unwrap();
        let mut events = handle.events().unwrap();
        let name = field.clone();
        let watch = async move {
            loop {
                match events.recv().await {
                    Ok(FieldEvent::Decided(command, result)) => record.add(Event::Decided {
                        field: name.clone(),
                        command,
                        result,
                    }),
                    Ok(other) => record.note(format!("{name} {other:?}")),
                    Err(broadcast::error::RecvError::Lagged(n)) => panic!("lost {n} events"),
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        };
        let process = Process::spawn(field.as_str(), async {
            tokio::join!(runner.run(), watch);
        });
        let process = FieldProcess {
            handle: Arc::new(handle),
            _process: process,
        };
        self.fields.lock().unwrap().insert(field, process);
    }

    /// Sets what a detector station measures from now on.
    pub fn set_traffic(&self, station: &str, reading: Reading) {
        let mut stations = self.stations.0.lock().unwrap();
        stations.insert(station.into(), reading);
    }

    pub fn stop_field(&self, field: &FieldProcessorId) {
        self.fields.lock().unwrap().remove(field);
        self.record.note(format!("{field} stopped"));
    }

    /// What a device shows, as its agent sees it.
    pub fn output(&self, device: &DeviceId) -> Option<OutputValue> {
        self.driven_by(device)?.1
    }

    /// The field processor that drives a device, and what the device shows as far as its agent knows.
    pub fn driven_by(&self, device: &DeviceId) -> Option<(FieldProcessorId, Option<OutputValue>)> {
        let fields = self.fields.lock().unwrap();
        let handles = fields
            .iter()
            .map(|(id, field)| (id.clone(), field.handle.clone()));
        let handles: Vec<_> = handles.collect();
        drop(fields);
        handles.into_iter().find_map(|(field, handle)| {
            let device = device.clone();
            let ask = handle.ask(move |agent, _| {
                let holds = agent.holds(&device);
                holds.then(|| agent.output(device.as_str()).cloned())
            });
            Some((field, self.runtime.block_on(ask).ok()??))
        })
    }

    /// The node in control at this moment.
    pub fn holder(&self) -> Option<&'static str> {
        NODES.into_iter().find(|node| {
            let handle = self.node(node);
            handle.is_some_and(|handle| {
                let ask = handle.ask(|core, now| core.commander().authority(now.uptime).is_some());
                let ask = async { tokio::time::timeout(Duration::from_millis(500), ask).await };
                matches!(self.runtime.block_on(ask), Ok(Ok(true)))
            })
        })
    }

    /// Waits until something is so.
    pub fn wait_until(&self, what: &str, limit: Duration, so: impl Fn() -> bool) {
        let end = self.record.now() + limit;
        while !so() {
            if self.record.now() >= end {
                panic!("after {limit:?} still not: {what}\n{}", self.record.tail());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Operators at every node, each of whom tries to set one device again and again. The
    /// node in control obeys. They stop when the result is dropped.
    pub fn operate(&self, device: &str, every: Duration) -> Operators {
        let (stop, _) = broadcast::channel::<()>(1);
        for node in NODES {
            let device = DeviceId::new(device);
            let nodes = self.nodes.clone();
            let mut stopped = stop.subscribe();
            let commands = async move {
                let mut turn = 0;
                loop {
                    tokio::time::sleep(every).await;
                    turn = (turn + 1) % 2;
                    let value =
                        caudalis_proto::field::output_value::Value::SpeedKmh(60 + 20 * turn);
                    let device = device.clone();
                    let handle = nodes.lock().unwrap().get(node).map(|n| n.handle.clone());
                    let Some(handle) = handle else { continue };
                    let command = handle.act(move |core, now| {
                        let dispatch = core.command(now, &device, Some(value.into()));
                        ((), dispatch.into_iter().collect())
                    });
                    let _ = command.await;
                }
            };
            self.runtime.spawn(async move {
                tokio::select! {
                    () = commands => {}
                    _ = stopped.recv() => {}
                }
            });
        }
        Operators { _stop: stop }
    }

    /// Waits until every node knows what every device shows, for which each field processor
    /// must have a session with each site.
    pub fn wait_until_connected(&self) {
        let devices: Vec<_> = self.world.fields.values().flat_map(|d| d.keys()).collect();
        self.wait_until(
            "every node knows every device",
            Duration::from_secs(10),
            || {
                NODES.into_iter().all(|node| {
                    let Some(ask) = self.node(node) else {
                        return false;
                    };
                    let known = ask.ask(|core, _| core.live().devices().count());
                    self.runtime.block_on(known) == Ok(devices.len())
                })
            },
        );
    }

    /// Waits until every field processor has a session with both sites.
    pub fn wait_until_in_touch(&self) {
        self.wait_until("both sites are heard", Duration::from_secs(10), || {
            let handles: Vec<_> = {
                let fields = self.fields.lock().unwrap();
                fields.values().map(|field| field.handle.clone()).collect()
            };
            handles.iter().all(|handle| {
                let sites = handle.ask(|agent, _| agent.sites_connected());
                self.runtime.block_on(sites).is_ok_and(|sites| sites == 2)
            })
        });
    }

    /// Waits until every node is ready and has the same events and the same picture (AC8).
    pub fn wait_until_equal(&self) {
        let picture = |node| {
            let ask = self.node(node)?;
            let ask = ask.ask(|core, _| {
                let replica = core.replica();
                let hashes = core.projection().hashes();
                (replica.ready(), replica.extent().clone(), hashes)
            });
            self.runtime.block_on(ask).ok()
        };
        let limit = ReplicaConfig::new("x".into(), BTreeMap::new()).join_timeout * 2;
        self.wait_until("every node has the same log", limit, || {
            let pictures = NODES.map(picture);
            let first = pictures[0].as_ref();
            first.is_some_and(|first| first.0) && pictures.iter().all(|p| p.as_ref() == first)
        });
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Default for Lab {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.nodes.lock().unwrap().clear();
        self.fields.lock().unwrap().clear();
        // Every program may do all that it does.
        if !std::thread::panicking() && !self.greedy.load(Ordering::Relaxed) {
            assert_eq!(self.refused_by_bus(), Vec::<String>::new());
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Operators {
    _stop: broadcast::Sender<()>,
}
