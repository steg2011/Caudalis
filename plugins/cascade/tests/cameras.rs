//! Spec 045: the client against a simulated camera server, over OPC UA on this machine.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use caudalis_camera_server::{CameraServer, NAMESPACE, Security as ServerSecurity};
use caudalis_cascade::{CameraPlace, Cameras, Config, Security};
use caudalis_proto::plugin::{Camera, Incident, Seen};

const HERE: &str = "127.0.0.1:0";

fn names(count: u32) -> Vec<String> {
    (1..=count).map(|n| format!("cam{n}")).collect()
}

fn config(address: SocketAddr, security: Security, cameras: &[String]) -> Config {
    let nodes = [
        (Incident::StoppedVehicle, "{camera}.StoppedVehicle"),
        (Incident::WrongWay, "{camera}.WrongWayDriver"),
        (Incident::Fire, "{camera}.Fire"),
    ];
    let places = cameras.iter().zip(1..).map(|(name, n)| CameraPlace {
        id: name.clone(),
        corridor: "north".to_owned(),
        position_m: n * 100,
        name: name.clone(),
    });
    Config {
        server: format!("opc.tcp://{address}/"),
        security,
        namespace: NAMESPACE.to_owned(),
        connected: "{camera}.Connected".to_owned(),
        incidents: nodes.map(|(kind, node)| (kind, node.to_owned())).into(),
        cameras: places.collect(),
    }
}

fn watch(config: Config) -> Cameras {
    let cameras = Cameras::new(config);
    let watched = cameras.clone();
    tokio::spawn(async move { watched.watch().await });
    cameras
}

/// Waits until that is so.
async fn until(cameras: &Cameras, what: impl Fn(&Seen) -> bool) -> Seen {
    let found = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let seen = cameras.seen();
            if what(&seen) {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let found = found.await;
    found.unwrap_or_else(|_| panic!("still {:?}", cameras.seen()))
}

fn known(seen: &Seen) -> bool {
    seen.failure.is_empty()
}

fn sees(camera: &Camera) -> BTreeMap<Incident, Vec<u32>> {
    let detections = camera.detections.iter();
    let detections = detections.map(|found| (found.incident(), found.lanes.clone()));
    detections.collect()
}

/// AC1.
#[tokio::test]
async fn what_a_camera_sees_arrives() {
    let names = names(300);
    let server = CameraServer::start(HERE.parse().unwrap(), &names, &ServerSecurity::None);
    let server = server.await.unwrap();
    let cameras = watch(config(server.address(), Security::None, &names));
    let seen = until(&cameras, known).await;
    assert_eq!(seen.cameras.len(), 300);
    assert!(
        seen.cameras
            .iter()
            .all(|c| c.healthy && c.detections.is_empty())
    );
    assert_eq!(seen.cameras[2].position_m, 300);

    server
        .set_incident("cam3", "StoppedVehicle", &[2, 1])
        .unwrap();
    server.set_incident("cam3", "WrongWayDriver", &[0]).unwrap();
    let seen = until(&cameras, |seen| seen.cameras[2].detections.len() == 2).await;
    let expected = [
        (Incident::StoppedVehicle, vec![1, 2]),
        (Incident::WrongWay, vec![]),
    ];
    assert_eq!(sees(&seen.cameras[2]), expected.into());
    let others = seen.cameras.iter().filter(|c| !c.detections.is_empty());
    assert_eq!(others.count(), 1);

    server.set_incident("cam3", "StoppedVehicle", &[]).unwrap();
    let seen = until(&cameras, |seen| seen.cameras[2].detections.len() == 1).await;
    assert_eq!(
        sees(&seen.cameras[2]),
        [(Incident::WrongWay, vec![])].into()
    );

    // Nobody can say what a camera without a picture sees.
    server.set_connected("cam3", false).unwrap();
    let seen = until(&cameras, |seen| !seen.cameras[2].healthy).await;
    assert_eq!(seen.cameras[2].detections, []);
    server.set_connected("cam3", true).unwrap();
    let seen = until(&cameras, |seen| seen.cameras[2].healthy).await;
    assert_eq!(
        sees(&seen.cameras[2]),
        [(Incident::WrongWay, vec![])].into()
    );
}

/// AC2.
#[tokio::test]
async fn a_server_that_went_away_is_read_again() {
    let names = names(3);
    let start = |at: SocketAddr| {
        let names = names.clone();
        async move { CameraServer::start(at, &names, &ServerSecurity::None).await }
    };
    let server = start(HERE.parse().unwrap()).await.unwrap();
    let address = server.address();
    // There before anybody listened.
    server.set_incident("cam1", "Fire", &[0]).unwrap();
    let cameras = watch(config(address, Security::None, &names));
    assert!(!known(&cameras.seen()));
    let seen = until(&cameras, known).await;
    assert_eq!(sees(&seen.cameras[0]), [(Incident::Fire, vec![])].into());

    drop(server);
    let seen = until(&cameras, |seen| !known(seen)).await;
    assert_eq!(seen.cameras, []);
    let server = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(server) = start(address).await {
                return server;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let _server = server.await.unwrap();
    let seen = until(&cameras, known).await;
    assert!(
        seen.cameras
            .iter()
            .all(|c| c.healthy && c.detections.is_empty())
    );
}

/// A camera that the server does not know, or a kind that it does not have, is not a quiet camera.
#[tokio::test]
async fn what_the_server_does_not_have_is_not_quiet() {
    let there = names(1);
    let server = CameraServer::start(HERE.parse().unwrap(), &there, &ServerSecurity::None);
    let server = server.await.unwrap();
    let cameras = watch(config(server.address(), Security::None, &names(2)));
    let seen = until(&cameras, known).await;
    let healthy: Vec<_> = seen.cameras.iter().map(|camera| camera.healthy).collect();
    assert_eq!(healthy, [true, false]);

    let mut wrong = config(server.address(), Security::None, &there);
    wrong
        .incidents
        .insert(Incident::Pedestrian, "{camera}.Rain".to_owned());
    let seen = until(&watch(wrong), known).await;
    assert!(!seen.cameras[0].healthy);

    let mut wrong = config(server.address(), Security::None, &there);
    wrong.namespace = "urn:other".to_owned();
    let cameras = watch(wrong);
    until(&cameras, |seen| {
        seen.failure.contains("no namespace urn:other")
    })
    .await;
}

/// What an administrator does: takes the certificates that were refused into the directory of the trusted ones.
fn trust(side: &Path) {
    let refused = std::fs::read_dir(side.join("rejected"));
    for certificate in refused.into_iter().flatten() {
        let certificate = certificate.unwrap();
        std::fs::create_dir_all(side.join("trusted")).unwrap();
        let there = side.join("trusted").join(certificate.file_name());
        std::fs::rename(certificate.path(), there).unwrap();
    }
}

/// AC3.
#[tokio::test]
async fn a_server_is_trusted_by_its_certificate() {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cascade-trust");
    let _ = std::fs::remove_dir_all(&directory);
    let (ours, theirs) = (directory.join("client"), directory.join("server"));
    let names = names(1);
    let security = ServerSecurity::Encrypted(theirs.clone());
    let server = CameraServer::start(HERE.parse().unwrap(), &names, &security);
    let server = server.await.unwrap();
    let cameras = watch(config(
        server.address(),
        Security::Encrypted(ours.clone()),
        &names,
    ));
    // First the server refuses a client that nobody has let in.
    until(&cameras, |_| theirs.join("rejected").is_dir()).await;
    until(&cameras, |seen| !seen.failure.contains("yet")).await;
    trust(&theirs);
    // Then the client refuses a server that nobody has said is the camera server, and goes on doing so.
    until(&cameras, |_| ours.join("rejected").is_dir()).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!known(&cameras.seen()));
    trust(&ours);
    let seen = until(&cameras, known).await;
    assert!(seen.cameras[0].healthy);

    // The server has no way in without encryption.
    let open = watch(config(server.address(), Security::None, &names));
    until(&open, |seen| !seen.failure.contains("yet") && !known(seen)).await;
}
