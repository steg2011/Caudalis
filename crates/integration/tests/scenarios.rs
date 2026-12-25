//! Spec 005: outages of a whole installation, with the interruption measured. The scenarios
//! have the names they have in the simulator.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use caudalis_core::{Alarm, SiteConfig};
use caudalis_fp_agent::Reading;
use caudalis_integration::{Event, Lab, NODES, WITNESS, site_of};
use caudalis_proto::api::{CommandSent, Done, HandOver, SetOverride};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{
    AckResult, CommandAck, DeviceReport, OutputValue, Shown, StateReport, Telemetry,
};
use caudalis_proto::{DeviceId, Message};

/// INV-26: the longest interruption that any single failure may cause.
const SINGLE_FAILURE: Duration = Duration::from_secs(5);
/// INV-28: the longest interruption when control is moved on purpose.
const PLANNED: Duration = Duration::from_secs(1);

/// What must happen to the lease.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holder {
    Stays,
    PeerTakesOver,
    OtherSiteTakesOver,
}

fn other_site(node: &str) -> [&'static str; 2] {
    site_of(if node.starts_with('a') { "b1" } else { "a1" })
}

fn peer(node: &str) -> &'static str {
    let [first, second] = site_of(node);
    if first == node { second } else { first }
}

fn kmh(value: u32) -> OutputValue {
    Value::SpeedKmh(value).into()
}

fn seconds(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// An installation in good order, with the leader of etcd at the node in control: whatever
/// takes that node takes the leader too.
fn installation() -> (Lab, &'static str) {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    lab.start_nodes();
    lab.start_fields();
    lab.wait_until("a node is in control", seconds(20), || {
        lab.holder().is_some()
    });
    lab.wait_until_equal();
    lab.wait_until_connected();
    let holder = lab.holder().unwrap();
    lab.lead_etcd_from(holder);
    (lab, holder)
}

/// Spec 012, AC3: a site that was away learns what every sign shows, although nothing changes.
#[test]
fn a_node_hears_what_every_sign_shows_when_a_field_processor_connects() {
    let lab = Lab::new();
    lab.start_nodes();
    lab.wait_until("a node is in control", seconds(20), || {
        lab.holder().is_some()
    });
    let heard = RefCell::new(lab.node("a1").unwrap().telemetry().unwrap());
    let hear = |lab: &Lab| {
        let shown = RefCell::new(BTreeMap::new());
        lab.wait_until("every sign is told of", seconds(30), || {
            let (mut heard, mut shown) = (heard.borrow_mut(), shown.borrow_mut());
            while let Ok(said) = heard.try_recv() {
                let of = |s: Shown| ((s.device_id, said.boot), (s.index, s.at_ms));
                shown.extend(said.shown.into_iter().map(of));
            }
            let signs = lab.sign_names();
            let told: BTreeSet<_> = shown.keys().map(|(sign, _)| sign).collect();
            signs.iter().all(|sign| told.contains(sign))
        });
        shown.into_inner()
    };
    lab.start_fields();
    let last = hear(&lab);
    let fields = lab.field_names();
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    lab.links.set_cut(&["a1", "a2"], &fields, true);
    std::thread::sleep(seconds(6));
    lab.links.set_cut(&["a1", "a2"], &fields, false);
    assert_eq!(hear(&lab), last);
}

/// Spec 015, AC4: a site hears afterwards what was measured while it could not be reached.
#[test]
fn a_site_that_was_away_hears_what_was_measured() {
    let (lab, _) = installation();
    let reading = Reading {
        vehicles: 5,
        speed_kmh: 90,
        occupancy_permille: 50,
    };
    lab.set_traffic("det1", reading);
    let heard = ["a1", "b1"].map(|node| lab.node(node).unwrap().telemetry().unwrap());
    let heard = RefCell::new(heard);
    // The rounds that each site has heard of, in the order in which it did.
    let rounds = RefCell::new([Vec::new(), Vec::new()]);
    let listen = || {
        for (heard, rounds) in heard.borrow_mut().iter_mut().zip(&mut *rounds.borrow_mut()) {
            while let Ok(said) = heard.try_recv() {
                let measured = said.measurements.iter();
                let of = measured.filter(|m| m.station_id == "det1");
                rounds.extend(of.map(|m| m.round));
            }
        }
    };
    let wait = |what: &str, count: usize| {
        lab.wait_until(what, seconds(60), || {
            listen();
            rounds.borrow().iter().any(|rounds| rounds.len() >= count)
        });
    };
    wait("something is measured", 1);
    let fields = lab.field_names();
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    lab.links.set_cut(&["a1", "a2"], &fields, true);
    wait("the other site hears more", 4);
    let missing = rounds.borrow().clone();
    assert!(missing[0].len() + 2 <= missing[1].len(), "{missing:?}");
    lab.links.set_cut(&["a1", "a2"], &fields, false);
    lab.wait_until("the site has caught up", seconds(20), || {
        listen();
        let mut rounds = rounds.borrow().clone();
        // What was sent just before the cut may come twice (A6).
        rounds[0].dedup();
        rounds[0] == rounds[1]
    });
}

/// Spec 015, A6: a connection breaks for so short a time that nobody calls the site lost. What was
/// under way goes again.
#[test]
fn a_connection_that_breaks_for_a_moment_loses_nothing() {
    let (lab, holder) = installation();
    let away = other_site(holder);
    let of = |node: &str| lab.node(node).unwrap().telemetry().unwrap();
    let heard = RefCell::new([of(away[0]), of(site_of(holder)[0])]);
    let fields = lab.field_names();
    let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
    let client = lab.client(holder).unwrap();
    for speed in [70, 80, 90] {
        let hears = |node: usize, wanted: u32| {
            let mut heard = heard.borrow_mut();
            let said = std::iter::from_fn(|| heard[node].try_recv().ok());
            let mut shown = said.flat_map(|said| said.shown);
            shown.any(|s| s.device_id == "speed1" && s.output == Some(kmh(wanted)))
        };
        lab.links.set_cut(&away, &fields, true);
        let value = SetOverride {
            value: Some(kmh(speed)),
        };
        let sent = async { client.put("/v1/devices/speed1/override", &value).await };
        let _: CommandSent = lab.runtime.block_on(sent).unwrap();
        lab.wait_until("the site in control hears it", seconds(1), || {
            hears(1, speed)
        });
        assert!(!hears(0, speed));
        lab.links.close(&away, &fields);
        lab.wait_until("the other hears it too", seconds(10), || hears(0, speed));
    }
}

fn hand_over(lab: &Lab, from: &str, to: &str) {
    // As an operator does.
    let to_site = to[..1].to_owned();
    let client = lab.client(from).unwrap();
    let asked = async {
        {
            let handover = HandOver {
                to_site,
                ..HandOver::default()
            };
            client.post("/v1/handover", &handover).await
        }
    };
    let _: Done = lab.runtime.block_on(asked).unwrap();
}

fn run(name: &str, fault: fn(&Lab, &'static str), holder: Holder, limit: Duration) {
    let (lab, active) = installation();
    let device = DeviceId::new("speed1");
    let operators = lab.operate(device.as_str(), Duration::from_millis(50));
    std::thread::sleep(seconds(2));
    // Both sites deliver every command (AC5).
    assert!(lab.record.duplicates() > 10);
    let from = lab.record.now();
    fault(&lab, active);
    std::thread::sleep(seconds(12));
    let interruption = lab.record.interruption(&device, from, lab.record.now());
    println!("{name}: control interrupted for {interruption:?}");
    let now = lab.holder().unwrap();
    let ended = match now {
        node if node == active => Holder::Stays,
        node if node == peer(active) => Holder::PeerTakesOver,
        _ => Holder::OtherSiteTakesOver,
    };
    assert_eq!(ended, holder, "{active} then {now}\n{}", lab.record.tail());
    assert!(
        interruption < limit,
        "{interruption:?}\n{}",
        lab.record.tail()
    );
    drop(operators);
    // AC8.
    lab.mend();
    lab.wait_until_equal();
    assert_eq!(lab.record.check(), Vec::<String>::new());
}

#[test]
fn inv_26_active_node_loss() {
    let fault = |lab: &Lab, active| lab.power_off(active);
    run(
        "active-node-loss",
        fault,
        Holder::PeerTakesOver,
        SINGLE_FAILURE,
    );
}

/// A18. Only its bus server stops: it can still renew its lease, but hears nothing.
#[test]
fn inv_26_active_node_bus_loss() {
    let fault = |lab: &Lab, active: &'static str| lab.stop_bus(active);
    run(
        "active-node-bus-loss",
        fault,
        Holder::PeerTakesOver,
        SINGLE_FAILURE,
    );
}

/// AC10: a program is held up after it has decided on a command, until its fence has passed.
#[test]
fn inv_02_a_command_that_was_held_up_is_not_sent() {
    let (lab, active) = installation();
    let node = lab.node(active).unwrap();
    let act = node.act(|core, now| {
        let value = Value::SpeedKmh(50).into();
        let dispatch = core.command(now, &"speed1".into(), Some(value));
        std::thread::sleep(seconds(3));
        ((), vec![dispatch.unwrap()])
    });
    lab.runtime.block_on(act).unwrap();
    std::thread::sleep(seconds(2));
    let decided = |event: &Event| matches!(event, Event::Decided { .. });
    let entries = lab.record.entries();
    assert!(!entries.iter().any(|entry| decided(&entry.event)));
}

#[test]
fn inv_26_active_site_loss() {
    let fault = |lab: &Lab, active: &'static str| {
        std::thread::scope(|scope| {
            for node in site_of(active) {
                scope.spawn(move || lab.power_off(node));
            }
        });
    };
    run(
        "active-site-loss",
        fault,
        Holder::OtherSiteTakesOver,
        SINGLE_FAILURE,
    );
}

#[test]
fn inv_26_standby_site_loss() {
    let fault = |lab: &Lab, active: &'static str| {
        for node in other_site(active) {
            lab.power_off(node);
        }
    };
    run("standby-site-loss", fault, Holder::Stays, SINGLE_FAILURE);
}

#[test]
fn inv_26_active_node_freeze() {
    let fault = |lab: &Lab, active: &'static str| lab.freeze(active, seconds(6));
    run(
        "active-node-freeze",
        fault,
        Holder::PeerTakesOver,
        SINGLE_FAILURE,
    );
}

#[test]
fn inv_26_active_site_isolated() {
    let fault = |lab: &Lab, active: &'static str| {
        let [b1, b2] = other_site(active);
        lab.links
            .set_cut(&site_of(active), &[b1, b2, WITNESS], true);
    };
    run(
        "active-site-isolated",
        fault,
        Holder::OtherSiteTakesOver,
        SINGLE_FAILURE,
    );
}

/// The three that change nothing, one after the other in one installation.
#[test]
fn inv_27_losses_that_change_nothing() {
    let fault = |lab: &Lab, active: &'static str| {
        lab.links
            .set_cut(&site_of(active), &other_site(active), true);
        std::thread::sleep(seconds(5));
        lab.links
            .set_cut(&site_of(active), &other_site(active), false);
        std::thread::sleep(seconds(5));
        lab.power_off(WITNESS);
        std::thread::sleep(seconds(5));
        lab.mend();
        std::thread::sleep(seconds(5));
        // The active site cannot reach the cabinets, so commands go through the other one.
        let fields = lab.field_names();
        let fields: Vec<_> = fields.iter().map(String::as_str).collect();
        lab.links.set_cut(&site_of(active), &fields, true);
    };
    run(
        "partition, witness-loss, field-loss",
        fault,
        Holder::Stays,
        PLANNED,
    );
}

#[test]
fn inv_28_planned_handover() {
    let fault = |lab: &Lab, active: &'static str| {
        let other = other_site(active)[0];
        for (from, to) in [(active, other), (other, active), (active, other)] {
            let from = site_of(from).into_iter();
            let from = from.map(str::to_owned).collect::<Vec<_>>();
            lab.wait_until("it is in control", seconds(5), || {
                lab.holder().is_some_and(|h| from.iter().any(|f| f == h))
            });
            std::thread::sleep(seconds(3));
            hand_over(lab, lab.holder().unwrap(), to);
            std::thread::sleep(seconds(1));
        }
    };
    run(
        "planned-handover",
        fault,
        Holder::OtherSiteTakesOver,
        PLANNED,
    );
}

#[test]
fn inv_28_handover_called_off() {
    let fault = |lab: &Lab, active: &'static str| {
        let others = other_site(active);
        lab.links.set_cut(&site_of(active), &others, true);
        // An event that the other site cannot get.
        std::thread::sleep(Duration::from_millis(200));
        hand_over(lab, active, others[0]);
        lab.wait_until("the operator is told", seconds(2), || {
            let alarms = lab.record.alarms();
            let failed = |alarm: &Alarm| matches!(alarm, Alarm::HandoverFailed { .. });
            alarms.iter().any(|(_, alarm)| failed(alarm))
        });
    };
    run("handover-called-off", fault, Holder::Stays, PLANNED);
}

/// AC6 and AC7, and nodes that start again from their files with nobody to ask.
#[test]
fn inv_15_16_24_what_is_on_disk_survives() {
    let (lab, active) = installation();
    let device = DeviceId::new("speed1");
    let speed = |kmh| Some(OutputValue::from(Value::SpeedKmh(kmh)));
    let default = lab.output(&device);
    let node = lab.node(active).unwrap();
    let to = device.clone();
    let command = node.act(move |core, now| {
        let dispatch = core.command(now, &to, speed(50)).unwrap();
        ((), vec![dispatch])
    });
    lab.runtime.block_on(command).unwrap();
    lab.wait_until("the sign follows", seconds(2), || {
        lab.output(&device) == speed(50)
    });
    lab.wait_until_equal();

    // INV-15.
    let field = lab.field_names().into_iter().next().unwrap();
    let field = field.as_str().into();
    lab.stop_field(&field);
    let before = lab.record.entries().len();
    lab.start_field(&field);
    assert_eq!(lab.output(&device), speed(50));
    // Nor did the sign show anything else for a moment.
    let entries = lab.record.entries().split_off(before);
    let shown = entries.into_iter().filter_map(|entry| match entry.event {
        Event::Showed { device: d, value } if d == device => Some(value),
        _ => None,
    });
    assert!(shown.into_iter().all(|value| Some(value) == speed(50)));

    // INV-16: kept for the hold time of 8 s, then cleared. That begins when the connection is lost,
    // so there has to be one again.
    lab.wait_until_in_touch();
    let fields = lab.field_names();
    let fields: Vec<_> = fields.iter().map(String::as_str).collect();
    lab.links.set_cut(&NODES, &fields, true);
    std::thread::sleep(seconds(7));
    assert_eq!(lab.output(&device), speed(50));
    lab.wait_until("the claim is cleared", seconds(5), || {
        lab.output(&device) == default
    });

    // Every node program stops. The first back has nobody to ask, and waits 10 s.
    for node in NODES {
        lab.kill_program(node);
    }
    let overrides = |node| {
        let node = lab.node(node)?;
        let ask = node.ask(|core, _| core.projection().overrides().len());
        lab.runtime.block_on(ask).ok()
    };
    lab.start_node("b2");
    let started = lab.record.now();
    lab.wait_until("b2 is in control", seconds(16), || {
        lab.holder() == Some("b2")
    });
    assert!(lab.record.now().since(started) >= seconds(10));
    assert_eq!(overrides("b2"), Some(1));
    lab.mend();
    lab.wait_until_equal();
    // The road had dropped the override, and is right (spec 004, A8).
    lab.wait_until("the log follows the road", seconds(25), || {
        NODES.iter().all(|node| overrides(node) == Some(0))
    });
    assert_eq!(lab.record.check(), Vec::<String>::new());
}

/// Spec 006 AC8: measurements reach every node, and the others repeat the steps of the node
/// in control.
#[test]
fn inv_30_shadow_steps_are_compared() {
    let (lab, holder) = installation();
    let slow = Reading {
        vehicles: 20,
        speed_kmh: 15,
        occupancy_permille: 400,
    };
    lab.set_traffic("det1", slow);
    let look = |node: &str| {
        let ask = lab.node(node).unwrap();
        let ask = ask.ask(|core, _| {
            let limits = core.shadow_limits(&"north".into()).to_vec();
            (core.shadow_counts(core.release()), limits)
        });
        lab.runtime.block_on(ask).unwrap()
    };
    lab.wait_until("every node sees the queue", seconds(45), || {
        let compared = |node: &str| node == holder || look(node).0.may_take_over(2);
        NODES
            .iter()
            .all(|node| compared(node) && !look(node).1.is_empty())
    });
    for node in NODES {
        assert_eq!(look(node).0.mismatched, 0);
        assert_eq!(look(node).1, look(holder).1);
    }
    let alarms = lab.record.alarms();
    let mismatch = |alarm: &Alarm| matches!(alarm, Alarm::ShadowMismatch { .. });
    assert!(!alarms.iter().any(|(_, alarm)| mismatch(alarm)));
}

/// Spec 021, AC6: a release at the other site that acts differently. The node in control asks the gate
/// itself, whoever wants the handover, and a reason is the only way past.
#[test]
fn inv_28_30_a_release_that_differs_needs_an_override() {
    let (lab, holder) = installation();
    let others = NODES.into_iter().filter(|node| node[..1] != holder[..1]);
    let others: Vec<_> = others.collect();
    for node in &others {
        lab.kill_program(node);
        lab.start_node_with(node, |site| {
            site.release = "99.0".into();
            site.speed_rules.limit_kmh = 70;
        });
    }
    let release = SiteConfig::default().release;
    lab.wait_until("both have worked out something else", seconds(45), || {
        others.iter().all(|node| {
            let release = release.clone();
            let ask = lab.node(node).unwrap();
            let ask = ask.ask(move |core, _| {
                core.replica().ready() && core.shadow_counts(&release).mismatched > 0
            });
            lab.runtime.block_on(ask).unwrap()
        })
    });
    // They say so five times a second.
    std::thread::sleep(seconds(1));
    let ask = |reason: &str| {
        let client = lab.client(holder).unwrap();
        let handover = HandOver {
            to_site: others[0][..1].to_owned(),
            override_reason: reason.into(),
        };
        let asked = async { client.post::<Done>("/v1/handover", &handover).await };
        lab.runtime.block_on(asked)
    };
    let refused = ask("").unwrap_err().to_string();
    assert!(refused.contains("worked out something else"), "{refused}");
    assert_eq!(lab.holder(), Some(holder));
    ask("new rules").unwrap();
    lab.wait_until("control goes there", seconds(5), || {
        lab.holder().is_some_and(|node| others.contains(&node))
    });
    assert_eq!(lab.record.check(), Vec::<String>::new());
}

/// Cabinets are in the lower-trust zone (ADR 0004). One of them says something of a sign of another
/// cabinet, and then the same of its own, so that everybody knows when the first has arrived.
#[test]
fn inv_05_21_a_field_processor_speaks_only_for_its_own_signs() {
    let (lab, holder) = installation();
    let [own, foreign] = ["fp1", "fp2"].map(|field| {
        let devices = lab.devices_of(&field.into());
        devices.into_iter().next().unwrap()
    });
    lab.stop_field(&"fp1".into());
    let node = lab.node(holder).unwrap();
    let mut telemetry = node.telemetry().unwrap();
    let epoch = lab
        .runtime
        .block_on(node.ask(|core, now| core.in_control(now.uptime)));
    let epoch = epoch.unwrap().unwrap();
    let speak = |subject: &str, message: Vec<u8>| {
        let server = lab.bus_seen_from("fp1", holder);
        let tls = lab.pki.of("field-fp1").client().unwrap();
        lab.runtime.block_on(async {
            let options = async_nats::ConnectOptions::new().tls_client_config(tls);
            let bus = options.require_tls(true).connect(server).await.unwrap();
            bus.publish(subject.to_owned(), message.into())
                .await
                .unwrap();
            bus.flush().await.unwrap();
        });
    };
    let both = [&foreign, &own];

    for device in both {
        let ack = CommandAck {
            device_id: device.to_string(),
            epoch,
            result: AckResult::StaleEpoch.into(),
            ..CommandAck::default()
        };
        speak("field.fp1.ack", ack.encode_to_vec());
    }
    let refused = || {
        let alarms = lab.record.alarms().into_iter();
        let device = alarms.filter_map(|(_, alarm)| match alarm {
            Alarm::EpochRefused { device, .. } => Some(device),
            _ => None,
        });
        device.collect::<Vec<_>>()
    };
    lab.wait_until("its own reply counts", seconds(5), || !refused().is_empty());
    assert_eq!(refused(), std::slice::from_ref(&own));

    // Nobody knows the last one. A node passes that on, as the other of its site may know it.
    let nobodys = DeviceId::new("nobodys");
    let said = [&foreign, &nobodys, &own];
    let report = StateReport {
        field_processor_id: "fp2".into(),
        revision: 1_000_000,
        devices: said
            .map(|device| DeviceReport {
                device_id: device.to_string(),
                faulty: true,
                ..DeviceReport::default()
            })
            .into(),
        // Started after the real one.
        boot: 1,
        started_at_ms: u64::MAX,
        ..StateReport::default()
    };
    speak("field.fp1.report", report.encode_to_vec());
    let faulty = |device: &DeviceId| {
        let device = device.clone();
        let ask = node.ask(move |core, _| core.live().device(&device).map(|said| said.faulty));
        lab.runtime.block_on(ask).unwrap() == Some(true)
    };
    lab.wait_until("its own report counts", seconds(5), || faulty(&own));
    assert!(!faulty(&foreign) && !faulty(&nobodys));

    let telling = Telemetry {
        field_processor_id: "fp2".into(),
        shown: said
            .map(|device| Shown {
                device_id: device.to_string(),
                index: 1_000_000,
                ..Shown::default()
            })
            .into(),
        ..Telemetry::default()
    };
    speak("field.fp1.telemetry", telling.encode_to_vec());
    let heard = lab.runtime.block_on(async {
        loop {
            let heard = tokio::time::timeout(seconds(5), telemetry.recv()).await;
            let heard = heard.expect("its own telemetry counts").unwrap();
            if heard.shown.iter().any(|shown| shown.index == 1_000_000) {
                return heard;
            }
        }
    });
    assert_eq!(heard.field_processor_id, "fp1");
    let devices: Vec<_> = heard.shown.iter().map(|shown| &shown.device_id).collect();
    assert_eq!(devices, [own.as_str()]);
}

/// Spec 016, AC2 and AC3.
#[test]
fn inv_19_the_metrics_tell_what_happens() {
    let (lab, holder) = installation();
    let page = |node: &str| {
        let asked = lab.node(node).unwrap();
        let (page, _) = lab.runtime.block_on(asked.metrics()).unwrap();
        page.as_str().to_owned()
    };
    let number = |node: &str, name: &str| -> f64 {
        let page = page(node);
        let mut lines = page.lines().filter_map(|line| line.rsplit_once(' '));
        let line = lines.find(|(found, _)| *found == name);
        line.unwrap_or_else(|| panic!("{name}\n{page}"))
            .1
            .parse()
            .unwrap()
    };
    for node in NODES {
        assert_eq!(number(node, "caudalis_in_control") == 1.0, node == holder);
        // Each field processor has a session with one node of each site.
        let connected = r#"caudalis_field_processors{state="connected"}"#;
        let connected = site_of(node).map(|node| number(node, connected));
        assert_eq!(connected[0] + connected[1], lab.field_names().len() as f64);
        assert_eq!(
            number(node, r#"caudalis_signs{state="known"}"#),
            lab.sign_names().len() as f64
        );
        assert_eq!(number(node, r#"caudalis_signs{state="silent"}"#), 0.0);
        for other in NODES {
            let bus = format!(r#"caudalis_bus_connected{{node="{other}"}}"#);
            assert_eq!(number(node, &bus), 1.0);
            if other != node {
                let silent = format!(r#"caudalis_node_silent_seconds{{node="{other}"}}"#);
                assert!(number(node, &silent) < 1.0);
            }
        }
    }
    assert!((1.0..15.0).contains(&number(holder, "caudalis_control_left_seconds")));
    // The machine of a node has a member of the lease store too.
    let member = |from: &str, of: &str| {
        let url = &lab.etcd_seen_from(from)[usize::from(from != of)];
        number(
            from,
            &format!(r#"caudalis_lease_store_answers{{member="{url}"}}"#),
        )
    };
    let site = site_of(holder);
    let neighbour = site.into_iter().find(|node| *node != holder).unwrap();
    lab.wait_until("all members are known to answer", seconds(10), || {
        member(neighbour, neighbour) + member(neighbour, holder) == 2.0
    });

    let operators = lab.operate("speed1", Duration::from_millis(50));
    let commands = |node: &str, result: &str| {
        number(
            node,
            &format!(r#"caudalis_commands_total{{result="{result}"}}"#),
        )
    };
    lab.wait_until("commands are confirmed", seconds(10), || {
        commands(holder, "applied") >= 20.0
    });
    drop(operators);
    lab.wait_until("every command is confirmed", seconds(5), || {
        commands(holder, "applied") == commands(holder, "issued")
    });
    let sent = commands(holder, "issued");
    assert_eq!(number(holder, "caudalis_command_seconds_count"), sent);
    assert!(number(holder, "caudalis_command_seconds_sum") < sent);
    let own = format!(r#"caudalis_log_events{{node="{holder}"}}"#);
    let events = number(holder, &own);
    assert!(events >= sent);

    // It has counted the commands of a tenure that has ended.
    let next = other_site(holder)[0];
    hand_over(&lab, holder, next);
    lab.wait_until("control has gone", seconds(5), || {
        let left = number(holder, "caudalis_control_left_seconds");
        number(holder, "caudalis_in_control") + left == 0.0
    });
    assert_eq!(commands(holder, "issued"), sent);
    lab.wait_until("control has come", seconds(5), || {
        lab.holder().is_some_and(|node| node != holder)
    });

    let next = lab.holder().unwrap();
    lab.power_off(holder);
    let of = |name: &str| number(next, &format!(r#"{name}{{node="{holder}"}}"#));
    lab.wait_until("a node is missed", seconds(10), || {
        of("caudalis_node_silent_seconds") > 2.0 && of("caudalis_bus_connected") == 0.0
    });
    assert_eq!(number(next, "caudalis_in_control"), 1.0);
    lab.wait_until("a member of the store is missed", seconds(10), || {
        member(neighbour, holder) == 0.0
    });
    assert_eq!(member(neighbour, neighbour), 1.0);

    let connected = || -> f64 {
        let connected = r#"caudalis_field_processors{state="connected"}"#;
        site_of(next)
            .map(|node| number(node, connected))
            .iter()
            .sum()
    };
    let fields = lab.field_names();
    assert_eq!(connected(), fields.len() as f64);
    lab.stop_field(&fields[0].as_str().into());
    lab.wait_until("a field processor is missed", seconds(5), || {
        connected() == (fields.len() - 1) as f64
    });
}
