//! Spec 028: an operator tries the demonstration.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use caudalis_api::{
    Api, ApiConfig, Client, ClientError, Operator, Operators, Role, from_json, token_hash,
};
use caudalis_demo::{Demo, Protocol, pages};
use caudalis_host::SystemClock;
use caudalis_proto::api::{
    AdjustIncident, ChangeGroup, Confirm, Confirmed, Detectors, Done, Layout, Machines,
    OverrideWarnings, PlanProgress, Proposal, ReportIncident, Road, RoadChanged, StandingAlarms,
    View, Working,
};
use caudalis_proto::demo::{SignFace, Simulation};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};
use caudalis_proto::log::IncidentKind;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Sends a request without a token. Returns the status and the answer.
async fn stranger(address: &str, method: &str, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = format!("{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    (answer[9..12].parse().unwrap(), answer)
}

async fn shown(client: &Client) -> BTreeMap<String, OutputValue> {
    let view: View = client.get("/v1/view").await.unwrap();
    let reports = view.devices.into_iter().filter_map(|d| d.report);
    reports
        .map(|r| (r.device_id, r.output.unwrap_or_default()))
        .collect()
}

/// Waits until the signs show something. Without a node there is no answer for a while.
async fn wait(client: &Client, what: &str, done: impl Fn(&View) -> bool) {
    for _ in 0..400 {
        if client.get("/v1/view").await.is_ok_and(|view| done(&view)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 40 s: {what}");
}

/// Waits until the signs of a plan show it. The word that they have carried it out and what they show come in
/// two messages, so a plan can be applied a moment before that is in the view.
async fn wait_for_signs(client: &Client, proposal: &Proposal) {
    let showing = |view: &View| {
        proposal.signs.iter().all(|sign| {
            let mut reports = view.devices.iter().filter_map(|d| d.report.as_ref());
            let report = reports.find(|r| r.device_id == sign.device_id);
            report.and_then(|r| r.output.as_ref()) == sign.value.as_ref()
        })
    };
    wait(client, "the signs show the plan", showing).await;
}

fn speeds(proposal: &Proposal) -> Vec<(&str, u32)> {
    let mut signs: Vec<_> = proposal.signs.iter().collect();
    signs.sort_by_key(|sign| sign.distance_m);
    let speed = signs
        .into_iter()
        .map(|sign| match sign.value.as_ref()?.value {
            Some(Value::SpeedKmh(kmh)) => Some((sign.device_id.as_str(), kmh)),
            _ => None,
        });
    speed.flatten().collect()
}

/// Starts the demonstration with its interface. Returns the address and an operator.
async fn start(name: &str) -> (Api, String, Client) {
    start_with(name, Protocol::Rta).await
}

async fn start_with(name: &str, protocol: Protocol) -> (Api, String, Client) {
    let interface = format!("caudalis-demo-{name}-{}", std::process::id());
    let interface = std::env::temp_dir().join(interface);
    std::fs::create_dir_all(interface.join("assets")).unwrap();
    std::fs::write(interface.join("index.html"), "<p>the page").unwrap();
    std::fs::write(interface.join("assets/a.js"), "0").unwrap();

    let demo = Demo::start(Arc::new(SystemClock::new().unwrap()), protocol).unwrap();
    let mut operators = Operators::default();
    let operator = Operator {
        name: "kim".into(),
        role: Role::Administrator,
    };
    operators.add(operator, token_hash("token"));
    let config = ApiConfig {
        listen: ([127, 0, 0, 1], 0).into(),
        tls: None,
        operators,
        history: None,
        pages: Some(pages(demo.clone(), &interface).unwrap()),
    };
    let api = Api::start(demo, config).unwrap();
    std::fs::remove_dir_all(&interface).unwrap();
    let address = api.address().to_string();
    let kim = Client::new(&address, "token");
    tokio::time::sleep(Duration::from_millis(500)).await;
    wait(&kim, "it is in control", ready).await;
    (api, address, kim)
}

fn ready(view: &View) -> bool {
    let status = view.status.as_ref();
    status.is_some_and(|s| s.ready && s.in_control)
}

#[tokio::test]
async fn inv_18_32_somebody_tries_the_demonstration() {
    let (_api, address, kim) = start("tries").await;

    // Spec 041, A11: every field processor is there as a machine, and has only the drivers that it needs.
    let Machines { machines } = kim.get("/v1/machines").await.unwrap();
    assert!(machines.len() > 30);
    for report in machines.into_iter().filter_map(|m| m.report) {
        assert!(report.simulated && !report.addresses.is_empty());
        let mut features = report.services.iter().filter(|s| s.feature);
        assert!(features.all(|s| s.enabled != s.device_ids.is_empty()));
    }

    // AC4.
    let page = stranger(&address, "GET", "/").await;
    assert!(page.0 == 200 && page.1.ends_with("<p>the page"), "{page:?}");
    let script = stranger(&address, "GET", "/assets/a.js").await.1;
    assert!(script.contains("content-type: text/javascript"), "{script}");
    let map = stranger(&address, "GET", "/map.geojson").await.1;
    let road: Road = kim.get("/v1/road").await.unwrap();
    for corridor in &road.corridors {
        assert!(map.contains(&format!("\"corridor\": \"{}\"", corridor.id)));
    }
    for path in [
        "/v1/view",
        "/v1/road",
        "/v1/status",
        "/index",
        "/assets/",
        "/../x",
    ] {
        assert_eq!(stranger(&address, "GET", path).await.0, 401, "{path}");
    }

    // AC1: the left lane is blocked on the descent.
    let before = shown(&kim).await;
    let mut incident = ReportIncident {
        incident_id: "i1".into(),
        corridor: "sef-inbound".into(),
        kind: IncidentKind::Accident.into(),
        position_m: 68_740,
        blocked_lanes: vec![1],
    };
    let proposal: Proposal = kim.post("/v1/incidents", &incident).await.unwrap();
    let expected = [
        ("LUMS-6409-2", 40),
        ("LUMS-6409-3", 40),
        ("LUMS-6408-2", 60),
        ("LUMS-6408-3", 60),
        ("VSS-177", 80),
        ("VSS-178", 80),
    ];
    assert_eq!(speeds(&proposal), expected);
    let closed: OutputValue = Value::Lane(LaneState::Closed.into()).into();
    let arrow: OutputValue = Value::Lane(LaneState::MergeRight.into()).into();
    for (sign, value) in [("LUMS-6409-1", &closed), ("LUMS-6408-1", &arrow)] {
        let lane = proposal.signs.iter().find(|s| s.device_id == sign);
        assert_eq!(lane.unwrap().value.as_ref(), Some(value));
    }
    let working = format!("/v1/proposals/{}/working", proposal.proposal_id);
    let working: Working = kim.get(&working).await.unwrap();
    assert_eq!(working.warnings, []);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(shown(&kim).await, before);

    // AC2.
    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let confirmed: Confirmed = kim.post(&path, &Confirm::default()).await.unwrap();
    let applied = |view: &View| {
        view.plans
            .iter()
            .any(|p| p.progress() == PlanProgress::Applied)
    };
    wait(&kim, "the plan is applied", applied).await;
    wait_for_signs(&kim, &proposal).await;
    let plan = format!("/v1/plans/{}", confirmed.plan_id);
    let _: Done = kim.delete(&plan).await.unwrap();
    wait(&kim, "the plan is gone", |view| view.plans.is_empty()).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(shown(&kim).await, before);

    // AC3: the ramp from Crafers has one sign, which is not enough.
    let failed = "/demo/faults/VSS-177/dark";
    for unknown in ["nothing/dark", "VSS-177/cut", "VSS-177/nothing"] {
        let path = format!("/demo/faults/{unknown}");
        assert_eq!(stranger(&address, "PUT", &path).await.0, 404, "{path}");
    }
    assert_eq!(stranger(&address, "PUT", failed).await.0, 204);
    let dark = |view: &View| {
        let faulty = |r: &caudalis_proto::field::DeviceReport| r.faulty && r.device_id == "VSS-177";
        view.devices
            .iter()
            .filter_map(|d| d.report.as_ref())
            .any(faulty)
    };
    wait(&kim, "the sign has failed", dark).await;
    incident.position_m = 73_740 - 7_100;
    let proposal: Proposal = kim.post("/v1/incidents", &incident).await.unwrap();
    let path = |end: &str| format!("/v1/proposals/{}/{end}", proposal.proposal_id);
    let working: Working = kim.get(&path("working")).await.unwrap();
    let kinds: Vec<_> = working.warnings.iter().map(|w| w.kind.as_str()).collect();
    assert_eq!(kinds, ["steep_drop"]);
    let plain = kim
        .post::<Confirmed>(&path("confirm"), &Confirm::default())
        .await;
    let Err(ClientError::Refused(409, error)) = plain else {
        panic!("{plain:?}");
    };
    assert_eq!(error.code, "warnings");
    let reason = OverrideWarnings {
        reason: "a patrol slows the ramp".into(),
        accept_conflicts: false,
    };
    let _: Confirmed = kim.post(&path("override"), &reason).await.unwrap();
    wait(&kim, "the second plan is applied", applied).await;
    let view: View = kim.get("/v1/view").await.unwrap();
    let alarm = view.alarms.iter().find(|a| a.kind == "warnings_overridden");
    assert!(alarm.unwrap().detail.contains("a patrol slows the ramp"));
    incident.position_m = 68_740;
    incident.incident_id = "i2".into();
    let proposal: Proposal = kim.post("/v1/incidents", &incident).await.unwrap();
    assert_eq!(proposal.skipped, ["VSS-177"]);
    // The one beside it still shows 80, and so do the two before, where the step now is.
    let expected = [("VSS-178", 80), ("VSS-175", 80), ("VSS-176", 80)];
    assert_eq!(speeds(&proposal)[4..7], expected);
}

async fn simulation(address: &str) -> Simulation {
    let answer = stranger(address, "GET", "/demo/simulation").await.1;
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    // The answer may come in chunks.
    let body = &body[body.find('{').unwrap()..=body.rfind('}').unwrap()];
    from_json(body.as_bytes()).unwrap()
}

/// What somebody in front of a sign sees.
async fn face(address: &str, sign: &str) -> SignFace {
    let answer = stranger(address, "GET", &format!("/demo/signs/{sign}"))
        .await
        .1;
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    let body = &body[body.find('{').unwrap()..=body.rfind('}').unwrap()];
    from_json(body.as_bytes()).unwrap()
}

/// Spec 039, AC8: what the plan says is lit on the signs, by way of the driver and the protocol.
#[tokio::test]
async fn the_signs_speak_the_rta_protocol() {
    let (_api, address, kim) = start("rta").await;
    let usual = the_signs_show_a_plan(&address, &kim, "RTA").await;
    assert_eq!((usual.number, usual.ring), (1, true));
}

/// Spec 040, AC8.
#[tokio::test]
async fn the_signs_speak_ntcip() {
    let (_api, address, kim) = start_with("ntcip", Protocol::Ntcip).await;
    the_signs_show_a_plan(&address, &kim, "NTCIP").await;
    let sent = face(&address, "LUMS-6409-1").await.packets;
    assert!(sent.iter().any(|p| p.sent && p.text.starts_with("Get ")));
}

/// Spec 040, AC8: which sign speaks what, if nobody says.
#[tokio::test]
async fn the_signs_speak_both_protocols() {
    let (_api, address, kim) = start_with("mixed", Protocol::default()).await;
    let mut seen = BTreeSet::new();
    for sign in ["LUMS-6409-1", "VSS-193", "VMS"] {
        // Message signs have made-up names.
        let view: View = kim.get("/v1/view").await.unwrap();
        let mut signs = view
            .devices
            .iter()
            .filter_map(|d| Some(d.report.as_ref()?.device_id.clone()));
        let sign = signs.find(|name| name.contains(sign)).unwrap();
        let face = face(&address, &sign).await;
        seen.insert((face.kind, face.protocol));
    }
    let expected = [("LUMS", "RTA"), ("VMS", "NTCIP"), ("VSS", "RTA")];
    let expected = expected.map(|(kind, protocol)| (kind.to_owned(), protocol.to_owned()));
    assert_eq!(seen, expected.into());
}

/// Returns the usual face of a lane sign.
async fn the_signs_show_a_plan(address: &str, kim: &Client, protocol: &str) -> SignFace {
    let dark = |face: &SignFace| face.pixels.iter().all(|pixel| *pixel == 0);
    let usual = face(address, "LUMS-6409-1").await;
    assert!(usual.online && !dark(&usual), "{usual:?}");
    assert_eq!(
        (usual.kind.as_str(), usual.protocol.as_str()),
        ("LUMS", protocol)
    );

    let incident = ReportIncident {
        incident_id: "i1".into(),
        corridor: "sef-inbound".into(),
        kind: IncidentKind::Accident.into(),
        position_m: 68_740,
        blocked_lanes: vec![1],
    };
    let proposal: Proposal = kim.post("/v1/incidents", &incident).await.unwrap();
    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let _: Confirmed = kim.post(&path, &Confirm::default()).await.unwrap();
    wait(kim, "the plan is on the signs", |view| {
        let mut plans = view.plans.iter();
        plans.any(|p| p.progress() == PlanProgress::Applied)
    })
    .await;
    // A red cross over the lane, and 40 with its ring beside it.
    let cross = face(address, "LUMS-6409-1").await;
    let colours: BTreeSet<u8> = cross.pixels.iter().copied().collect();
    assert!(!cross.ring && colours == [0, 1].into(), "{colours:?}");
    let slow = face(address, "LUMS-6409-2").await;
    assert!(slow.pixels != usual.pixels && !dark(&slow));
    let text = proposal.signs.iter().find_map(|sign| {
        let Some(Value::Text(text)) = sign.value.as_ref()?.value.clone() else {
            return None;
        };
        Some((sign.device_id.clone(), text))
    });
    let (sign, text) = text.unwrap();
    let words = face(address, &sign).await.lines.join(" ");
    let words: Vec<_> = words.split_whitespace().collect();
    assert_eq!(words, text.split_whitespace().collect::<Vec<_>>());

    // The display of one fails, and its controller says so.
    let fault = "/demo/faults/LUMS-6409-2/dark";
    assert_eq!(stranger(address, "PUT", fault).await.0, 204);
    assert!(dark(&face(address, "LUMS-6409-2").await));
    let missing = stranger(address, "GET", "/demo/signs/other").await.0;
    assert_eq!(missing, 404);
    usual
}

fn active(simulation: &Simulation) -> Vec<(String, String)> {
    let parts = simulation.parts.iter();
    let faults = parts.flat_map(|part| part.faults.iter().map(move |fault| (part, fault)));
    let active = faults.filter(|(_, fault)| fault.active);
    active
        .map(|(part, fault)| (part.name.clone(), fault.name.clone()))
        .collect()
}

/// Spec 036, AC4: an administrator puts signs together and apart. The plan in force stays as it is.
#[tokio::test]
async fn inv_18_a_group_is_changed_and_no_plan() {
    let (_api, _address, kim) = start("groups").await;
    let layout: Layout = kim.get("/v1/layout").await.unwrap();
    assert!(layout.can_change_groups);
    let of = |layout: &Layout, sign: &str| -> Vec<String> {
        let mut groups = layout.corridors.iter().flat_map(|c| &c.groups);
        let group = groups.find(|g| g.signs.iter().any(|s| s.device_id == sign));
        let signs = group.unwrap().signs.iter();
        signs.map(|s| s.device_id.clone()).collect()
    };
    assert_eq!(of(&layout, "VSS-194"), ["VSS-193", "VSS-194"]);
    let incident = |position_m| ReportIncident {
        corridor: "sef-inbound".into(),
        kind: IncidentKind::Accident.into(),
        position_m,
        blocked_lanes: vec![1],
        ..ReportIncident::default()
    };
    let propose = async |position_m| -> Proposal {
        kim.post("/v1/incidents", &incident(position_m))
            .await
            .unwrap()
    };
    let proposal = propose(72_300).await;
    assert_eq!(speeds(&proposal)[..2], [("VSS-193", 40), ("VSS-194", 40)]);
    // The ramp from Mount Osmond has no sign.
    let path = format!("/v1/proposals/{}/override", proposal.proposal_id);
    let reason = OverrideWarnings {
        reason: "a patrol slows the ramp".into(),
        accept_conflicts: false,
    };
    let _: Confirmed = kim.post(&path, &reason).await.unwrap();
    let applied = |view: &View| {
        let mut plans = view.plans.iter();
        !view.plans.is_empty() && plans.all(|p| p.progress() == PlanProgress::Applied)
    };
    wait(&kim, "the plan is applied", applied).await;
    wait_for_signs(&kim, &proposal).await;
    let before = shown(&kim).await;

    let put = async |signs: &[&str], by_distance| {
        let change = ChangeGroup {
            device_ids: signs.iter().map(|id| (*id).to_owned()).collect(),
            by_distance,
        };
        kim.put::<RoadChanged>("/v1/groups", &change).await
    };
    let version = |view: &View| view.status.clone().unwrap().road.unwrap().version;
    let changed = put(&["VSS-193"], false).await.unwrap().version;
    wait(&kim, "the road is there", |view| version(view) == changed).await;
    let layout: Layout = kim.get("/v1/layout").await.unwrap();
    assert_eq!(of(&layout, "VSS-194"), ["VSS-194"]);
    assert_eq!(shown(&kim).await, before);
    let view: View = kim.get("/v1/view").await.unwrap();
    assert!(applied(&view) && view.plans.len() == 1);

    // Signs over the lanes stand between these two.
    let Err(ClientError::Refused(400, error)) = put(&["VSS-178", "VSS-189"], false).await else {
        panic!("it was not refused");
    };
    assert!(
        error.message.contains("over the lanes stand between them"),
        "{}",
        error.message
    );
    let changed = put(&["VSS-193"], true).await.unwrap().version;
    wait(&kim, "the road is there", |view| version(view) == changed).await;
    let layout: Layout = kim.get("/v1/layout").await.unwrap();
    assert_eq!(of(&layout, "VSS-194"), ["VSS-193", "VSS-194"]);
}

/// Spec 034, AC7: the interface goes on to the next node in control.
#[tokio::test]
async fn inv_01_an_operator_goes_on_when_the_node_in_control_is_off() {
    let (_api, address, kim) = start("goes-on").await;
    let first = simulation(&address).await.connected_to;
    let proposal: Proposal = kim
        .post(
            "/v1/incidents",
            &ReportIncident {
                incident_id: "i1".into(),
                corridor: "sef-inbound".into(),
                kind: IncidentKind::Accident.into(),
                position_m: 68_740,
                blocked_lanes: vec![1],
            },
        )
        .await
        .unwrap();
    let off = format!("/demo/faults/{first}/off");
    assert_eq!(stranger(&address, "PUT", &off).await.0, 204);
    let mut second = first.clone();
    while second == first {
        tokio::time::sleep(Duration::from_millis(100)).await;
        second = simulation(&address).await.connected_to;
    }
    // The copy follows within half a second.
    tokio::time::sleep(Duration::from_millis(600)).await;
    wait(&kim, "another node is in control", ready).await;
    // What the first proposed means nothing to the second.
    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let refused = kim.post::<Confirmed>(&path, &Confirm::default()).await;
    assert!(
        matches!(refused, Err(ClientError::Refused(404, _))),
        "{refused:?}"
    );
    let change = AdjustIncident {
        incident: Some(ReportIncident {
            corridor: "sef-inbound".into(),
            kind: IncidentKind::Accident.into(),
            position_m: 68_740,
            blocked_lanes: vec![1],
            ..ReportIncident::default()
        }),
        incident_kmh: Some(60),
        ..AdjustIncident::default()
    };
    let proposal: Proposal = kim.post("/v1/adjustments", &change).await.unwrap();
    assert_eq!(speeds(&proposal)[0], ("LUMS-6409-2", 60));
    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let _: Confirmed = kim.post(&path, &Confirm::default()).await.unwrap();
    let applied = |view: &View| {
        let mut plans = view.plans.iter();
        plans.any(|p| p.progress() == PlanProgress::Applied)
    };
    wait(&kim, "the plan is applied", applied).await;
    assert_eq!(
        active(&simulation(&address).await),
        [(first, "off".to_owned())]
    );
}

/// The keys of the alarms that stand.
async fn standing(client: &Client) -> BTreeSet<String> {
    let Ok(StandingAlarms { alarms, .. }) = client.get("/v1/alarms").await else {
        return BTreeSet::new();
    };
    let alarms = alarms.into_iter().filter(|alarm| alarm.ended_ms == 0);
    alarms.map(|alarm| alarm.key).collect()
}

/// Waits until these alarms stand, and no others.
async fn wait_for_alarms<const N: usize>(client: &Client, expected: [&str; N]) {
    let expected = expected.map(str::to_owned).into();
    let mut now = BTreeSet::new();
    for _ in 0..600 {
        now = standing(client).await;
        if now == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 60 s: {expected:?}, but {now:?}");
}

/// Changes the simulated traffic. Returns the status.
async fn set_traffic(address: &str, method: &str, what: &str) -> u16 {
    stranger(address, method, &format!("/demo/{what}")).await.0
}

async fn detectors(client: &Client, ready: impl Fn(&Detectors) -> bool) -> Detectors {
    for _ in 0..300 {
        if let Ok(all) = client.get("/v1/detectors").await
            && ready(&all)
        {
            return all;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no detectors within 30 s");
}

/// Spec 045, AC10: what somebody has cameras see goes the whole way over OPC UA.
#[tokio::test]
async fn somebody_tries_the_cameras() {
    let (_api, address, kim) = start("cameras").await;
    let known = |all: &Detectors| !all.cameras.is_empty() && all.cameras.iter().all(|c| c.known);
    let all = detectors(&kim, known).await;
    assert!(all.cameras.len() > 50);
    let [camera, other] = [0, 1].map(|at| all.cameras[at].camera.clone().unwrap().camera_id);
    for (path, status) in [
        (format!("{camera}/stopped-vehicle?lanes=2"), 204),
        (format!("{other}/off"), 204),
        ("none/off".to_owned(), 404),
        (format!("{camera}/rain"), 404),
        (format!("{camera}/fire?lanes=left"), 400),
    ] {
        let path = format!("cameras/{path}");
        assert_eq!(set_traffic(&address, "PUT", &path).await, status, "{path}");
    }
    let sees = format!("camera_sees/{camera}/stopped_vehicle");
    let expected = [sees.as_str(), &format!("camera_off/{other}")];
    wait_for_alarms(&kim, expected).await;

    // Without the server nobody knows what a camera sees.
    let server = "cameras/server/off";
    assert_eq!(set_traffic(&address, "PUT", server).await, 204);
    wait_for_alarms(&kim, ["cameras_silent/cascade"]).await;
    assert_eq!(set_traffic(&address, "DELETE", server).await, 204);
    wait_for_alarms(&kim, expected).await;
    assert_eq!(set_traffic(&address, "DELETE", "faults").await, 204);
    wait_for_alarms(&kim, []).await;
}

/// Spec 045, AC10: and so does what the loops measure, through the reader of the driver.
#[tokio::test]
async fn somebody_tries_the_loops() {
    let (_api, address, kim) = start("loops").await;
    let measured = |all: &Detectors| {
        !all.loops.is_empty() && all.loops.iter().all(|station| station.last.is_some())
    };
    let all = detectors(&kim, measured).await;
    assert!(all.loops.len() > 50);
    let [slow, standing] = [0, 1].map(|at| all.loops[at].station_id.clone());
    for (path, status) in [
        (format!("{slow}/slow"), 204),
        (format!("{standing}/standing"), 204),
        (format!("{slow}/rain"), 404),
    ] {
        let path = format!("loops/{path}");
        assert_eq!(set_traffic(&address, "PUT", &path).await, status, "{path}");
    }
    let keys = [&slow, &standing].map(|station| format!("congestion/{station}"));
    wait_for_alarms(&kim, keys.each_ref().map(String::as_str)).await;
    assert_eq!(set_traffic(&address, "DELETE", "faults").await, 204);
    wait_for_alarms(&kim, []).await;
}

/// Spec 034, AC7: every part can fail and be repaired.
#[tokio::test]
async fn every_fault_can_be_repaired() {
    let (_api, address, kim) = start("repaired").await;
    let Simulation { parts, .. } = simulation(&address).await;
    let mut tried = std::collections::BTreeSet::new();
    let mut broken = Vec::new();
    // The first part of each kind that can fail so. Nobody can set a sign at a cabinet that is off.
    for part in &parts {
        for fault in &part.faults {
            let at_a_cabinet_that_is_off = broken.contains(&(part.place.clone(), "off".to_owned()));
            if fault.name == "local" && at_a_cabinet_that_is_off {
                continue;
            }
            if tried.insert((part.kind.clone(), fault.name.clone())) {
                let path = format!("/demo/faults/{}/{}", part.name, fault.name);
                let status = stranger(&address, "PUT", &path).await.0;
                assert_eq!(status, 204, "{path}");
                broken.push((part.name.clone(), fault.name.clone()));
            }
        }
    }
    let kinds: std::collections::BTreeSet<_> = tried.iter().map(|(kind, _)| kind).collect();
    assert_eq!(kinds.len(), 4, "{kinds:?}");
    let mut now = active(&simulation(&address).await);
    now.sort();
    broken.sort();
    assert_eq!(now, broken);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(stranger(&address, "DELETE", "/demo/faults").await.0, 204);
    assert_eq!(active(&simulation(&address).await), []);
    let well = |view: &View| {
        let mut reports = view.devices.iter().map(|d| d.report.as_ref());
        ready(view) && reports.all(|r| r.is_some_and(|r| !r.faulty))
    };
    wait(&kim, "everything works again", well).await;
}
