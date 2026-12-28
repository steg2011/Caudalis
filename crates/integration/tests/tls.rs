//! Spec 010 on real servers: who is let in, and what each may do. That everybody may do what
//! they need is tested by every other scenario, as the lab fails if a server refuses something.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_nats::connection::State;
use async_nats::{ConnectOptions, Event, HeaderMap};
use caudalis_etcd::{EtcdStore, Installation};
use caudalis_fp_agent::{DriversConfig, StationConfig, cabinet_users};
use caudalis_host::{Link, LinkConfig, Tls, bus_users, client_trusting, subject};
use caudalis_integration::{Docker, Lab, NATS_IMAGE, PLUGIN, Pki, bus_config, free_dir};
use caudalis_lease::{Scope, StoreOp, StoreRequest};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

const SHORT: Duration = Duration::from_millis(500);

/// A connection to a bus server that notes what the server refuses.
struct User {
    client: async_nats::Client,
    refused: Arc<Mutex<BTreeSet<String>>>,
}

impl User {
    async fn connect(server: &str, tls: ClientConfig) -> Result<Self, String> {
        let refused = Arc::new(Mutex::new(BTreeSet::new()));
        let notes = refused.clone();
        let options = ConnectOptions::new()
            .require_tls(true)
            .tls_client_config(tls)
            .connection_timeout(Duration::from_secs(2))
            .event_callback(move |event| {
                if let Event::ServerError(error) = event {
                    // Permissions Violation for Publish to "field.fp1.ack"
                    let error = error.to_string();
                    if let Some(subject) = error.split('"').nth(1) {
                        notes.lock().unwrap().insert(subject.to_owned());
                    }
                }
                std::future::ready(())
            });
        let client = options.connect(server).await;
        let client = client.map_err(|error| error.to_string())?;
        Ok(Self { client, refused })
    }

    async fn known(server: &str, tls: &Tls) -> Self {
        Self::connect(server, tls.client().unwrap()).await.unwrap()
    }

    /// Those of the subjects that the user may send to.
    async fn may_publish(&self, subjects: &[&str]) -> BTreeSet<String> {
        for subject in subjects {
            let sent = self.client.publish((*subject).to_owned(), "x".into());
            sent.await.unwrap();
        }
        self.allowed(subjects).await
    }

    /// Those of the subjects that the user may listen to.
    async fn may_subscribe(&self, subjects: &[&str]) -> BTreeSet<String> {
        let mut all = Vec::new();
        for subject in subjects {
            all.push(self.client.subscribe((*subject).to_owned()).await.unwrap());
        }
        self.allowed(subjects).await
    }

    async fn allowed(&self, subjects: &[&str]) -> BTreeSet<String> {
        self.client.flush().await.unwrap();
        tokio::time::sleep(SHORT).await;
        let refused = std::mem::take(&mut *self.refused.lock().unwrap());
        let subjects = subjects.iter().map(|s| (*s).to_owned());
        subjects.filter(|s| !refused.contains(s)).collect()
    }
}

fn these<'a>(subjects: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    subjects.into_iter().map(str::to_owned).collect()
}

const FROM_FIELD: [&str; 6] = [
    "field.fp1.signs",
    "field.fp1.hold",
    "field.fp1.hello",
    "field.fp1.ack",
    "field.fp1.report",
    "field.fp1.telemetry",
];

/// Everything on the bus of a node that somebody might want.
const EVERYTHING: [&str; 46] = [
    "field.fp1.signs",
    "field.fp2.signs",
    "node.a1.signs",
    "field.fp1.hold",
    "field.fp1.held",
    "field.fp2.hold",
    "node.a1.hold",
    "node.a1.held.a1",
    "node.a1.held.b1",
    "field.fp1.hello",
    "field.fp1.ack",
    "field.fp1.report",
    "field.fp1.telemetry",
    "field.fp1.command",
    "field.fp1.welcome",
    "field.fp2.hello",
    "field.fp2.ack",
    "field.fp2.report",
    "field.fp2.telemetry",
    "field.fp2.command",
    "field.fp2.welcome",
    "node.a1.command.a1",
    "node.a1.command.a2",
    "node.a1.command.b1",
    "node.a1.ack",
    "node.a1.report",
    "node.a1.telemetry",
    "node.a1.peer",
    "node.a1.alarms",
    "node.a2.peer",
    "node.a1.order.a1",
    "node.a1.order.b1",
    "node.a1.machine",
    "node.a1.answer",
    "manager.fp1.report",
    "manager.fp1.answer",
    "manager.fp1.order",
    "manager.fp2.report",
    "plugin.single.lease",
    "plugin.single.answer",
    "plugin.single.seen",
    "plugin.other.lease",
    "plugin.other.answer",
    "plugin.other.seen",
    "$SYS.REQ.SERVER.PING",
    "anything",
];

const WILD: [&str; 5] = [
    ">",
    "field.>",
    "field.*.command",
    "plugin.*.answer",
    "node.>",
];

fn roots(file: &Path) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(file).unwrap() {
        roots.add(certificate.unwrap()).unwrap();
    }
    roots
}

/// AC1, and AC3 for integrations.
#[test]
fn inv_05_21_each_user_of_the_bus_has_its_own_rights() {
    let lab = Lab::new();
    lab.greedy.store(true, Ordering::Relaxed);
    let pki = &lab.pki;
    let server = lab.bus_seen_from("a1", "a1");
    lab.runtime.block_on(async {
        // Not let in at all.
        let ca = pki.of("node-a1").authorities;
        let others = Pki::new(free_dir().join("other"), &["a"]);
        let mut other = others.issue("a", "node-a1", &[]);
        other.authorities = ca.clone();
        // Any name in the certificate will do, so this one would be known.
        let spare = pki.issue("a", "spare", &["field-fp1"]);
        let spare = User::known(&server, &spare).await;
        assert_eq!(spare.may_publish(&EVERYTHING).await, these(FROM_FIELD));
        let expired = pki.issue_expired("a", "expired", &["field-fp1"]);
        #[allow(deprecated)] // As in `caudalis_host`.
        let provider = rustls::crypto::ring::default_provider();
        let old = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap();
        let known = pki.of("field-fp1");
        let old = old
            .with_root_certificates(roots(&ca))
            .with_client_auth_cert(
                CertificateDer::pem_file_iter(&known.certificate)
                    .unwrap()
                    .map(Result::unwrap)
                    .collect(),
                PrivateKeyDer::from_pem_file(&known.key).unwrap(),
            );
        let strangers = [
            ("TLS 1.2", old.unwrap()),
            ("no certificate", client_trusting(&ca).unwrap()),
            ("another authority", other.client().unwrap()),
            ("expired", expired.client().unwrap()),
            (
                "unknown user",
                pki.issue("a", "field-fp9", &[]).client().unwrap(),
            ),
            ("a server", pki.of("bus-a1").client().unwrap()),
        ];
        for (who, tls) in strangers {
            let connected = User::connect(&server, tls).await;
            assert!(connected.is_err(), "{who}");
        }
        let _ = std::fs::remove_dir_all(others.dir());

        let all: Vec<_> = EVERYTHING.into_iter().chain(WILD).collect();
        let field = User::known(&server, &pki.of("field-fp1")).await;
        assert_eq!(field.may_publish(&EVERYTHING).await, these(FROM_FIELD));
        // A server before 2.12.6 sends a trace wherever this says.
        let mut headers = HeaderMap::new();
        headers.insert("Nats-Trace-Dest", "node.a1.command.a1");
        let traced = "field.fp1.hello".to_owned();
        let sent = field
            .client
            .publish_with_headers(traced, headers, "x".into());
        sent.await.unwrap();
        assert_eq!(field.allowed(&["node.a1.command.a1"]).await, these([]));
        assert_eq!(
            field.may_subscribe(&all).await,
            these(["field.fp1.held", "field.fp1.command", "field.fp1.welcome"])
        );

        // Spec 041, AC5: the manager cannot speak for a sign, and gives no order.
        let manager = pki.issue("a", "manager-fp1", &[]);
        let manager = User::known(&server, &manager).await;
        assert_eq!(
            manager.may_publish(&EVERYTHING).await,
            these(["manager.fp1.report", "manager.fp1.answer"])
        );
        assert_eq!(
            manager.may_subscribe(&all).await,
            these(["manager.fp1.order"])
        );

        let plugin = User::known(&server, &pki.of(&format!("plugin-{PLUGIN}"))).await;
        assert_eq!(
            plugin.may_publish(&EVERYTHING).await,
            these(["plugin.single.lease", "plugin.single.seen"])
        );
        assert_eq!(
            plugin.may_subscribe(&all).await,
            these(["plugin.single.answer"])
        );

        // Another node reaches this one here, and no field processor.
        let node = User::known(&server, &pki.of("node-b1")).await;
        assert_eq!(
            node.may_publish(&EVERYTHING).await,
            these([
                "node.a1.hold",
                "node.a1.signs",
                "node.a1.held.b1",
                "node.a1.command.b1",
                "node.a1.ack",
                "node.a1.report",
                "node.a1.telemetry",
                "node.a1.peer",
                "node.a1.alarms",
                "node.a1.order.b1",
                "node.a1.machine",
                "node.a1.answer",
            ])
        );
        assert_eq!(node.may_subscribe(&all).await, these([]));
    });
}

/// A5: a field processor that is taken out of the configuration loses its rights, and even its
/// connection, when the bus reads its files again. Others stay connected.
#[test]
fn inv_05_a_user_who_is_taken_out_is_out() {
    let lab = Lab::new();
    let server = lab.bus_seen_from("a1", "a1");
    lab.runtime.block_on(async {
        let one = User::known(&server, &lab.pki.of("field-fp1")).await;
        let two = User::known(&server, &lab.pki.of("field-fp2")).await;
        let connects = |user: &User| user.client.statistics().connects.load(Ordering::Relaxed);
        let file = lab.pki.dir().join("bus-a1.conf");
        let config = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, config.replace("field-fp1", "field-gone")).unwrap();
        lab.docker.hang_up("nats-a1");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(two.client.connection_state(), State::Connected);
        assert_eq!(connects(&two), 1);
        assert_ne!(one.client.connection_state(), State::Connected);
        let again = lab.pki.of("field-fp1").client().unwrap();
        assert!(User::connect(&server, again).await.is_err());
    });
}

/// A server without users would let everybody in. An empty file of users is what is left of one
/// that somebody tried to replace.
#[test]
fn a_bus_without_users_does_not_start() {
    let dir = free_dir();
    let pki = Pki::new(dir.join("pki"), &["a"]);
    let bus = pki.issue("a", "bus", &["127.0.0.1"]);
    let tls = dir.join("tls");
    std::fs::create_dir_all(&tls).unwrap();
    for (from, to) in [
        (&bus.authorities, "ca.pem"),
        (&bus.certificate, "certificate.pem"),
        (&bus.key, "key.pem"),
    ] {
        std::fs::copy(from, tls.join(to)).unwrap();
    }
    let config = concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/config");
    let accepts = |file: &str| {
        let volumes = [
            format!("{config}/{file}:/etc/nats/nats.conf:ro"),
            format!("{}:/tls:ro", tls.display()),
        ];
        let output = Command::new("docker")
            .args([
                "run",
                "--rm",
                "--volume",
                &volumes[0],
                "--volume",
                &volumes[1],
            ])
            .args([NATS_IMAGE, "-t", "--config", "/etc/nats/nats.conf"])
            .output();
        output.unwrap().status.success()
    };
    let users = cabinet_users(&DriversConfig {
        drivers: [("one".into(), ["s1".into()].into())].into(),
        ..DriversConfig::default()
    });
    for file in ["nats.conf", "cabinet-nats.conf"] {
        std::fs::write(tls.join("users.conf"), bus_users(&users)).unwrap();
        assert!(accepts(file), "{file}");
        std::fs::write(tls.join("users.conf"), "").unwrap();
        assert!(!accepts(file), "{file}");
        std::fs::remove_file(tls.join("users.conf")).unwrap();
        assert!(!accepts(file), "{file}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// AC2, and spec 045, AC11.
#[test]
fn a_driver_has_only_its_own_signs() {
    let station = StationConfig {
        driver: "loops".into(),
        lanes: 2,
    };
    let docker = Docker::new();
    let dir = free_dir();
    let pki = Pki::new(dir.join("pki"), &["cabinet"]);
    let users = cabinet_users(&DriversConfig {
        drivers: [
            ("one".into(), ["s1".into()].into()),
            ("two".into(), ["s2".into()].into()),
        ]
        .into(),
        stations: [("det1".into(), station)].into(),
        ..DriversConfig::default()
    });
    std::fs::write(
        pki.dir().join("nats.conf"),
        bus_config("bus", &bus_users(&users)),
    )
    .unwrap();
    let agent = pki.issue("cabinet", "agent", &[]);
    let driver = pki.issue("cabinet", "driver-one", &[]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // The address is known only once it runs.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = port.local_addr().unwrap();
    drop(port);
    pki.issue("cabinet", "bus", &["127.0.0.1"]);
    let volume = format!("{}:/pki:ro", pki.dir().display());
    let publish = format!("{server}:4222");
    let options = ["--volume", &volume, "--publish", &publish];
    docker.run_with(
        "nats",
        &options,
        NATS_IMAGE,
        &["--config", "/pki/nats.conf"],
    );
    let said = || docker.all_logs("nats").contains("Server is ready");
    for _ in 0..100 {
        if said() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(said());
    let everything = [
        "driver.one.s1.show",
        "driver.one.s1.shown",
        "driver.one.s2.shown",
        "driver.one.status",
        "driver.two.s1.shown",
        "driver.two.s2.show",
        "driver.two.s2.shown",
        "driver.two.status",
        "driver.two.measured",
        "driver.loops.s1.shown",
        "driver.loops.measured",
    ];
    let server = server.to_string();
    let others = Pki::new(dir.join("other"), &["cabinet"]);
    let mut other = others.issue("cabinet", "agent", &[]);
    other.authorities = agent.authorities.clone();
    let stranger = pki.issue("cabinet", "driver-three", &[]);
    runtime.block_on(async {
        for (who, tls) in [
            (
                "no certificate",
                client_trusting(&agent.authorities).unwrap(),
            ),
            ("another cabinet", other.client().unwrap()),
            ("unknown driver", stranger.client().unwrap()),
        ] {
            let connected = User::connect(&server, tls).await;
            assert!(connected.is_err(), "{who}");
        }
        let driver = User::known(&server, &driver).await;
        assert_eq!(
            driver.may_publish(&everything).await,
            these(["driver.one.s1.shown", "driver.one.status"])
        );
        let wild = ["driver.one.*.show", "driver.*.*.show", "driver.>", ">"];
        let all = [&everything[..], &wild].concat();
        assert_eq!(
            driver.may_subscribe(&all).await,
            these(["driver.one.s1.show", "driver.one.*.show"])
        );
        let loops = pki.issue("cabinet", "driver-loops", &[]);
        let loops = User::known(&server, &loops).await;
        assert_eq!(
            loops.may_publish(&everything).await,
            these(["driver.loops.measured"])
        );
        assert_eq!(loops.may_subscribe(&everything).await, these([]));
        let agent = User::known(&server, &agent).await;
        assert_eq!(
            agent.may_publish(&everything).await,
            these(["driver.one.s1.show", "driver.two.s2.show"])
        );
        let wild = ["driver.*.*.shown", "driver.*.status", ">"];
        let all = [&everything[..], &wild].concat();
        // All that its drivers say. What a driver may say has been tested above.
        assert_eq!(
            agent.may_subscribe(&all).await,
            these([
                "driver.loops.measured",
                "driver.one.s1.shown",
                "driver.one.s2.shown",
                "driver.one.status",
                "driver.two.s1.shown",
                "driver.two.s2.shown",
                "driver.two.status",
            ])
        );
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// AC3, and AC6 for etcd.
#[test]
fn inv_01_etcd_answers_only_whom_it_trusts() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    let request = StoreRequest {
        id: 1,
        endpoint: 0,
        scope: Scope("network".into()),
        op: StoreOp::Read,
    };
    let members = lab.etcd_seen_from("a1");
    lab.runtime.block_on(async {
        let store = async |members: &[String], tls| {
            let installation = Installation {
                lab: false,
                network: "network".into(),
            };
            let store = EtcdStore::new(members, installation, tls);
            store.await.unwrap()
        };
        let known = store(&members, lab.etcd_tls("a1")).await;
        assert!(known.ask(&request).await.is_some());
        let address = members[0].trim_start_matches("https://");
        let tls = lab.etcd_tls("a1").unwrap();
        assert!(greets(address, &tls, "-tls1_3").await);
        assert!(!greets(address, &tls, "-tls1_2").await);

        let plain: Vec<_> = members.iter().map(|m| m.replace("https", "http")).collect();
        assert!(store(&plain, None).await.ask(&request).await.is_none());
        // A field processor or an integration has a certificate too, but not of this authority.
        let mut wrong = lab.pki.of("field-fp1");
        let right = lab.etcd_tls("a1").unwrap();
        wrong.authorities.clone_from(&right.authorities);
        let theirs = Tls {
            authorities: lab.pki.dir().join("mixed-ca"),
            certificate: lab.pki.dir().join("mixed.pem"),
            key: lab.pki.dir().join("mixed.key"),
        };
        copy(&wrong, &theirs);
        let store = store(&members, Some(theirs.clone())).await;
        assert!(store.ask(&request).await.is_none());

        // The files are replaced while the program runs.
        copy(&right, &theirs);
        assert!(store.ask(&request).await.is_none());
        assert!(store.ask(&request).await.is_some());
    });
}

fn copy(from: &Tls, to: &Tls) {
    std::fs::copy(&from.authorities, &to.authorities).unwrap();
    std::fs::copy(&from.certificate, &to.certificate).unwrap();
    std::fs::copy(&from.key, &to.key).unwrap();
}

/// AC6 for the bus: a link that is refused gets in once the right certificate is there.
#[test]
fn a_link_uses_a_certificate_that_was_replaced() {
    let lab = Lab::new();
    let dir = lab.pki.dir();
    let tls = Tls {
        authorities: dir.join("late-ca.pem"),
        certificate: dir.join("late.pem"),
        key: dir.join("late.key"),
    };
    lab.runtime.block_on(async {
        let (sender, mut inbox) = tokio::sync::mpsc::channel(10);
        let link = |tls, name: &str, subjects| LinkConfig {
            id: 0,
            server: lab.bus_seen_from("a1", "a1"),
            name: name.into(),
            subjects,
            tls: Some(tls),
        };
        let clock = lab.record.clock.clone();
        // There are no files yet.
        let field = link(tls.clone(), "late", vec![subject::welcome("fp1")]);
        let field = Link::open(field, clock.clone(), sender.clone());
        let node = link(lab.pki.of("node-a1"), "node", vec![subject::hello("*")]);
        let _node = Link::open(node, clock, sender);
        tokio::time::sleep(Duration::from_secs(1)).await;
        field.send(subject::hello("fp1"), "early");
        tokio::time::sleep(SHORT).await;
        assert!(inbox.try_recv().is_err());
        copy(&lab.pki.of("field-fp1"), &tls);
        for _ in 0..30 {
            field.send(subject::hello("fp1"), "late");
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(message) = inbox.try_recv() {
                assert_eq!(message.payload, "late");
                return;
            }
        }
        panic!("the link did not connect");
    });
}

/// Whether a server takes a client that speaks only this version of TLS.
async fn greets(address: &str, tls: &Tls, version: &'static str) -> bool {
    let (address, tls) = (address.to_owned(), tls.clone());
    // The lab's links run on this thread.
    let asked = tokio::task::spawn_blocking(move || {
        Command::new("openssl")
            .args(["s_client", "-brief", version, "-connect", &address])
            .arg("-cert")
            .arg(&tls.certificate)
            .arg("-key")
            .arg(&tls.key)
            .stdin(Stdio::null())
            .output()
    });
    asked.await.unwrap().unwrap().status.success()
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Any TLS server, from `openssl`.
fn serve(tls: &Tls, port: u16, version: &str) -> Server {
    let file = |path: &Path| path.display().to_string();
    let child = Command::new("openssl")
        .args(["s_server", "-quiet", version, "-accept", &port.to_string()])
        .args(["-cert", &file(&tls.certificate), "-key", &file(&tls.key)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    Server(child.unwrap())
}

/// AC4.
#[test]
fn a_client_believes_only_the_right_server() {
    let dir = free_dir();
    let pki = Pki::new(dir.join("pki"), &["a"]);
    let others = Pki::new(dir.join("other"), &["a"]);
    let client = pki.issue("a", "field-fp1", &[]);
    let right = pki.issue("a", "right", &["localhost"]);
    let elsewhere = pki.issue("a", "elsewhere", &["b1.example.net"]);
    let expired = pki.issue_expired("a", "expired", &["localhost"]);
    let foreign = others.issue("a", "right", &["localhost"]);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        for (what, tls, version, good) in [
            ("the right one", &right, "-tls1_3", true),
            ("TLS 1.2", &right, "-tls1_2", false),
            ("another name", &elsewhere, "-tls1_3", false),
            ("a client's certificate", &client, "-tls1_3", false),
            ("run out", &expired, "-tls1_3", false),
            ("another authority", &foreign, "-tls1_3", false),
        ] {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = free.local_addr().unwrap();
            drop(free);
            let _server = serve(tls, address.port(), version);
            let mut stream = tokio::net::TcpStream::connect(address).await;
            for _ in 0..50 {
                if stream.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                stream = tokio::net::TcpStream::connect(address).await;
            }
            // It serves one connection after the other.
            drop(stream);
            for config in [
                client.client().unwrap(),
                client_trusting(&client.authorities).unwrap(),
            ] {
                let stream = tokio::net::TcpStream::connect(address).await.unwrap();
                let name = ServerName::try_from("localhost").unwrap();
                let connected = TlsConnector::from(Arc::new(config)).connect(name, stream);
                let connected = connected.await;
                assert_eq!(connected.is_ok(), good, "{what}: {:?}", connected.err());
            }
        }
    });
    let _ = std::fs::remove_dir_all(dir);
}
