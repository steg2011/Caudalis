//! Spec 009, AC6: the lab in Docker, with the programs, configuration files and images as
//! somebody installs them. `just lab-test` builds what it needs.
#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::time::Duration;

use caudalis_api::{Client, ClientError};
use caudalis_host::{Clock, SystemClock, random};
use caudalis_integration::NODES;
use caudalis_proto::api::{CommandSent, NodeStatus, SetOverride};
use caudalis_proto::field::output_value::Value;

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
        let down = ["compose", "down", "--volumes", "--timeout=0"];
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
    lab.wait_until("a command is taken", 5, || {
        set(&clients, "speed1", Value::SpeedKmh(60))
    });
    lab.wait_until("the sign shows it", 5, || {
        lab.sign("fp1", "speed1").0 == "speed 60"
    });

    // INV-26, as an operator sees it.
    let first = lab.in_control(&clients).unwrap();
    lab.play(&["kill", first]);
    clients.retain(|(node, _)| *node != first);
    let waited = lab.wait_until("another node takes the command", 10, || {
        set(&clients, "speed2", Value::SpeedKmh(80))
    });
    println!("{first} was turned off. Commands were taken again {waited:?} later.");
    lab.wait_until("the other sign shows it", 5, || {
        lab.sign("fp2", "speed2").0 == "speed 80"
    });

    // INV-15.
    let before = lab.sign("fp1", "speed1");
    assert_eq!(before.0, "speed 60");
    for program in ["agent-fp1", "driver-fp1", "nats-fp1"] {
        lab.compose(&["kill", program]);
        lab.compose(&["up", "--detach", "--wait", "--no-recreate", program]);
    }
    lab.wait_until("the cabinet can be reached again", 20, || {
        set(&clients, "message1", Value::Text("BACK".into()))
    });
    lab.wait_until("it carries out commands", 10, || {
        lab.sign("fp1", "message1").0.contains("BACK")
    });
    assert_eq!(lab.sign("fp1", "speed1"), before);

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
        set(&others(&clients), "speed1", Value::SpeedKmh(70))
    });
    println!("{second} was cut off. Commands were taken again {waited:?} later.");
    lab.play(&["mend", second]);
    lab.wait_until("the sign shows it", 10, || {
        lab.sign("fp1", "speed1").0 == "speed 70"
    });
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
