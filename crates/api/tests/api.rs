//! Spec 008: what the operator API lets whom do.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use caudalis_api::{ClientError, Role, Site, from_json, route_list, to_json};
use caudalis_control::{LaneChange, Side};
use caudalis_core::Alarm;
use caudalis_lease::{LeaseId, StoreOutcome, StoreReply, StoreRequest};
use caudalis_node::NodeEvent;
use caudalis_proto::EventId;
use caudalis_proto::api::{
    AcknowledgeAlarms, Acknowledged, AdjustIncident, AdjustedSign, Cabinets, CommandProgress,
    CommandSent, CommandState, Confirm, Confirmed, Done, FieldLoad, FieldOrderGiven,
    GiveFieldOrder, HandOver, Layout, Machines, NodeStatus, Nodes, OverrideWarnings, PlaceSigns,
    Plan, PlanProgress, Probed, Proposal, ReportIncident, Road, SetOverride, SharedDevice, Sharing,
    SignInfo, Signs, SignsPlaced, StandingAlarms, View, Working, give_field_order::What,
    watch_message::Message,
};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{AckResult, OutputValue};
use caudalis_proto::log::event::Change;
use caudalis_proto::log::peer_message::Body;
use caudalis_proto::log::{
    Comparison, Event, IncidentKind, Overridden, PeerMessage, Standing, StandingRoad, Status,
};
use caudalis_proto::manage::{FieldOrderAnswer, MachineReport};
use caudalis_proto::share::{HoldRequest, Holding, Term};
use caudalis_proto::sign::{FieldSigns, SignLink};
use common::bench::Disk;
use common::{Fake, Server, refused};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn collision(position_m: u32, lane: u32) -> ReportIncident {
    ReportIncident {
        corridor: "north".into(),
        kind: IncidentKind::Accident.into(),
        position_m,
        blocked_lanes: vec![lane],
        ..ReportIncident::default()
    }
}

/// Sends exactly these bytes. Returns the status and the body.
async fn raw(server: &Server, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

async fn ask(server: &Server, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {token}\r\n\
         content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    raw(server, &request).await
}

/// Every route that there is, with the role that it needs. Written out here, so that a mistake
/// in the list of the server is found.
const ROUTES: [(&str, &str, Role); 29] = [
    ("GET", "/v1/status", Role::Viewer),
    ("GET", "/v1/signs", Role::Viewer),
    ("PUT", "/v1/signs/placement", Role::Administrator),
    ("GET", "/v1/view", Role::Viewer),
    ("GET", "/v1/watch", Role::Viewer),
    ("GET", "/v1/devices/s1/commands/1/1", Role::Viewer),
    ("POST", "/v1/probe", Role::Probe),
    ("POST", "/v1/incidents", Role::Operator),
    ("DELETE", "/v1/incidents/i1", Role::Operator),
    ("POST", "/v1/proposals/p1/confirm", Role::Operator),
    ("POST", "/v1/proposals/p1/override", Role::Operator),
    ("GET", "/v1/proposals/p1/working", Role::Viewer),
    ("GET", "/v1/road", Role::Viewer),
    ("GET", "/v1/layout", Role::Viewer),
    ("PUT", "/v1/groups", Role::Administrator),
    ("GET", "/v1/cabinets", Role::Viewer),
    ("GET", "/v1/alarms", Role::Viewer),
    ("POST", "/v1/alarms/acknowledge", Role::Operator),
    ("GET", "/v1/detectors", Role::Viewer),
    ("GET", "/v1/machines", Role::Viewer),
    ("GET", "/v1/sharing", Role::Viewer),
    ("POST", "/v1/cabinets/fp1/orders", Role::Administrator),
    ("GET", "/v1/nodes", Role::Viewer),
    ("POST", "/v1/adjustments", Role::Operator),
    ("GET", "/v1/plans/1-1/adjustments", Role::Viewer),
    ("DELETE", "/v1/plans/1-1", Role::Operator),
    ("PUT", "/v1/devices/s1/override", Role::Operator),
    ("DELETE", "/v1/devices/s1/override", Role::Operator),
    ("POST", "/v1/handover", Role::Supervisor),
];

const ROLES: [(&str, Role); 5] = [
    ("viewer", Role::Viewer),
    ("probe", Role::Probe),
    ("operator", Role::Operator),
    ("supervisor", Role::Supervisor),
    ("administrator", Role::Administrator),
];

/// AC1.
#[tokio::test]
async fn nobody_gets_in_without_a_token_or_beyond_a_role() {
    let server = Server::new();
    server.settle().await;
    let others = [("GET", "/"), ("PATCH", "/v1/view"), ("GET", "/v2/%ff")];
    let others = others.map(|(method, path)| (method, path, Role::Viewer));
    // A new route has to be added above.
    assert_eq!(route_list().len(), ROUTES.len());
    for (method, path, needed) in ROUTES.into_iter().chain(others) {
        for wrong in ["", "Operator", "operator2", "\u{e9}"] {
            let (status, body) = ask(&server, method, path, wrong, "").await;
            assert_eq!(status, 401, "{method} {path} {wrong}");
            assert!(body.contains("\"code\":\"unauthenticated\""), "{body}");
        }
        let request = format!("{method} {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
        assert_eq!(raw(&server, &request).await.0, 401, "{method} {path}");
        for (token, role) in ROLES {
            let (status, body) = ask(&server, method, path, token, "").await;
            let kept_out = role < needed;
            assert_eq!(
                status == 403,
                kept_out,
                "{method} {path} {token}: {status} {body}"
            );
        }
    }
    assert_eq!(
        server.node.sent().len(),
        3,
        "the release of an override, by the three who may"
    );
}

/// AC3, INV-32 and INV-18: nothing happens until the proposal is confirmed, and then exactly
/// what it said.
#[tokio::test]
async fn inv_18_32_only_what_was_confirmed_reaches_the_road() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    let proposal: Proposal = kim
        .post("/v1/incidents", &collision(4_200, 3))
        .await
        .unwrap();
    assert!(!proposal.signs.is_empty() && proposal.conflicts.is_empty());
    assert_eq!(server.node.sent().len(), 0);
    let view: View = kim.get("/v1/view").await.unwrap();
    assert_eq!((view.incidents.len(), view.plans.len()), (1, 0));

    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let Confirmed { plan_id } = kim.post(&path, &Confirm::default()).await.unwrap();
    let sent = server.node.sent();
    assert_eq!(sent.len(), proposal.signs.len());
    for sign in &proposal.signs {
        let command = &sent.iter().find(|d| d.command.device_id == sign.device_id);
        assert_eq!(command.unwrap().command.value, sign.value);
    }
    let plan = |view: View| -> Plan { view.plans.into_iter().next().unwrap() };
    let now = plan(kim.get("/v1/view").await.unwrap());
    assert_eq!(now.plan.as_ref().unwrap().plan_id, plan_id);
    assert_eq!(now.progress(), PlanProgress::Sending);
    server.node.obey();
    server.settle().await;
    let now = plan(kim.get("/v1/view").await.unwrap());
    assert_eq!(now.progress(), PlanProgress::Applied);

    // A second time, and one that never was.
    for path in [
        &path,
        "/v1/proposals/1/confirm",
        "/v1/proposals/x-1/confirm",
    ] {
        let again = kim.post::<Confirmed>(path, &Confirm::default()).await;
        assert_eq!(refused(again), (404, "not_found".into()));
    }
    let _: Done = kim.delete(&format!("/v1/plans/{plan_id}")).await.unwrap();
    server.node.obey();
    let id = &proposal.incident.unwrap().incident.unwrap().incident_id;
    let _: Done = kim.delete(&format!("/v1/incidents/{id}")).await.unwrap();
    let view: View = kim.get("/v1/view").await.unwrap();
    assert_eq!((view.incidents.len(), view.plans.len()), (0, 0));
    let gone = kim.delete::<Done>(&format!("/v1/incidents/{id}")).await;
    assert_eq!(refused(gone), (404, "not_found".into()));
    let closed = ReportIncident {
        incident_id: id.clone(),
        ..collision(4_200, 3)
    };
    let closed = kim.post::<Proposal>("/v1/incidents", &closed).await;
    assert_eq!(refused(closed), (409, "closed".into()));
}

/// AC4, INV-20.
#[tokio::test]
async fn inv_20_conflicts_have_to_be_accepted() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    let first: Proposal = kim
        .post("/v1/incidents", &collision(4_200, 1))
        .await
        .unwrap();
    let confirm = |p: &Proposal| format!("/v1/proposals/{}/confirm", p.proposal_id);
    let _: Confirmed = kim
        .post(&confirm(&first), &Confirm::default())
        .await
        .unwrap();
    server.node.obey();
    let second: Proposal = kim
        .post("/v1/incidents", &collision(4_300, 2))
        .await
        .unwrap();
    assert!(!second.conflicts.is_empty());
    let answer = kim
        .post::<Confirmed>(&confirm(&second), &Confirm::default())
        .await;
    let Err(ClientError::Refused(409, error)) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(
        (error.code.as_str(), error.conflicts),
        ("conflicts", second.conflicts.clone())
    );
    assert_eq!(server.node.sent().len(), 0);
    let yes = Confirm {
        accept_conflicts: true,
    };
    let _: Confirmed = kim.post(&confirm(&second), &yes).await.unwrap();
    assert_eq!(server.node.sent().len(), second.signs.len());
}

/// Spec 032, AC5: warnings are shown, and take an override with a reason, of which everybody hears.
#[tokio::test]
async fn inv_18_warnings_need_an_override_with_a_reason() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    // Two signs before it, where three would be needed.
    let collision = collision(1_100, 3);
    let proposal: Proposal = kim.post("/v1/incidents", &collision).await.unwrap();
    let path = |end: &str| format!("/v1/proposals/{}/{end}", proposal.proposal_id);
    let working: Working = kim.get(&path("working")).await.unwrap();
    let [warning] = &working.warnings[..] else {
        panic!("{working:?}");
    };
    let shown = (warning.kind.as_str(), warning.sign.as_str());
    assert_eq!(shown, ("steep_drop", "s1"));
    assert_eq!((warning.kmh, warning.normal_kmh), (60, 100));
    // It tells how each sign of the proposal came about.
    for sign in &proposal.signs {
        let worked = working.signs.iter().find(|w| w.device_id == sign.device_id);
        assert_eq!(worked.unwrap().distance_m, sign.distance_m);
    }
    let first = working.signs.iter().find(|w| w.device_id == "s2").unwrap();
    assert_eq!(
        (first.reason.as_str(), first.position_m),
        ("at_incident", 1_000)
    );

    let plain = kim
        .post::<Confirmed>(&path("confirm"), &Confirm::default())
        .await;
    let Err(ClientError::Refused(409, error)) = plain else {
        panic!("confirmed");
    };
    assert_eq!(error.code, "warnings");
    assert!(error.message.contains(&warning.detail), "{error:?}");
    for reason in ["", " \n", &"x".repeat(501)] {
        let reason = OverrideWarnings {
            reason: reason.to_owned(),
            accept_conflicts: true,
        };
        let refusal = kim.post::<Confirmed>(&path("override"), &reason).await;
        assert_eq!(refused(refusal), (400, "invalid".into()));
    }
    assert_eq!(server.node.sent().len(), 0);

    let reason = OverrideWarnings {
        reason: " patrol on site ".into(),
        accept_conflicts: false,
    };
    let Confirmed { plan_id } = kim.post(&path("override"), &reason).await.unwrap();
    // What was shown is what is sent.
    let sent = server.node.sent();
    assert_eq!(sent.len(), proposal.signs.len());
    for sign in &proposal.signs {
        let command = sent.iter().find(|d| d.command.device_id == sign.device_id);
        assert_eq!(command.unwrap().command.value, sign.value);
    }
    server.settle().await;
    let view: View = kim.get("/v1/view").await.unwrap();
    let alarm = view.alarms.iter().find(|a| a.kind == "warnings_overridden");
    let alarm = alarm.unwrap();
    assert_eq!(alarm.plan_id, plan_id);
    for part in ["the operator", "\"patrol on site\"", &warning.detail] {
        assert!(alarm.detail.contains(part), "{}", alarm.detail);
    }
    let gone = kim.get::<Working>(&path("working")).await;
    assert_eq!(refused(gone), (404, "not_found".into()));
}

/// Spec 032: the road as this node knows it.
#[tokio::test]
async fn the_road_is_shown() {
    let server = Server::new();
    server.settle().await;
    let road: Road = server.client("viewer").get("/v1/road").await.unwrap();
    let [north] = &road.corridors[..] else {
        panic!("{road:?}");
    };
    assert_eq!(
        (north.id.as_str(), north.normal_kmh, north.lanes),
        ("north", 100, 3)
    );
    let at: Vec<_> = north.gantries.iter().map(|g| g.position_m).collect();
    assert_eq!(at, (1..=10).map(|n| n * 500).collect::<Vec<_>>());
    let second = &north.gantries[1];
    assert_eq!(
        (second.speed.as_str(), second.message.as_str()),
        ("s2", "m2")
    );
    assert_eq!(second.lanes[2].device_id, "l2-3");
    assert_eq!(north.max_distance_m, None);
}

/// Spec 036, A8 and A9: where lanes begin and end, and which signs act together. A node cannot change that.
#[tokio::test]
async fn the_layout_is_shown() {
    let server = Server::new();
    server.settle().await;
    server.node.with(|node| {
        let mut road = node.bench.core.road().clone();
        let north = road.corridors.get_mut("north").unwrap();
        let change = |lanes, side| LaneChange { lanes, side };
        north.lane_changes = [(700, change(2, Side::Left)), (900, change(3, Side::Right))].into();
        north.gantries[1].speed.push("beside".into());
        north.gantries[1].stands_m = [("beside".into(), 1_060)].into();
        north.gantries[1].by_hand = true;
        node.bench.core.load_road(road);
    });
    let lee = server.client("viewer");
    let layout: Layout = lee.get("/v1/layout").await.unwrap();
    assert!(!layout.can_change_groups);
    let north = &layout.corridors[0];
    let changes = north.lane_changes.iter();
    let changes: Vec<_> = changes
        .map(|c| (c.position_m, c.lanes, c.on_left))
        .collect();
    assert_eq!(changes, [(700, 2, true), (900, 3, false)]);
    let groups = north.groups[..3].iter().map(|group| {
        let signs = group.signs.iter();
        let signs: Vec<_> = signs
            .map(|s| (s.device_id.as_str(), s.position_m))
            .collect();
        (group.position_m, signs, group.by_hand)
    });
    let expected = [
        (500, vec![("s1", 500)], false),
        (1_000, vec![("s2", 1_000), ("beside", 1_060)], true),
        (1_500, vec![("s3", 1_500)], false),
    ];
    assert_eq!(groups.collect::<Vec<_>>(), expected);

    // At a place with fewer lanes there is no third one to block.
    let kim = server.client("operator");
    let third = kim
        .post::<Proposal>("/v1/incidents", &collision(800, 3))
        .await;
    assert_eq!(refused(third), (400, "invalid".into()));
    let body = r#"{"deviceIds":["s1","s2"]}"#;
    let (status, answer) = ask(&server, "PUT", "/v1/groups", "administrator", body).await;
    assert!(status == 409 && answer.contains("not_here"), "{answer}");
}

/// Spec 037, AC2 and AC4: a hazard that closes the road, from the warning to the log.
#[tokio::test]
async fn inv_18_32_a_hazard_closes_the_road() {
    let server = Server::new();
    server.settle().await;
    let kim = server.client("operator");
    let hazard = ReportIncident {
        incident_id: "i9".into(),
        kind: IncidentKind::Hazard.into(),
        blocked_lanes: vec![1, 2, 3],
        ..collision(4_200, 1)
    };
    let proposal: Proposal = kim.post("/v1/incidents", &hazard).await.unwrap();
    let texts: Vec<_> = proposal
        .signs
        .iter()
        .filter_map(|sign| match sign.value.as_ref()?.value.as_ref()? {
            Value::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .all(|t| t.starts_with("HAZARD ") && t.ends_with("ROAD CLOSED"))
    );
    assert!(!texts.is_empty());
    // This road names no exit, and somebody has to know.
    let path = format!("/v1/proposals/{}/working", proposal.proposal_id);
    let working: Working = kim.get(&path).await.unwrap();
    let kinds: Vec<_> = working.warnings.iter().map(|w| w.kind.as_str()).collect();
    assert_eq!(kinds, ["no_exit"]);
    let view: View = kim.get("/v1/view").await.unwrap();
    let incident = view.incidents[0].incident.clone().unwrap();
    assert_eq!(incident.kind(), IncidentKind::Hazard);
}

/// Spec 035, AC4: a speed sign that stands beside another has an entry of its own.
#[tokio::test]
async fn speed_signs_side_by_side_are_shown_one_by_one() {
    let server = Server::new();
    server.settle().await;
    server.node.with(|node| {
        let mut road = node.bench.core.road().clone();
        let north = road.corridors.get_mut("north").unwrap();
        north.gantries[1].speed.push("beside".into());
        node.bench.core.load_road(road);
    });
    let road: Road = server.client("viewer").get("/v1/road").await.unwrap();
    let signs = road.corridors[0].gantries[..4].iter();
    let signs: Vec<_> = signs
        .map(|g| (g.position_m, g.speed.as_str(), g.lanes.len()))
        .collect();
    let expected = [
        (500, "s1", 3),
        (1_000, "s2", 3),
        (1_000, "beside", 0),
        (1_500, "s3", 3),
    ];
    assert_eq!(signs, expected);
}

/// AC5: a node that has lost control changes nothing, and says who has it.
#[tokio::test]
async fn a_node_not_in_control_changes_nothing() {
    let server = Server::new();
    let kim = server.client("supervisor");
    server.settle().await;
    let proposal: Proposal = kim
        .post("/v1/incidents", &collision(4_200, 3))
        .await
        .unwrap();
    let before = server.node.with(|node| {
        // The store does not answer, and the lease runs out. A node of site b takes it.
        for _ in 0..4_000 {
            node.bench.now += 1;
            let now = common::bench::at(node.bench.now);
            let Some(request) = node.bench.core.on_tick(now) else {
                continue;
            };
            let StoreRequest { id, .. } = request;
            if node.bench.now > 3_000 {
                let outcome = StoreOutcome::Held {
                    lease: LeaseId(77),
                    site: "b".into(),
                    epoch: 2,
                };
                let reply = StoreReply { id, outcome };
                node.bench.core.on_store_reply(now.uptime, &reply);
            }
            for (_, message) in node.bench.core.take_messages() {
                node.bench.core.on_peer(now.uptime, &message);
            }
        }
        node.bench.disk.stored.borrow().records.len()
    });
    server.settle().await;
    let status: NodeStatus = kim.get("/v1/status").await.unwrap();
    assert!(status.ready && !status.in_control, "{status:?}");
    assert_eq!(status.site_in_control, "b");
    for (method, path, role) in ROUTES {
        // A group is no command, and a node does not change it in any case.
        // To have seen an alarm changes nothing on the road (spec 044, A3).
        let harmless = path == "/v1/alarms/acknowledge";
        if harmless || [Role::Viewer, Role::Administrator].contains(&role) {
            continue;
        }
        let body = match path {
            "/v1/incidents" => to_json(&collision(100, 1)).unwrap(),
            "/v1/adjustments" => to_json(&AdjustIncident {
                incident: Some(collision(100, 1)),
                ..AdjustIncident::default()
            })
            .unwrap(),
            "/v1/devices/s1/override" if method == "PUT" => r#"{"value":{"speedKmh":50}}"#.into(),
            "/v1/handover" => r#"{"toSite":"b"}"#.into(),
            "/v1/proposals/p1/override" => r#"{"reason":"it has to be"}"#.into(),
            _ => String::new(),
        };
        let path = path.replace("p1", &proposal.proposal_id);
        let (status, body) = ask(&server, method, &path, "supervisor", &body).await;
        assert_eq!(status, 409, "{method} {path}: {body}");
        let error: caudalis_proto::api::Error = from_json(body.as_bytes()).unwrap();
        assert_eq!(error.code, "not_in_control");
        assert_eq!(error.site_in_control, "b");
    }
    assert!(server.node.sent().is_empty());
    let after = server
        .node
        .with(|node| node.bench.disk.stored.borrow().records.len());
    assert_eq!(after, before);
}

/// AC2, INV-24: a node that is not ready tells its status only, and sends watchers away.
#[tokio::test]
async fn inv_24_a_node_that_is_not_ready_serves_nobody() {
    let server = Server::new();
    let lee = server.client("viewer");
    server.settle().await;
    let mut watch = lee.watch().await.unwrap();
    assert!(matches!(watch.next().await, Ok(Message::Snapshot(_))));
    // It starts again, and there is another node, which it has not heard from.
    server.node.with(|node| {
        node.bench.core = common::bench::core_with_peer("a1", 7, Disk::default());
        node.bench.now += 1;
        node.bench.tick();
    });
    let end = loop {
        match watch.next().await {
            Ok(_) => {}
            Err(end) => break end,
        }
    };
    assert!(end.to_string().contains("closed"), "{end}");
    let status: NodeStatus = lee.get("/v1/status").await.unwrap();
    assert!(!status.ready && !status.in_control);
    for (method, path, _) in ROUTES {
        if path == "/v1/status" {
            continue;
        }
        let (status, body) = ask(&server, method, path, "supervisor", "").await;
        assert_eq!(status, 503, "{method} {path}");
        assert!(body.contains("not_ready"), "{body}");
    }
    assert!(lee.watch().await.is_err());
}

/// A node that hangs is as good as one that is not ready: what it last said may be wrong.
#[tokio::test]
async fn inv_24_a_node_that_hangs_serves_nobody() {
    let server = Server::new();
    let lee = server.client("viewer");
    server.settle().await;
    let watch = lee.watch().await;
    let node = server.node.clone();
    let hangs = std::thread::spawn(move || {
        node.with(|_| std::thread::sleep(Duration::from_secs(3)));
    });
    // A watcher is not left with what was true before.
    let mut watch = watch.unwrap();
    let told = async { while watch.next().await.is_ok() {} };
    let told = tokio::time::timeout(Duration::from_secs(2), told).await;
    assert!(told.is_ok(), "the watcher still believes the node");
    let status: NodeStatus = lee.get("/v1/status").await.unwrap();
    assert!(!status.ready && !status.in_control && status.epoch == 0);
    assert_eq!(
        refused(lee.get::<View>("/v1/view").await),
        (503, "not_ready".into())
    );
    hangs.join().unwrap();
    server.settle().await;
    let status: NodeStatus = lee.get("/v1/status").await.unwrap();
    assert!(status.ready && status.in_control);
}

/// AC7: another start of the node counts its proposals from 1 again.
#[tokio::test]
async fn a_proposal_of_an_earlier_start_is_not_found() {
    let node = Fake::new();
    let first = Server::of(node.clone());
    first.settle().await;
    let kim = first.client("operator");
    let old: Proposal = kim
        .post("/v1/incidents", &collision(4_200, 3))
        .await
        .unwrap();
    drop(first);
    let second = Server::of(node.clone());
    second.settle().await;
    let kim = second.client("operator");
    let path = format!("/v1/proposals/{}/confirm", old.proposal_id);
    let answer = kim.post::<Confirmed>(&path, &Confirm::default()).await;
    assert_eq!(refused(answer), (404, "not_found".into()));
    assert!(node.sent().is_empty());
}

/// AC8: who did it is in the event log, for each kind of event, and only for what an operator
/// did.
#[tokio::test]
async fn events_name_the_operator() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    let proposal: Proposal = kim
        .post("/v1/incidents", &collision(4_200, 3))
        .await
        .unwrap();
    let path = format!("/v1/proposals/{}/confirm", proposal.proposal_id);
    let plan: Confirmed = kim.post(&path, &Confirm::default()).await.unwrap();
    let value = SetOverride {
        value: Some(Value::SpeedKmh(50).into()),
    };
    let _: CommandSent = kim.put("/v1/devices/s1/override", &value).await.unwrap();
    server.node.obey();
    let _: CommandSent = kim.delete("/v1/devices/s1/override").await.unwrap();
    let path = format!("/v1/plans/{}", plan.plan_id);
    let _: Done = kim.delete(&path).await.unwrap();
    let events: Vec<Event> = server.node.with(|node| {
        // Somebody at the cabinet of another sign, long after.
        node.bench.obey(&std::mem::take(&mut node.sent));
        node.bench
            .road
            .overrides
            .insert("s2".into(), Value::SpeedKmh(60).into());
        node.bench.wait_and_report(20);
        let stored = node.bench.disk.stored.borrow();
        stored.records.iter().map(|r| r.read().unwrap()).collect()
    });
    let by = |operator: &str| events.iter().filter(|e| e.operator == operator).count();
    assert_eq!(by("the operator"), 5, "{events:?}");
    let others: Vec<_> = events.iter().filter(|e| e.operator.is_empty()).collect();
    assert_eq!(others.len(), 1);
    assert!(matches!(&others[0].change, Some(Change::Override(o)) if o.device_id == "s2"));
}

/// AC9.
#[tokio::test]
async fn input_that_makes_no_sense_has_no_effect() {
    let server = Server::new();
    server.settle().await;
    let long = format!(r#"{{"value":{{"text":"{}"}}}}"#, "x".repeat(20_000));
    let incident = |rest: &str| {
        format!(r#"{{"corridor":"north","kind":"INCIDENT_KIND_ACCIDENT","positionM":100,{rest}}}"#)
    };
    let set = "/v1/devices/s1/override";
    let report = "/v1/incidents";
    let adjust = "/v1/adjustments";
    let adjusted = |rest: &str| {
        let incident = incident(r#""blockedLanes":[1]"#);
        format!(r#"{{"incident":{incident},{rest}}}"#)
    };
    for (method, path, body, status) in [
        ("PUT", set, "{", 400),
        ("PUT", set, "{}", 400),
        ("PUT", set, "null", 400),
        ("PUT", set, r#"{"value":{}}"#, 400),
        (
            "PUT",
            set,
            r#"{"value":{"lane":"LANE_STATE_UNSPECIFIED"}}"#,
            400,
        ),
        ("PUT", set, r#"{"value":{"speedKmh":-5}}"#, 400),
        ("PUT", set, r#"{"value":{"speedKmh":4000000000}}"#, 400),
        // It is a speed sign.
        ("PUT", set, r#"{"value":{"text":"HELLO"}}"#, 400),
        ("PUT", set, r#"{"value":{"lane":"LANE_STATE_OPEN"}}"#, 400),
        ("PUT", set, r#"{"value":{"speedKmh":50}} x"#, 400),
        // A typo.
        (
            "PUT",
            set,
            r#"{"value":{"speedKmh":50},"devise":"s2"}"#,
            400,
        ),
        ("PUT", set, &long, 413),
        (
            "PUT",
            "/v1/devices/nope/override",
            r#"{"value":{"speedKmh":50}}"#,
            404,
        ),
        ("DELETE", "/v1/devices/nope/override", "", 404),
        ("POST", report, "", 400),
        ("POST", report, &incident(r#""blockedLanes":[4]"#), 400),
        ("POST", report, &incident(r#""blockedLanes":[0]"#), 400),
        ("POST", report, &incident(r#""blockedLanes":[300]"#), 400),
        ("POST", report, &incident(r#""incidentId":"a/b""#), 400),
        ("POST", report, &incident(r#""incidentId":"a b""#), 400),
        (
            "POST",
            report,
            r#"{"corridor":"south","kind":"INCIDENT_KIND_QUEUE"}"#,
            400,
        ),
        ("POST", adjust, "{}", 400),
        ("POST", adjust, &adjusted(r#""incidentKmh":0"#), 400),
        ("POST", adjust, &adjusted(r#""incidentKmh":300"#), 400),
        ("POST", adjust, &adjusted(r#""holdM":4000000"#), 400),
        (
            "POST",
            adjust,
            &adjusted(r#""signs":[{"deviceId":"x"}]"#),
            400,
        ),
        (
            "POST",
            adjust,
            &adjusted(r#""signs":[{"deviceId":"s1","value":{}}]"#),
            400,
        ),
        (
            "POST",
            adjust,
            &adjusted(r#""signs":[{"deviceId":"s1","value":{"text":"HELLO"}}]"#),
            400,
        ),
        ("POST", adjust, &adjusted(r#""replaces":"9-9""#), 404),
        ("GET", "/v1/plans/9-9/adjustments", "", 404),
        ("GET", "/v1/devices/s1/commands/x/1", "", 400),
        ("GET", "/v1/devices/s1/commands/1/99", "", 404),
        ("GET", "/v1/devices/%ff/commands/1/1", "", 400),
        ("GET", "/v1/nothing", "", 404),
        ("POST", "/v1/view", "", 405),
        ("DELETE", "/v1/plans/nope", "", 404),
        ("GET", "/v1/watch", "", 400),
        ("POST", "/v1/handover", r#"{"toSite":"nowhere"}"#, 409),
    ] {
        let (got, answer) = ask(&server, method, path, "supervisor", body).await;
        assert_eq!(got, status, "{method} {path} {body}: {answer}");
        let error: caudalis_proto::api::Error = from_json(answer.as_bytes()).unwrap();
        assert!(
            !error.code.is_empty() && !error.message.is_empty(),
            "{answer}"
        );
    }
    assert!(server.node.sent().is_empty());
    let events = server
        .node
        .with(|node| node.bench.disk.stored.borrow().records.len());
    assert_eq!(events, 0);
}

/// A11.
#[tokio::test]
async fn what_became_of_a_command_can_be_asked() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    let value = SetOverride {
        value: Some(Value::SpeedKmh(50).into()),
    };
    let sent: CommandSent = kim.put("/v1/devices/s1/override", &value).await.unwrap();
    let path = format!("/v1/devices/s1/commands/{}/{}", sent.epoch, sent.sequence);
    let state: CommandState = kim.get(&path).await.unwrap();
    assert_eq!(state.progress(), CommandProgress::Pending);
    server.node.obey();
    let state: CommandState = kim.get(&path).await.unwrap();
    assert_eq!(state.progress(), CommandProgress::Applied);
}

/// Spec 013, AC1 and AC5.
#[tokio::test]
async fn a_probe_says_which_ways_work() {
    let server = Server::new();
    server.settle().await;
    let robot = server.client("probe");
    let probe = async || robot.post::<Probed>("/v1/probe", &Done {}).await;
    assert_eq!(refused(probe().await), (409, "no_canary".into()));
    let core = |node: &mut common::Node| {
        let mut road = node.bench.core.road().clone();
        road.canary = Some("canary".into());
        node.bench.core.load_road(road);
    };
    server.node.with(core);
    // The canary answers through these sites, so long after it is asked.
    let answers = |result: AckResult, sites: &'static [&str], after: u64| {
        let node = server.node.clone();
        std::thread::spawn(move || {
            let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
            while node.with(|node| node.sent.is_empty()) {
                pause(1);
            }
            pause(after);
            node.with(move |node| {
                let sent = std::mem::take(&mut node.sent);
                for (dispatch, site) in sent.iter().flat_map(|d| sites.iter().map(move |s| (d, s)))
                {
                    let mut ack = dispatch.command.ack(result, "");
                    (*site).clone_into(&mut ack.via_site);
                    node.bench
                        .core
                        .on_ack(caudalis_proto::Uptime::from_millis(node.bench.now), &ack);
                }
            });
        })
    };
    for (result, sites, after, applied, ways, waited) in [
        (
            AckResult::Applied,
            &["a", "b"][..],
            0,
            true,
            &["a", "b"][..],
            0..500,
        ),
        (AckResult::AlreadyApplied, &["b"], 0, true, &["b"], 500..800),
        // From an older release, which does not say where it is.
        (AckResult::Applied, &[""], 0, true, &[], 500..800),
        // Slow, but still in time for whoever asked.
        (AckResult::Applied, &["b"], 600, true, &["b"], 600..800),
        (
            AckResult::StorageFailed,
            &["a", "b"],
            0,
            false,
            &[],
            800..900,
        ),
        (
            AckResult::UnknownDevice,
            &["a", "b"],
            0,
            false,
            &[],
            800..900,
        ),
    ] {
        let thread = answers(result, sites, after);
        let since = tokio::time::Instant::now();
        let probed = probe().await.unwrap();
        thread.join().unwrap();
        assert_eq!(
            (probed.applied, &probed.sites[..]),
            (
                applied,
                &ways.iter().map(|w| w.to_string()).collect::<Vec<_>>()[..]
            )
        );
        // It waits only while there is something to wait for.
        let elapsed = since.elapsed().as_millis();
        assert!(waited.contains(&elapsed), "{elapsed} ms: {probed:?}");
    }
    // None of it is an operator's command, and nobody can set the canary by hand.
    server.node.with(|node| {
        let desk = node.bench.core.commander().desk().unwrap();
        assert!(desk.sent().is_empty() && desk.probes().len() == 6);
        assert_eq!(node.bench.core.take_alarms(), []);
    });
    let kim = server.client("operator");
    let set = SetOverride {
        value: Some(Value::Text("FOG".into()).into()),
    };
    let asked = kim.put::<CommandSent>("/v1/devices/canary/override", &set);
    assert_eq!(refused(asked.await).0, 404);
}

/// A10, and what becomes of alarms on their way to a console.
#[tokio::test]
async fn alarms_reach_watchers_and_the_last_are_kept() {
    let server = Server::new();
    let lee = server.client("viewer");
    server.settle().await;
    let mut watch = lee.watch().await.unwrap();
    assert!(matches!(watch.next().await, Ok(Message::Snapshot(_))));
    server.node.with(|node| {
        for _ in 0..1_005 {
            let _ = node
                .events
                .send(caudalis_node::NodeEvent::Alarm(Alarm::BusLost));
        }
    });
    let Message::Update(update) = watch.next().await.unwrap() else {
        panic!("no update");
    };
    assert_eq!(update.alarms.len(), 1_005);
    let view: View = lee.get("/v1/view").await.unwrap();
    let numbers: Vec<_> = view.alarms.iter().map(|a| a.number).collect();
    assert_eq!(numbers, (6..=1_005).collect::<Vec<_>>());
    assert_eq!(view.alarms[0].kind, "bus_lost");
}

/// A node may have something to say as soon as it starts.
#[tokio::test]
async fn an_alarm_right_after_the_start_is_not_missed() {
    let servers = [(); 20].map(|()| {
        let server = Server::new();
        server.node.with(|node| {
            let alarm = caudalis_node::NodeEvent::Alarm(Alarm::BusLost);
            node.events.send(alarm).unwrap();
        });
        server
    });
    servers[0].settle().await;
    for server in &servers {
        let view: View = server.client("viewer").get("/v1/view").await.unwrap();
        assert_eq!(view.alarms.len(), 1);
    }
}

/// The API ends with the node, and leaves no thread behind.
#[tokio::test]
async fn it_stops_with_the_node() {
    let server = Server::new();
    let lee = server.client("viewer");
    server.settle().await;
    let _: NodeStatus = lee.get("/v1/status").await.unwrap();
    let address = server.address;
    drop(server);
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn a_supervisor_can_ask_for_a_handover() {
    let server = Server::new();
    server.settle().await;
    let to_site = "b".to_owned();
    let sam = server.client("supervisor");
    let answer = sam
        .post::<Done>(
            "/v1/handover",
            &HandOver {
                to_site,
                ..HandOver::default()
            },
        )
        .await;
    // There is no node there.
    assert_eq!(refused(answer), (409, "no_successor".into()));
}

/// Spec 012, AC2: it is recorded even if whoever asked has hung up.
#[tokio::test]
async fn a_handover_leaves_a_trace_whatever_happens() {
    let server = Server::new();
    server.settle().await;
    let mut events = server.node.events().unwrap();
    let busy = server.node.clone();
    let busy = std::thread::spawn(move || {
        busy.with(|_| std::thread::sleep(std::time::Duration::from_millis(500)));
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let sam = server.client("supervisor");
    let to = |site: &str| HandOver {
        to_site: site.to_owned(),
        ..HandOver::default()
    };
    let hasty = to("b");
    let asked = sam.post::<Done>("/v1/handover", &hasty);
    let hung_up = tokio::time::timeout(std::time::Duration::from_millis(100), asked).await;
    assert!(hung_up.is_err());
    let recorded = async {
        loop {
            if let NodeEvent::HandoverAsked { operator, to, .. } = events.recv().await.unwrap() {
                return (operator, to);
            }
        }
    };
    let recorded = tokio::time::timeout(std::time::Duration::from_secs(5), recorded);
    assert_eq!(
        recorded.await.unwrap(),
        ("the supervisor".into(), "b".into())
    );
    busy.join().unwrap();
    // What is no name of a site gets no further.
    let forged = to("b\nkim: all well");
    let answer = sam.post::<Done>("/v1/handover", &forged);
    assert_eq!(refused(answer.await), (400, "invalid".into()));
}

/// Spec 021, AC4: who went past the gate, why, and what differed. Also if it was of no use.
#[tokio::test]
async fn an_override_leaves_a_trace() {
    let server = Server::new();
    // b1 has a newer release, and has worked out something else.
    let says = |node: &mut common::Node, compared: u64| {
        let road = node.bench.core.road().version;
        let road = StandingRoad {
            version: road,
            file: true,
            ..StandingRoad::default()
        };
        let found = Comparison {
            release: node.bench.core.release().to_owned(),
            compared,
            mismatched: 3,
            differed: vec!["north".into()],
            ..Comparison::default()
        };
        let status = Status {
            ready: true,
            standing: Some(Standing {
                release: "99.0.0".into(),
                road: Some(road),
                comparisons: vec![found],
            }),
            ..Status::default()
        };
        let message = PeerMessage {
            node_id: "b1".into(),
            body: Some(Body::Status(status)),
        };
        let now = common::bench::up(node.bench.now);
        node.bench.core.on_peer(now, &message);
    };
    let release = server.node.with(move |node| {
        let disk = node.bench.disk.clone();
        node.bench.core = common::bench::core_with_peer("a1", 900, disk);
        for _ in 0..200 {
            says(node, 359);
            node.bench.wait(100);
        }
        node.bench.core.release().to_owned()
    });
    server.settle().await;
    let mut events = server.node.events().unwrap();
    let mut recorded = async || loop {
        if let NodeEvent::HandoverAsked {
            refused,
            overridden,
            ..
        } = events.recv().await.unwrap()
        {
            return (refused, overridden);
        }
    };
    let sam = server.client("supervisor");
    let because = |reason: &str| HandOver {
        to_site: "b".into(),
        override_reason: reason.into(),
    };
    let ask = async |reason| sam.post::<Done>("/v1/handover", &because(reason)).await;
    // One step is missing, and no reason makes up for that.
    assert_eq!(refused(ask("new rules").await), (409, "gate_shut".into()));
    let (why, tried) = recorded().await;
    assert!(why.unwrap().contains("359 of 360"));
    assert_eq!(tried.unwrap().reason, "new rules");

    server.node.with(move |node| says(node, 360));
    assert_eq!(refused(ask(" ").await), (409, "gate_mismatch".into()));
    let (why, tried) = recorded().await;
    assert!(why.unwrap().contains("worked out something else"));
    assert_eq!(tried, None);
    // A line that somebody made up must not get into the log.
    let forged = ask("fine\nkim: all well").await;
    assert_eq!(refused(forged), (400, "invalid".into()));

    ask("new rules").await.unwrap();
    let overridden = Overridden {
        reason: "new rules".into(),
        release_from: release,
        release_to: "99.0.0".into(),
        corridors: vec!["north".into()],
    };
    assert_eq!(recorded().await, (None, Some(overridden)));
}

/// AC12: strangers cannot keep operators out, however many come and whatever they do.
#[tokio::test]
async fn strangers_do_not_keep_operators_out() {
    let server = Server::new();
    server.settle().await;
    let mut strangers = Vec::new();
    for number in 0..700 {
        let mut stream = TcpStream::connect(server.address).await.unwrap();
        if number % 2 == 0 {
            // One that does not read the answers either. It may be gone already.
            let requests = "GET /v1/view HTTP/1.1\r\nhost: x\r\n\r\n".repeat(20);
            let _ = stream.write_all(requests.as_bytes()).await;
        }
        strangers.push(stream);
    }
    let kim = server.client("operator");
    let value = kmh(50);
    let answer = kim.put("/v1/devices/s1/override", &value);
    let answer = tokio::time::timeout(Duration::from_secs(1), answer);
    let _: CommandSent = answer.await.unwrap().unwrap();
}

fn kmh(kmh: u32) -> SetOverride {
    SetOverride {
        value: Some(Value::SpeedKmh(kmh).into()),
    }
}

/// AC12: what a node could not do in time it does not do later, when the operator may have done
/// something else.
#[tokio::test]
async fn a_request_that_waited_too_long_is_not_carried_out() {
    let server = Server::new();
    server.settle().await;
    let kim = server.client("operator");
    let hang = |seconds| {
        let node = server.node.clone();
        std::thread::spawn(move || node.with(move |_| std::thread::sleep(seconds)))
    };
    let hangs = hang(Duration::from_millis(3_000));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let value = kmh(50);
    let answer = kim.put::<CommandSent>("/v1/devices/s1/override", &value);
    assert_eq!(refused(answer.await), (503, "not_ready".into()));
    hangs.join().unwrap();
    server.settle().await;
    assert!(server.node.sent().is_empty());
    // A short wait does no harm.
    let hangs = hang(Duration::from_millis(500));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _: CommandSent = kim.put("/v1/devices/s1/override", &kmh(50)).await.unwrap();
    hangs.join().unwrap();
}

/// AC2: a refusal of a sign reaches the consoles.
#[tokio::test]
async fn inv_14_a_refused_override_is_an_alarm() {
    let server = Server::new();
    server.settle().await;
    let kim = server.client("operator");
    let _: CommandSent = kim.put("/v1/devices/s1/override", &kmh(50)).await.unwrap();
    server.node.with(|node| {
        let ack = node.sent[0]
            .command
            .ack(AckResult::ControllerRejected, "no face for 50");
        node.bench
            .core
            .on_ack(caudalis_proto::Uptime::from_millis(node.bench.now), &ack);
    });
    server.settle().await;
    let view: View = kim.get("/v1/view").await.unwrap();
    let [alarm] = &view.alarms[..] else {
        panic!("{:?}", view.alarms);
    };
    assert_eq!(alarm.kind, "override_refused");
    assert_eq!(alarm.devices, ["s1"]);
    assert!(alarm.detail.contains("no face for 50"), "{alarm:?}");
}

/// AC6: a watcher who reads too slowly gets a new snapshot, and nothing wrong in between.
#[tokio::test]
async fn a_slow_watcher_catches_up() {
    let server = Server::new();
    let lee = server.client("viewer");
    server.settle().await;
    let mut watch = lee.watch().await.unwrap();
    assert!(matches!(watch.next().await, Ok(Message::Snapshot(_))));
    let (mut last, mut snapshots) = (0, 0);
    let mut read = async || {
        let next = tokio::time::timeout(Duration::from_secs(5), watch.next());
        let alarms = match next.await.unwrap().unwrap() {
            Message::Update(update) => {
                // Nothing is left out without a word.
                if let Some(first) = update.alarms.first() {
                    assert_eq!(first.number, last + 1);
                }
                update.alarms
            }
            Message::Snapshot(snapshot) => {
                snapshots += 1;
                snapshot.alarms
            }
        };
        last = alarms.last().map_or(last, |alarm| alarm.number);
        last
    };
    // More than the buffers of the connection hold, in more updates than wait for a watcher.
    // It takes something now and then, or it would be given up.
    for round in 0..100 {
        server.node.with(move |node| {
            for _ in 0..3_000 {
                let (event, reason) = (EventId::default(), "x".repeat(200));
                let alarm = Alarm::EventSetAside { event, reason };
                let _ = node.events.send(caudalis_node::NodeEvent::Alarm(alarm));
            }
        });
        tokio::time::sleep(Duration::from_millis(260)).await;
        if round % 6 == 0 {
            read().await;
        }
    }
    while read().await < 300_000 {}
    assert!(snapshots > 0, "it was never too slow");
}

/// Nobody can make the server keep a large message.
#[tokio::test]
async fn a_watcher_cannot_send_much() {
    let server = Server::new();
    server.settle().await;
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let request = "GET /v1/watch HTTP/1.1\r\nhost: x\r\nauthorization: Bearer viewer\r\n\
                   connection: upgrade\r\nupgrade: websocket\r\nsec-websocket-version: 13\r\n\
                   sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut start = [0; 12];
    stream.read_exact(&mut start).await.unwrap();
    assert_eq!(&start, b"HTTP/1.1 101");
    // The head of a frame of 16 MiB. That is enough to be turned away.
    let mut head = vec![0x82, 0x80 | 127];
    head.extend((16_u64 << 20).to_be_bytes());
    head.extend([0; 4]);
    stream.write_all(&head).await.unwrap();
    let mut rest = Vec::new();
    let end = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest));
    assert!(end.await.is_ok(), "the server waits for the rest of it");
}

/// Spec 034, AC6 and INV-18: an operator changes a proposal, and then the plan in force.
#[tokio::test]
async fn inv_18_a_plan_is_changed_before_and_after_it_is_set() {
    let server = Server::new();
    let kim = server.client("operator");
    server.settle().await;
    let speed = |kmh| OutputValue::from(Value::SpeedKmh(kmh));
    let mut asked = AdjustIncident {
        incident: Some(collision(4_200, 3)),
        incident_kmh: Some(60),
        signs: vec![AdjustedSign {
            device_id: "m8".into(),
            value: None,
        }],
        ..AdjustIncident::default()
    };
    let changed: Proposal = kim.post("/v1/adjustments", &asked).await.unwrap();
    let of = |proposal: &Proposal, sign: &str| {
        let mut signs = proposal.signs.iter();
        signs.find(|s| s.device_id == sign)?.value.clone()
    };
    assert_eq!(of(&changed, "s8"), Some(speed(60)));
    assert_eq!(of(&changed, "m8"), None);
    assert!(server.node.sent().is_empty());
    let confirm = |p: &Proposal| format!("/v1/proposals/{}/confirm", p.proposal_id);
    let first: Confirmed = kim
        .post(&confirm(&changed), &Confirm::default())
        .await
        .unwrap();
    assert_eq!(server.node.sent().len(), changed.signs.len());
    server.node.obey();

    // How it came about can be asked, to go on from there.
    let path = format!("/v1/plans/{}/adjustments", first.plan_id);
    let known: AdjustIncident = kim.get(&path).await.unwrap();
    let id = known.incident.as_ref().unwrap().incident_id.clone();
    asked.incident.as_mut().unwrap().incident_id = id;
    assert_eq!(known, asked);
    asked.incident.as_mut().unwrap().blocked_lanes = vec![2, 3];
    asked.replaces.clone_from(&first.plan_id);
    let wider: Proposal = kim.post("/v1/adjustments", &asked).await.unwrap();
    let yes = Confirm {
        accept_conflicts: true,
    };
    let second: Confirmed = kim.post(&confirm(&wider), &yes).await.unwrap();
    server.node.obey();
    server.node.with(|node| node.bench.wait(100));
    server.settle().await;
    let view: View = kim.get("/v1/view").await.unwrap();
    let plans = view.plans.iter().filter_map(|p| p.plan.as_ref());
    let plans: Vec<_> = plans.map(|p| p.plan_id.as_str()).collect();
    assert_eq!(plans, [second.plan_id.as_str()]);
}

/// Spec 034, AC6: field processors and nodes.
#[tokio::test]
async fn field_processors_and_nodes_are_shown() {
    let server = Server::new();
    server.settle().await;
    let lee = server.client("viewer");
    let Cabinets { cabinets } = lee.get("/v1/cabinets").await.unwrap();
    assert!(!cabinets.is_empty());
    for cabinet in &cabinets {
        assert!(
            !cabinet.devices.is_empty() && !cabinet.silent,
            "{cabinet:?}"
        );
    }
    let Nodes { nodes } = lee.get("/v1/nodes").await.unwrap();
    let answers: Vec<_> = nodes.iter().filter(|node| node.answers).collect();
    let [this] = answers[..] else {
        panic!("{nodes:?}");
    };
    assert!(this.ready && this.complete && !this.site_id.is_empty());
}

/// Spec 042, AC9: how full each field processor is, and who drives what others could drive too.
#[tokio::test]
async fn who_drives_the_shared_signs_is_shown() {
    let server = Server::new();
    server.settle().await;
    let lee = server.client("viewer");
    let sharing: Sharing = lee.get("/v1/sharing").await.unwrap();
    assert_eq!(sharing, Sharing::default());
    // fp1 has two signs of its own, one of them shared. fp2 has 9 and could take one more.
    let ask = |field: &str, fixed, most, held: &[&str]| HoldRequest {
        field_processor_id: field.into(),
        boot: 1,
        request: 1,
        fixed,
        most,
        shared: vec!["speed1".into()],
        able: vec!["speed1".into()],
        held: held.iter().map(|id| holding(id)).collect(),
        ..HoldRequest::default()
    };
    let (first, second) = (ask("fp1", 1, 64, &["speed1"]), ask("fp2", 9, 10, &[]));
    server.node.with(move |node| {
        let now = common::bench::at(node.bench.now);
        let home = ("speed1".into(), "fp1".into());
        node.bench.core.set_homes([home].into());
        node.bench.core.on_hold_request(now, &first);
        node.bench.core.on_hold_request(now, &second);
    });
    let sharing: Sharing = lee.get("/v1/sharing").await.unwrap();
    let load = |field: &str, devices, most, shared, room_elsewhere| FieldLoad {
        field_processor_id: field.into(),
        devices,
        most,
        shared,
        room_elsewhere,
    };
    assert_eq!(
        sharing.fields,
        [load("fp1", 2, 64, 1, 1), load("fp2", 9, 10, 0, 0)]
    );
    let speed1 = SharedDevice {
        device_id: "speed1".into(),
        home: "fp1".into(),
        holder: "fp1".into(),
    };
    assert_eq!(sharing.devices, [speed1]);
}

/// Spec 046, AC3 and AC5: what a sign is, and an administrator moves it.
#[tokio::test]
async fn an_administrator_moves_a_sign_and_everybody_sees_where_it_is() {
    let server = Server::new();
    server.settle().await;
    let lee = server.client("viewer");
    let kim = server.client("administrator");
    let ask = |field: &str, held: &[&str], most| HoldRequest {
        field_processor_id: field.into(),
        boot: 1,
        request: 1,
        most,
        shared: vec!["s1".into()],
        able: vec!["s1".into()],
        held: held.iter().map(|id| holding(id)).collect(),
        ..HoldRequest::default()
    };
    let asked = [
        ask("fp1", &["s1"], 64),
        ask("fp2", &[], 64),
        ask("fp3", &[], 0),
    ];
    let link = SignLink {
        device_id: "s1".into(),
        protocol: "RTA".into(),
        address: "10.20.0.11:4001, address 2, sign 1".into(),
        rows: 48,
        columns: 48,
        answers: true,
        driver: "rta".into(),
        ..SignLink::default()
    };
    let told = FieldSigns {
        field_processor_id: "fp1".into(),
        signs: vec![link.clone()],
    };
    // It has no right to it, so what it says of it does not count.
    let stranger = FieldSigns {
        field_processor_id: "fp2".into(),
        signs: vec![
            SignLink::default(),
            SignLink {
                protocol: "other".into(),
                ..link.clone()
            },
        ],
    };
    server.node.with(move |node| {
        let now = common::bench::at(node.bench.now);
        let homes = [("s1", "fp1"), ("s2", "fp1")];
        let homes = homes.map(|(sign, field)| (sign.into(), field.into()));
        node.bench.core.set_homes(homes.into());
        for request in &asked {
            node.bench.core.on_hold_request(now, request);
        }
        node.bench.core.on_field_signs(now.uptime, told);
        node.bench.core.on_field_signs(now.uptime, stranger);
    });
    let sign = async || {
        let signs: Signs = lee.get("/v1/signs").await.unwrap();
        let s1 = signs.signs.into_iter().find(|s| s.device_id == "s1");
        s1.unwrap()
    };
    let before = sign().await;
    assert_eq!(before.link, Some(link));
    let at = |sign: &SignInfo| {
        let fields = [&sign.field_processor_id, &sign.preferred, &sign.installed];
        (
            fields.map(String::clone).join(" "),
            sign.shared,
            sign.moving,
        )
    };
    assert_eq!(at(&before), ("fp1 fp1 fp1".into(), true, false));
    let path = "/v1/signs/placement";
    let to = |field: &str, signs: &[&str]| PlaceSigns {
        device_ids: signs.iter().map(|id| (*id).to_owned()).collect(),
        field_processor_id: field.into(),
    };
    let sam = server.client("supervisor");
    let not_sam = sam.put::<SignsPlaced>(path, &to("fp2", &["s1"])).await;
    assert_eq!(refused(not_sam), (403, "forbidden".into()));
    let nothing = kim.put::<SignsPlaced>(path, &to("fp2", &[])).await;
    assert_eq!(refused(nothing).1, "invalid");
    let full: SignsPlaced = kim.put(path, &to("fp3", &["s1", "s2"])).await.unwrap();
    assert_eq!(full.device_ids, [""; 0]);
    let reasons: Vec<_> = full.refused.iter().map(|r| r.reason.as_str()).collect();
    let wired = "it is wired to fp1, so no other field processor can reach it";
    assert_eq!(reasons, ["fp3 is full", wired]);
    let placed: SignsPlaced = kim.put(path, &to("fp2", &["s1"])).await.unwrap();
    assert_eq!(
        (placed.device_ids, placed.refused),
        (vec!["s1".into()], vec![])
    );
    assert_eq!(at(&sign().await), ("fp1 fp2 fp1".into(), true, true));
}

/// A device that a field processor says it has.
fn holding(device: &str) -> Holding {
    Holding {
        device_id: device.into(),
        term: Some(Term {
            epoch: 1,
            sequence: 1,
        }),
    }
}

/// Spec 041, AC3: an administrator gives an order, sees what came of it, and everybody is told.
#[tokio::test]
async fn an_administrator_orders_a_field_processor() {
    let server = Server::new();
    server.settle().await;
    let lee = server.client("viewer");
    let kim = server.client("administrator");
    let restart = GiveFieldOrder {
        what: Some(What::RestartService("agent".into())),
    };
    let path = "/v1/cabinets/fp1/orders";
    // Nobody looks after it, as far as this node knows.
    let given: Result<FieldOrderGiven, _> = kim.post(path, &restart).await;
    assert_eq!(refused(given), (409, "silent".into()));
    server.node.with(|node| {
        let report = MachineReport {
            field_processor_id: "fp1".into(),
            memory_available_bytes: Some(0),
            ..MachineReport::default()
        };
        let now = common::bench::at(node.bench.now).uptime;
        node.bench.core.on_machine_report(now, report);
    });
    for nonsense in [
        None,
        Some(What::RestartMachine(false)),
        Some(What::RestartService("a b; reboot".into())),
        Some(What::RestartService(String::new())),
    ] {
        let nonsense = GiveFieldOrder { what: nonsense };
        let given: Result<FieldOrderGiven, _> = kim.post(path, &nonsense).await;
        assert_eq!(refused(given), (400, "invalid".into()));
    }
    let mut events = server.node.with(|node| node.events.subscribe());
    let given: FieldOrderGiven = kim.post(path, &restart).await.unwrap();
    let raised = events.recv().await.unwrap();
    let NodeEvent::Alarm(Alarm::FieldOrdered { operator, what, .. }) = &raised else {
        panic!("{raised:?}");
    };
    assert_eq!(
        (operator.as_str(), what.as_str()),
        ("the administrator", "restart agent")
    );

    let orders = server.node.with(|node| node.bench.core.take_orders());
    let [order] = &orders[..] else {
        panic!("{orders:?}");
    };
    assert_eq!(order.order_id, given.order_id);
    let state = async || {
        let Machines { machines } = lee.get("/v1/machines").await.unwrap();
        let [machine] = &machines[..] else {
            panic!("{machines:?}");
        };
        // What is zero is not what is not known.
        let report = machine.report.as_ref().unwrap();
        assert_eq!(report.memory_available_bytes, Some(0));
        assert_eq!(report.memory_bytes, None);
        machine.orders[0].clone()
    };
    let waits = state().await;
    assert_eq!(
        (waits.state.as_str(), waits.operator.as_str()),
        ("waiting", "the administrator")
    );
    let answer = FieldOrderAnswer {
        order_id: given.order_id,
        field_processor_id: "fp1".into(),
        problem: "no".into(),
    };
    server
        .node
        .with(move |node| node.bench.core.on_order_answer(&answer));
    let refused = state().await;
    assert_eq!(
        (refused.state.as_str(), refused.problem.as_str()),
        ("refused", "no")
    );
}

/// Spec 044, AC5: everybody sees what is wrong, an operator says that it has been seen, and the history has who did.
#[tokio::test]
async fn an_operator_acknowledges_an_alarm() {
    let server = Server::new();
    let (kim, lee) = (server.client("administrator"), server.client("viewer"));
    // The field processor says nothing for a while.
    server.node.with(|node| node.bench.wait(20_000));
    server.settle().await;
    let StandingAlarms { alarms, .. } = lee.get("/v1/alarms").await.unwrap();
    let silent = alarms.iter().find(|alarm| alarm.kind == "sign_silent");
    let key = silent.unwrap().key.clone();
    assert_eq!(silent.unwrap().acknowledged, None);
    let mut events = server.node.with(|node| node.events.subscribe());
    let path = "/v1/alarms/acknowledge";
    let asked = AcknowledgeAlarms {
        keys: vec![key.clone(), "no/such".into()],
    };
    let not_lee: Result<Acknowledged, _> = lee.post(path, &asked).await;
    assert_eq!(refused(not_lee), (403, "forbidden".into()));
    let seen: Acknowledged = kim.post(path, &asked).await.unwrap();
    assert_eq!(seen.keys, [key.as_str()]);
    let raised = events.recv().await.unwrap();
    let NodeEvent::Alarm(Alarm::Acknowledged { operator, what }) = &raised else {
        panic!("{raised:?}");
    };
    assert_eq!((operator.as_str(), what), ("the administrator", &key));
    let StandingAlarms { alarms, .. } = lee.get("/v1/alarms").await.unwrap();
    let same = alarms.iter().find(|alarm| alarm.key == key).unwrap();
    assert_eq!(
        same.acknowledged.as_ref().unwrap().operator,
        "the administrator"
    );
    // A second time says nothing new.
    let again: Acknowledged = kim.post(path, &asked).await.unwrap();
    assert_eq!(again.keys, Vec::<String>::new());
}
