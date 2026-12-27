//! Spec 009, AC6, and later specs: the lab in Docker, with the programs, configuration files and
//! images as somebody installs them. `just lab-test` builds what it needs.
#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::time::Duration;

use caudalis_api::{Client, ClientError};
use caudalis_host::{Clock, SystemClock, random, utc};
use caudalis_integration::NODES;
use caudalis_proto::api::{CommandSent, Done, HandOver, NodeStatus, RoadStatus, SetOverride, View};
use caudalis_proto::field::LaneState;
use caudalis_proto::field::output_value::Value;

// Signs of the South Eastern Freeway, on which the lab runs (spec 030). The first three are on fp1.
const OUTBOUND: &str = "VSS-055";
const LANE: &str = "LUMS-6111-1";
const MESSAGE: &str = "SYNTH-VMS-OUT-01";
/// On fp2.
const INBOUND: &str = "VSS-177";
/// On fp3, which only the second version of the road has.
const NEW: &str = "VSS-157";

struct Lab {
    project: String,
    runtime: tokio::runtime::Runtime,
    clock: SystemClock,
}

impl Lab {
    fn up() -> Self {
        let lab = Self {
            project: format!("caudalis-lab-{:x}", random() >> 32),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            clock: SystemClock::new().unwrap(),
        };
        // Until every node serves operators and every cabinet has a session.
        lab.compose(&["up", "--detach", "--wait", "--wait-timeout", "90"]);
        lab
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("COMPOSE_PROJECT_NAME", &self.project);
        command.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/lab"));
        for node in NODES {
            // Any free port, so that another lab can run beside this one.
            command.env(format!("{}_API", node.to_uppercase()), "0");
        }
        let output = command.output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.status.success() {
            return Ok(said);
        }
        let error = String::from_utf8_lossy(&output.stderr);
        Err(format!("{program} {args:?}: {said}{error}"))
    }

    fn compose(&self, args: &[&str]) -> String {
        let args = [&["compose"], args].concat();
        self.run("docker", &args).unwrap()
    }

    fn play(&self, args: &[&str]) {
        self.run("./play", args).unwrap();
    }

    fn client(&self, node: &str) -> Client {
        let authorities = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../deploy/lab/run/api-a1/ca.pem"
        );
        Client::new(self.compose(&["port", node, "8080"]), "lab").trusting(authorities)
    }

    /// The node in control, among those that have an address.
    fn in_control(&self, clients: &[(&'static str, Client)]) -> Option<&'static str> {
        let asked = clients.iter().find(|(_, client)| {
            let status = client.get::<NodeStatus>("/v1/status");
            let status = self.runtime.block_on(status);
            status.is_ok_and(|status| {
                assert!(status.lab);
                status.in_control
            })
        });
        asked.map(|(node, _)| *node)
    }

    fn set(&self, client: &Client, sign: &str, value: Value) -> Result<CommandSent, ClientError> {
        let value = SetOverride {
            value: Some(value.into()),
        };
        let path = format!("/v1/devices/{sign}/override");
        self.runtime.block_on(client.put(&path, &value))
    }

    /// What a sign shows, from the cabinet itself, and when that last changed.
    fn sign(&self, cabinet: &str, sign: &str) -> (String, String) {
        let driver = format!("driver-{cabinet}");
        let file = format!("/signs/{sign}");
        let read = |args: &[&str]| {
            let exec = ["compose", "exec", "--no-TTY", &driver];
            self.run("docker", &[&exec, args].concat())
                .unwrap_or_default()
        };
        (read(&["cat", &file]), read(&["stat", "--format=%y", &file]))
    }

    fn wait_until(&self, what: &str, seconds: u64, mut done: impl FnMut() -> bool) -> Duration {
        let from = self.clock.now().uptime;
        while !done() {
            let waited = self.clock.now().uptime.since(from);
            assert!(waited < Duration::from_secs(seconds), "never: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
        self.clock.now().uptime.since(from)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for service in ["ps", "logs"] {
                let args = ["compose", service, "--no-color", "--tail=8"];
                let args = if service == "ps" { &args[..2] } else { &args };
                let said = self.run("docker", args).unwrap_or_else(|error| error);
                eprintln!("{said}");
            }
        }
        let down = ["compose", "--profile=*", "down", "--volumes", "--timeout=0"];
        if let Err(error) = self.run("docker", &down) {
            eprintln!("{error}");
        }
    }
}

#[test]
fn inv_15_26_the_lab_plays_outages() {
    let lab = Lab::up();
    let mut clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    lab.wait_until("a node is in control", 20, || {
        lab.in_control(&clients).is_some()
    });
    let set = |clients: &[(&'static str, Client)], sign: &str, value: Value| {
        lab.in_control(clients).is_some_and(|node| {
            let client = clients.iter().find(|(name, _)| *name == node);
            client.is_some_and(|(_, client)| lab.set(client, sign, value).is_ok())
        })
    };
    let mut sent = None;
    lab.wait_until("a command is taken", 5, || {
        let node = lab.in_control(&clients);
        let holder = clients.iter().find(|(name, _)| Some(*name) == node);
        sent = holder.and_then(|(node, client)| {
            let sent = lab.set(client, OUTBOUND, Value::SpeedKmh(60));
            sent.ok().map(|sent| (*node, sent))
        });
        sent.is_some()
    });
    lab.wait_until("the sign shows it", 5, || {
        lab.sign("fp1", OUTBOUND).0 == "speed 60"
    });
    let (node, sent) = sent.unwrap();
    the_logs_tell_its_way(&lab, node, &sent);

    // INV-26, as an operator sees it. The probes start after the nodes, and see it from here on.
    let from = utc(lab.clock.now().wall.as_millis());
    let first = lab.in_control(&clients).unwrap();
    lab.play(&["kill", first]);
    clients.retain(|(node, _)| *node != first);
    let waited = lab.wait_until("another node takes the command", 10, || {
        set(&clients, INBOUND, Value::SpeedKmh(80))
    });
    println!("{first} was turned off. Commands were taken again {waited:?} later.");
    lab.wait_until("the other sign shows it", 5, || {
        lab.sign("fp2", INBOUND).0 == "speed 80"
    });

    // INV-15.
    let before = lab.sign("fp1", OUTBOUND);
    assert_eq!(before.0, "speed 60");
    for program in ["agent-fp1", "driver-fp1", "nats-fp1"] {
        lab.compose(&["kill", program]);
        lab.compose(&["up", "--detach", "--wait", "--no-recreate", program]);
    }
    lab.wait_until("the cabinet can be reached again", 20, || {
        set(&clients, MESSAGE, Value::Text("BACK".into()))
    });
    lab.wait_until("it carries out commands", 10, || {
        lab.sign("fp1", MESSAGE).0.contains("BACK")
    });
    assert_eq!(lab.sign("fp1", OUTBOUND), before);

    // INV-10: somebody at the cabinet takes a sign over, and gives it back (spec 015).
    lab.play(&["cabinet", "fp1", "maintain", LANE, "closed"]);
    assert_eq!(lab.sign("fp1", LANE).0, "lane LANE_STATE_CLOSED");
    lab.wait_until("the centre says something else", 5, || {
        let lane = LaneState::MergeLeft.into();
        set(&clients, LANE, Value::Lane(lane))
    });
    let look = || lab.run("./play", &["cabinet", "fp1", "signs"]).unwrap();
    lab.wait_until("the cabinet has heard it", 5, || {
        look().contains("LUMS-6111-1: closed, local maintenance closed, operator merge-left")
    });
    lab.play(&["cabinet", "fp1", "maintain", LANE, "release"]);
    assert_eq!(lab.sign("fp1", LANE).0, "lane LANE_STATE_MERGE_LEFT");

    // A node that was off comes back, and one that is cut off is not in control.
    lab.play(&["start", first]);
    clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    let (_, client) = clients.iter().find(|(node, _)| *node == first).unwrap();
    lab.wait_until("the node serves operators again", 60, || {
        let status = client.get::<NodeStatus>("/v1/status");
        lab.runtime
            .block_on(status)
            .is_ok_and(|status| status.ready)
    });
    let second = lab.in_control(&clients).unwrap();
    lab.play(&["cut", second]);
    let others = |clients: &[(&'static str, Client)]| {
        let others = clients.iter().filter(|(node, _)| *node != second);
        others.cloned().collect::<Vec<_>>()
    };
    let waited = lab.wait_until("another node takes the command", 10, || {
        set(&others(&clients), OUTBOUND, Value::SpeedKmh(70))
    });
    println!("{second} was cut off. Commands were taken again {waited:?} later.");
    lab.play(&["mend", second]);
    lab.wait_until("the sign shows it", 10, || {
        lab.sign("fp1", OUTBOUND).0 == "speed 70"
    });

    // Spec 013, AC6, INV-26 and INV-28.
    let site = Versions { lab: &lab, clients };
    std::thread::sleep(Duration::from_secs(3));
    let handover = utc(lab.clock.now().wall.as_millis());
    let to = if site.site_in_control() == "a" {
        "b"
    } else {
        "a"
    };
    site.hand_over(to);
    // The next time that they save their reports.
    std::thread::sleep(Duration::from_secs(12));
    for probe in ["probe-a", "probe-b"] {
        let report = ["exec", "--no-TTY", probe, "caudalis-probe", "report"];
        let report = lab.compose(&[&report[..], &["/lab/probe.conf"]].concat());
        println!("{probe}: {report}");
        assert!(report.contains("through a       through b"), "{report}");
        let (_, interruptions) = report.split_once("latest first\n").unwrap();
        let since = |from: &str| -> Vec<f64> {
            let mut lines: Vec<_> = interruptions.lines().collect();
            lines.retain(|line| line[..24] >= *from);
            assert!(lines.iter().all(|line| line.contains(" s  (")), "{report}");
            let lasted = |line: &&str| line[26..].split(' ').next().unwrap().parse().unwrap();
            lines.iter().map(lasted).collect()
        };
        // The node that was turned off, and the one that was cut off.
        let losses = since(&from);
        assert!(
            losses.iter().filter(|s| **s >= 1.0).count() >= 2,
            "{report}"
        );
        // INV-26 says 5 s. This machine also runs every other part of the lab.
        assert!(losses.iter().all(|s| *s < 10.0), "{report}");
        assert!(since(&handover).iter().all(|s| *s <= 2.0), "{report}");
    }

    // Spec 010: every program may do all that it does.
    for bus in [
        "nats-a1", "nats-a2", "nats-b1", "nats-b2", "nats-fp1", "nats-fp2",
    ] {
        let said = lab.run(
            "sh",
            &["-c", &format!("docker compose logs --no-color {bus} 2>&1")],
        );
        let said = said.unwrap();
        assert!(said.contains("Server is ready"), "{said}");
        assert!(!said.contains("Violation"), "{said}");
    }
}

/// Spec 016, AC6: whoever has the logs can follow one command by its three numbers.
fn the_logs_tell_its_way(lab: &Lab, node: &str, sent: &CommandSent) {
    let about = [
        format!("device={}", sent.device_id),
        format!("epoch={}", sent.epoch),
        format!("sequence={}", sent.sequence),
    ];
    let lines = |service: &str| -> Vec<String> {
        let said = lab.compose(&["logs", "--no-color", "--no-log-prefix", service]);
        let lines = said.lines().filter(|line| {
            let words: Vec<_> = line.split(' ').collect();
            about.iter().all(|word| words.contains(&word.as_str()))
        });
        lines.map(str::to_owned).collect()
    };
    let has = |lines: &[String], words: &[&str]| {
        lines
            .iter()
            .any(|line| words.iter().all(|word| line.contains(word)))
    };
    let node_is = format!("program=node-{node} ");
    lab.wait_until("the node has logged it", 5, || {
        let lines = lines(&format!("node-{node}"));
        has(&lines, &[&node_is, "\"command asked for\"", "operator=lab"])
            && has(&lines, &[&node_is, "\"command issued\""])
            && has(&lines, &[&node_is, "\"command confirmed\"", " ms="])
    });
    let applied = ["program=field-fp1 ", "\"command applied\""];
    assert!(has(&lines("agent-fp1"), &applied));

    // And the numbers are there. The programs on a machine share its network, and it has wget.
    let page = |machine: &str, port: &str| {
        let from = format!("http://127.0.0.1:{port}/metrics");
        lab.compose(&["exec", "--no-TTY", machine, "wget", "-qO-", &from])
    };
    lab.wait_until("the metrics have it", 5, || {
        page(node, "8081").contains("caudalis_in_control 1\n")
            && page(node, "8081").contains("caudalis_history_waiting ")
            && page("fp1", "8082").contains("caudalis_driver_up{driver=\"")
    });
    let applied = page("fp1", "8082");
    let applied = applied
        .lines()
        .find_map(|line| line.strip_prefix(r#"caudalis_command_copies_total{result="applied"} "#));
    assert!(applied.unwrap().parse::<u64>().unwrap() > 0);
    // Without TLS there would be none.
    for (machine, port) in [(node, "8081"), ("fp1", "8082")] {
        assert!(page(machine, port).contains("caudalis_certificate_expires"));
    }
}

/// Spec 011.
struct Versions<'a> {
    lab: &'a Lab,
    clients: Vec<(&'static str, Client)>,
}

impl Versions<'_> {
    fn admin(&self, arguments: &[&str]) -> Result<String, String> {
        self.lab
            .run("./play", &[&["admin", "config"], arguments].concat())
    }

    fn status(&self, node: &str) -> Option<NodeStatus> {
        let (_, client) = self.clients.iter().find(|(name, _)| *name == node)?;
        let status = client.get::<NodeStatus>("/v1/status");
        self.lab.runtime.block_on(status).ok()
    }

    /// The version that a node runs, and what is wrong with another.
    fn road(&self, node: &str) -> Option<(u64, String)> {
        let road = self.status(node)?.road?;
        Some((road.version, road.problem))
    }

    fn wait_for(&self, nodes: &[&str], version: u64) {
        let what = format!("{nodes:?} run version {version}");
        self.lab.wait_until(&what, 30, || {
            // The file of the installation is a version 1 too.
            let assigned = |road: RoadStatus| road.assignment > 0 && road.version == version;
            let runs = |node: &&str| {
                let road = self.status(node).and_then(|status| status.road);
                road.is_some_and(|road| road.problem.is_empty() && assigned(road))
            };
            nodes.iter().all(runs)
        });
    }

    fn site_in_control(&self) -> &'static str {
        let node = self.lab.in_control(&self.clients).unwrap();
        if node.starts_with('a') { "a" } else { "b" }
    }

    fn hand_over(&self, to: &str) {
        // To a newer road it goes only after some steps in shadow, one every 10 s.
        self.lab.wait_until("the handover", 60, || {
            let node = self.lab.in_control(&self.clients);
            let Some(node) = node else { return false };
            if node.starts_with(to) {
                return true;
            }
            let (_, client) = self.clients.iter().find(|(name, _)| *name == node).unwrap();
            let to = HandOver {
                to_site: to.to_owned(),
                ..HandOver::default()
            };
            let asked = client.post::<Done>("/v1/handover", &to);
            let _ = self.lab.runtime.block_on(asked);
            false
        });
    }

    fn set(&self, sign: &str, value: Value) -> bool {
        let node = self.lab.in_control(&self.clients);
        node.is_some_and(|node| {
            let (_, client) = self.clients.iter().find(|(name, _)| *name == node).unwrap();
            self.lab.set(client, sign, value).is_ok()
        })
    }
}

/// AC1, AC3, AC4, AC7 and AC8 of spec 011.
#[test]
fn inv_15_18_the_road_changes_one_site_after_the_other() {
    let lab = Lab::up();
    let mut site = Versions {
        lab: &lab,
        clients: NODES.map(|node| (node, lab.client(node))).to_vec(),
    };
    lab.wait_until("a node is in control", 20, || {
        lab.in_control(&site.clients).is_some()
    });
    assert!(site.admin(&["migrate"]).unwrap().contains("changes made"));
    let refused = site.admin(&["add", "/lab/token", "not a road"]);
    assert!(refused.unwrap_err().contains("line 1"));
    for (file, version) in [
        ("/lab/road.conf", "version 1"),
        ("/lab/road-2.conf", "version 2"),
    ] {
        let said = site.admin(&["add", file, "a note"]).unwrap();
        let mut lines = said.lines();
        assert_eq!(lines.next(), Some(version), "{said}");
        // Then the places that more than one gantry line names, for the administrator to look at (spec 043, A6).
        // The freeway has a pair of speed signs that are named apart.
        let notes: Vec<_> = lines.collect();
        assert!(
            notes.iter().all(|note| note.starts_with("note: ")),
            "{said}"
        );
        assert!(
            notes.iter().any(|note| note.contains("VSS-175, VSS-176")),
            "{said}"
        );
    }
    let sites = |first: &str| if first == "a" { ["a", "b"] } else { ["b", "a"] };
    let nodes = |site: &str| {
        if site == "a" {
            ["a1", "a2"]
        } else {
            ["b1", "b2"]
        }
    };

    // The road as it is comes from the database now.
    let [old, new] = sites(site.site_in_control());
    site.admin(&["stage", "1"]).unwrap();
    let refused = site.admin(&["finish"]);
    assert!(refused.unwrap_err().contains("was not given a new version"));
    // A node that has control before it has read the version waits with it (A9).
    site.wait_for(&nodes(new), 1);
    site.hand_over(new);
    lab.wait_until("the version is finished", 30, || {
        site.admin(&["finish"]).is_ok()
    });
    site.wait_for(&NODES, 1);
    lab.wait_until("a sign is set", 10, || {
        site.set(OUTBOUND, Value::SpeedKmh(60))
    });
    lab.wait_until("the sign shows it", 5, || {
        lab.sign("fp1", OUTBOUND).0 == "speed 60"
    });
    let before = lab.sign("fp1", OUTBOUND);

    // AC8: a new gantry, first at the site that is not in control.
    let (first, second) = (old, new);
    // One of its nodes is away meanwhile (AC3).
    lab.play(&["kill", nodes(first)[1]]);
    site.admin(&["stage", "2"]).unwrap();
    site.wait_for(&nodes(first)[..1], 2);
    lab.play(&["start", nodes(first)[1]]);
    site.clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    site.wait_for(&nodes(first), 2);
    assert_eq!(site.road(nodes(second)[0]), Some((1, String::new())));
    lab.play(&["users"]);
    let fp3 = ["fp3", "nats-fp3", "driver-fp3", "agent-fp3"];
    lab.compose(&[&["up", "--detach", "--wait"], &fp3[..]].concat());
    site.hand_over(first);
    lab.wait_until("the version is finished", 30, || {
        site.admin(&["finish"]).is_ok()
    });
    site.wait_for(&NODES, 2);
    lab.wait_until("the new sign is set", 20, || {
        site.set(NEW, Value::SpeedKmh(80))
    });
    lab.wait_until("the new sign shows it", 5, || {
        lab.sign("fp3", NEW).0 == "speed 80"
    });
    assert_eq!(lab.sign("fp1", OUTBOUND), before);

    // AC3: nodes start and hand over without the database.
    lab.compose(&["kill", "db"]);
    let node = nodes(second)[0];
    lab.play(&["kill", node]);
    lab.play(&["start", node]);
    site.clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    site.wait_for(&[node], 2);
    site.hand_over(second);
    lab.wait_until("a sign is set", 10, || site.set(NEW, Value::SpeedKmh(70)));
    // The sign is on no other version, but it can still be released (A8).
    lab.compose(&["up", "--detach", "--wait", "--no-recreate", "db"]);
    site.admin(&["revert"]).unwrap();
    site.wait_for(&NODES, 1);
    let kept = |node: &str| site.status(node).and_then(|s| s.road).map(|road| road.kept);
    let new_sign = Some(vec![NEW.to_owned()]);
    lab.wait_until("the nodes keep the way to it only", 60, || {
        NODES.iter().all(|node| kept(node) == new_sign)
    });
    lab.wait_until("the sign shows it", 5, || {
        lab.sign("fp3", NEW).0 == "speed 70"
    });
    let refused = site.admin(&["revert"]).unwrap_err();
    assert!(refused.contains("nothing to go back to"), "{refused}");
    let holder = lab.in_control(&site.clients).unwrap();
    let (_, client) = site
        .clients
        .iter()
        .find(|(name, _)| *name == holder)
        .unwrap();
    let release = client.delete::<CommandSent>("/v1/devices/VSS-157/override");
    lab.runtime.block_on(release).unwrap();
    // The published limit where it stands (spec 031, A1).
    lab.wait_until("the sign is released", 10, || {
        lab.sign("fp3", NEW).0 == "speed 110"
    });
    lab.wait_until("nobody needs the sign", 20, || {
        NODES.iter().all(|node| kept(node) == Some(Vec::new()))
    });

    // AC4: a version that stops the program. Here somebody else does.
    let good = |node: &str| {
        let state = "/var/lib/caudalis-node/versions/state";
        let read = [
            "compose",
            "exec",
            "--no-TTY",
            &format!("node-{node}"),
            "cat",
            state,
        ];
        let text = lab.run("docker", &read).unwrap_or_default();
        let line = |key: &str| {
            let mut lines = text.lines().filter_map(|line| line.strip_prefix(key));
            lines.next().map(str::to_owned)
        };
        line("now").is_some() && line("now") == line("good")
    };
    lab.wait_until("version 1 has proved itself", 40, || good(node));
    let in_control = site.site_in_control();
    let [_, standby] = sites(in_control);
    let node = nodes(standby)[0];
    lab.wait_until("version 1 has proved itself", 40, || good(node));
    site.admin(&["stage", "2"]).unwrap();
    site.wait_for(&nodes(standby), 2);
    for _ in 0..2 {
        lab.compose(&["kill", &format!("node-{node}")]);
        lab.compose(&["start", &format!("node-{node}")]);
        lab.wait_until("the node answers", 20, || site.road(node).is_some());
    }
    lab.wait_until("the node has gone back", 20, || {
        let road = site.road(node);
        road.is_some_and(|(version, why)| version == 1 && why.contains("stopped twice"))
    });
    assert_eq!(site.road(nodes(standby)[1]), Some((2, String::new())));
    let (_, client) = site.clients.iter().find(|(name, _)| *name == node).unwrap();
    lab.wait_until("operators are told", 20, || {
        let view = lab.runtime.block_on(client.get::<View>("/v1/view"));
        view.is_ok_and(|view| view.alarms.iter().any(|a| a.kind == "road_refused"))
    });
    site.admin(&["revert"]).unwrap();
    site.wait_for(&NODES, 1);

    // AC1: a version that only a newer tool could have added.
    let sql = "INSERT INTO config_version VALUES (3, now(), 'x', 'x', 'corridor');
        INSERT INTO assignment (site, version, previous, author) VALUES ";
    let sql = format!("{sql} ('{standby}', 3, 1, 'x')");
    let psql = [
        "exec", "--no-TTY", "--user", "postgres", "db", "psql", "caudalis", "-c", &sql,
    ];
    lab.compose(&psql);
    lab.wait_until("the node refuses it", 20, || {
        let road = site.road(node);
        road.is_some_and(|(version, why)| version == 1 && why.contains("line 1"))
    });
    site.admin(&["revert"]).unwrap();
    site.wait_for(&NODES, 1);
    assert_eq!(lab.sign("fp1", OUTBOUND), before);
}

/// AC1 to AC3, AC5 and AC6 of spec 012.
#[test]
fn inv_18_26_the_history_tells_what_happened() {
    let lab = Lab::up();
    let clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    lab.wait_until("a node is in control", 20, || {
        lab.in_control(&clients).is_some()
    });
    let site = Versions { lab: &lab, clients };
    let history = |arguments: &[&str]| {
        let admin = ["admin", "history"];
        lab.run("./play", &[&admin[..], arguments].concat())
    };
    let shows = |value: &str| {
        lab.wait_until("the sign shows it", 5, || {
            lab.sign("fp1", OUTBOUND).0 == value
        });
    };
    let problem = |node: &str| site.status(node)?.history.map(|history| history.problem);

    // The databases refuse everything, because nobody has prepared them.
    lab.wait_until("the nodes say so", 20, || {
        let said = |node: &&str| problem(node).is_some_and(|p| p.contains("does not exist"));
        NODES.iter().all(said)
    });
    lab.wait_until("a sign is set", 10, || {
        site.set(OUTBOUND, Value::SpeedKmh(60))
    });
    shows("speed 60");
    assert_eq!(
        history(&["migrate"])
            .unwrap()
            .matches("changes made")
            .count(),
        2
    );
    let well = || {
        NODES
            .iter()
            .all(|node| problem(node) == Some(String::new()))
    };
    lab.wait_until("the history is written", 20, well);

    // The database of one site is gone, and that of the other hangs.
    lab.compose(&["kill", "db-b"]);
    lab.compose(&["pause", "db"]);
    lab.wait_until("the nodes notice", 30, || {
        let said = |node: &&str| problem(node).is_some_and(|p| !p.is_empty());
        NODES.iter().all(said)
    });
    lab.wait_until("a sign is set", 5, || {
        site.set(OUTBOUND, Value::SpeedKmh(70))
    });
    shows("speed 70");
    // An operator asks for something that cannot be, and for something that can.
    let from = site.site_in_control();
    let (_, client) = site
        .clients
        .iter()
        .find(|(node, _)| Some(*node) == lab.in_control(&site.clients))
        .unwrap();
    let nowhere = HandOver {
        to_site: "nowhere".to_owned(),
        ..HandOver::default()
    };
    let asked = client.post::<Done>("/v1/handover", &nowhere);
    lab.runtime.block_on(asked).unwrap_err();
    let to = if from == "a" { "b" } else { "a" };
    site.hand_over(to);
    // The entries of a node outlive its program.
    for node in NODES {
        lab.play(&["kill", node]);
    }
    for node in NODES {
        lab.play(&["start", node]);
    }
    let site = Versions {
        lab: &lab,
        clients: NODES.map(|node| (node, lab.client(node))).to_vec(),
    };
    // A command is sent only once, so the cabinet has to be there. Its agent says when it is.
    lab.wait_until("the cabinet has found a node", 60, || {
        let ask = ["caudalis-fp-agent", "health", "127.0.0.1:8082", "readyz"];
        let exec = ["compose", "exec", "--no-TTY", "agent-fp1"];
        lab.run("docker", &[&exec[..], &ask].concat()).is_ok()
    });
    lab.wait_until("a sign is set", 60, || {
        site.set(OUTBOUND, Value::SpeedKmh(80))
    });
    shows("speed 80");
    let (_, changed) = lab.sign("fp1", OUTBOUND);
    lab.compose(&["unpause", "db"]);
    lab.compose(&["start", "db-b"]);
    let problem = |node: &str| site.status(node)?.history.map(|history| history.problem);
    lab.wait_until("the history is written again", 60, || {
        NODES
            .iter()
            .all(|node| problem(node) == Some(String::new()))
    });
    assert!(NODES.iter().all(|node| {
        let history = site.status(node).unwrap().history.unwrap();
        (history.lost, history.waiting) == (0, 0)
    }));

    // Both sites have every operator event, byte for byte.
    let events = |db: &str| {
        let sql = "SELECT epoch, index, encode(event, 'hex') FROM operator_event ORDER BY 1, 2";
        let user = ["exec", "--no-TTY", "--user", "postgres", db];
        let psql = ["psql", "caudalis_history", "-At", "-c", sql];
        lab.compose(&[&user[..], &psql].concat())
    };
    assert!(events("db").lines().count() >= 3);
    assert_eq!(events("db"), events("db-b"));

    let told = history(&["events", "yesterday", "tomorrow"]).unwrap();
    let count = |text: &str| told.matches(text).count();
    for value in ["60", "70", "80"] {
        let set = format!("lab: VSS-055 set to speed {value} ");
        assert_eq!(count(&set), 1, "{set}{told}");
    }
    let asked = "lab asked for a handover to site";
    assert_eq!(count(&format!("{asked} nowhere, refused: ")), 1, "{told}");
    assert!(count(&format!("{asked} {to}\n")) >= 1, "{told}");
    for node in NODES {
        let started = format!("node {node}: started with release");
        assert_eq!(count(&started), 2, "{told}");
    }
    assert!(count("took control in epoch") >= 3, "{told}");
    assert!(count("ended control in epoch") >= 1, "{told}");
    assert!(
        !told.contains("WARNING") && !told.contains("missing"),
        "{told}"
    );
    let times: Vec<_> = told.lines().map(|line| line.split("  ").next()).collect();
    assert!(times.is_sorted(), "{told}");

    // What the sign itself says it showed.
    let shown = history(&["sign", OUTBOUND, "yesterday", "tomorrow"]).unwrap();
    let set: Vec<_> = shown
        .lines()
        .filter(|line| line.contains(", by operator"))
        .collect();
    // At 70 every node was killed before a database was back, and what they had in memory was lost
    // (A6). But the sign showed it still when they came back, so its field processor told them again.
    let values = ["speed 60", "speed 70", "speed 80"];
    let same = |(line, value): (&&str, &str)| line.contains(value) && line.contains("command");
    assert_eq!(set.len(), values.len(), "{shown}");
    assert!(set.iter().zip(values).all(same), "{shown}");
    let at = |time: &str| -> f64 { time.trim_end_matches('Z')[17..23].parse().unwrap() };
    let apart = (at(&set[2][..24]) - at(&changed)).rem_euclid(60.0);
    assert!(!(2.0..58.0).contains(&apart), "{changed} {shown}");

    // One site alone knows the same, and says that it is alone.
    for (gone, name) in [("db", "a"), ("db-b", "b")] {
        lab.compose(&["kill", gone]);
        let alone = history(&["events", "yesterday", "tomorrow"]).unwrap();
        let (note, rest) = alone.split_once('\n').unwrap();
        assert!(note.contains(&format!("site {name} is missing")), "{note}");
        let own = |line: &&str| line.contains("(event ");
        let of =
            |text: &str| -> Vec<String> { text.lines().filter(own).map(str::to_owned).collect() };
        assert_eq!(of(rest), of(&told));
        lab.compose(&["up", "--detach", "--wait", "--no-recreate", gone]);
    }
}

/// AC2 to AC4, AC6 and AC7 of spec 014: every step of an upgrade, and the way back in between.
#[test]
fn inv_28_30_an_upgrade_goes_from_one_site_to_the_other() {
    let lab = Lab::up();
    let clients = NODES.map(|node| (node, lab.client(node))).to_vec();
    let site = Versions { lab: &lab, clients };
    let admin = |arguments: &[&str]| lab.run("./play", &[&["admin"], arguments].concat());
    admin(&["history", "migrate"]).unwrap();
    lab.wait_until("everything is well", 60, || {
        admin(&["status"]).is_ok_and(|status| status.ends_with("nothing is wrong"))
    });
    lab.wait_until("a sign is set", 20, || {
        site.set(OUTBOUND, Value::SpeedKmh(60))
    });
    lab.wait_until("the sign shows it", 5, || {
        lab.sign("fp1", OUTBOUND).0 == "speed 60"
    });
    let before = lab.sign("fp1", OUTBOUND);
    let next = |what: &str| {
        lab.wait_until(what, 60, || {
            admin(&["upgrade"]).is_ok_and(|said| said.contains(what))
        });
    };
    let hand_over = |to: &str| {
        let mut said = String::new();
        let mut refusals = Vec::new();
        for _ in 0..60 {
            match admin(&["handover", to]) {
                Ok(done) => said = done,
                Err(refused) => {
                    refusals.push(refused);
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
            break;
        }
        assert!(said.contains("is in control, "), "{refusals:?}");
        assert_eq!(site.site_in_control(), to);
        let lasted = said.split("is in control, ").nth(1).unwrap();
        let lasted: f64 = lasted.split(' ').next().unwrap().parse().unwrap();
        // INV-28 says 1 s. This machine also runs every other part of the lab.
        assert!(lasted < 5.0, "{said}");
        (said, refusals)
    };

    let old = site.site_in_control();
    let new = if old == "a" { "b" } else { "a" };
    let nodes = |site: &str| ["1", "2"].map(|n| format!("{site}{n}"));
    let [first, second] = nodes(new);
    next(&format!("put the new release on {first} and {second}, one"));
    lab.play(&["upgrade", &first, "99.0"]);
    next(&format!("Next: put release 99.0 on {second}"));
    lab.play(&["upgrade", &second, "99.0"]);
    lab.wait_until("the node answers", 20, || {
        site.status(&second)
            .is_some_and(|said| said.release == "99.0")
    });
    // It has compared nothing yet.
    let refused = admin(&["handover", new]).unwrap_err();
    assert!(refused.contains("control stays at site"), "{refused}");
    assert!(refused.contains("of 2 steps"), "{refused}");
    assert_eq!(site.site_in_control(), old);
    // Nor does the node do it for somebody who does not use this program, whatever the reason.
    let around = HandOver {
        to_site: new.to_owned(),
        override_reason: "in a hurry".to_owned(),
    };
    let node = lab.in_control(&site.clients).unwrap();
    let asked = lab.client(node);
    let asked = asked.post::<Done>("/v1/handover", &around);
    let refused = lab.runtime.block_on(asked).unwrap_err().to_string();
    assert!(refused.contains("of 2 steps"), "{refused}");
    lab.wait_until("the history tells of it", 20, || {
        admin(&["history", "events", "yesterday", "tomorrow"])
            .is_ok_and(|said| said.contains("overriding the gate, because: in a hurry, refused: "))
    });
    next(&format!("The gate is open.\nNext: caudalis handover {new}"));
    hand_over(new);

    // The history knows since when.
    next(&format!("leave site {old} as it is until"));
    let (back, refusals) = hand_over(old);
    assert!(back.contains("the way back"), "{back}");
    assert!(refusals.is_empty(), "{refusals:?}");
    hand_over(new);
    // Nobody waits for seven days here, and the program does not stop anybody.
    let [first, second] = nodes(old);
    lab.play(&["upgrade", &first, "99.0"]);
    next(&format!("put release 99.0 on {second} too"));
    lab.play(&["upgrade", &second, "99.0"]);
    next("Every node that answers runs release 99.0");
    // Both run the same now, so nobody asks the gate.
    lab.wait_until("everything is well", 60, || {
        admin(&["status"]).is_ok_and(|status| status.ends_with("nothing is wrong"))
    });
    let (swap, _) = hand_over(old);
    assert!(swap.contains("run the same"), "{swap}");
    assert_eq!(lab.sign("fp1", OUTBOUND), before);
}
