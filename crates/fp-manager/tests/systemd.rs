//! Spec 041, AC4: the program on a real Linux with systemd and polkit, with the unit and the rights that
//! `deploy/` gives it, between itself and a real bus.
#![cfg(feature = "docker")]
#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, Incoming, Link, LinkConfig, SystemClock, random, subject};
use caudalis_integration::{Docker, NATS_IMAGE};
use caudalis_proto::Message;
use caudalis_proto::manage::field_order::What;
use caudalis_proto::manage::{
    FieldOrder, FieldOrderAnswer, Heard, MachineReport, Service, ServiceState, SwitchFeature,
};
use tokio::sync::mpsc;

const IMAGE: &str = "caudalis-test-machine";
const HERE: &str = env!("CARGO_MANIFEST_DIR");

/// A site with one server, played by the test.
struct Site {
    clock: Arc<SystemClock>,
    link: Link,
    inbox: mpsc::Receiver<Incoming>,
}

impl Site {
    fn new(server: String) -> Self {
        let clock = Arc::new(SystemClock::new().unwrap());
        let (messages, inbox) = mpsc::channel(100);
        let config = LinkConfig {
            id: 1,
            server,
            name: "site".into(),
            subjects: vec!["manager.*.report".into(), "manager.*.answer".into()],
            tls: None,
        };
        let link = Link::open(config, clock.clone(), messages);
        Self { clock, link, inbox }
    }

    async fn next(&mut self) -> Incoming {
        let next = tokio::time::timeout(Duration::from_secs(30), self.inbox.recv());
        let message = next.await.unwrap().unwrap();
        if message.subject.ends_with("report") {
            let heard = Heard::default().encode_to_vec();
            self.link.send(subject::machine_heard("fp1"), heard);
        }
        message
    }

    /// The next report for which this holds.
    async fn report(
        &mut self,
        what: &str,
        holds: impl Fn(&MachineReport) -> bool,
    ) -> MachineReport {
        let mut last = MachineReport::default();
        for _ in 0..10 {
            let message = self.next().await;
            if message.subject.ends_with("report") {
                last = MachineReport::decode(message.payload).unwrap();
                if holds(&last) {
                    return last;
                }
            }
        }
        panic!("{what}: {last:#?}");
    }

    /// What is wrong with an order. Empty if nothing is.
    async fn order(&mut self, what: What) -> String {
        let order = FieldOrder {
            order_id: random().to_string(),
            field_processor_id: "fp1".into(),
            expires_at_ms: self.clock.now().wall.as_millis() + 10_000,
            operator: "ann".into(),
            what: Some(what),
        };
        self.link
            .send(subject::field_order("fp1"), order.encode_to_vec());
        loop {
            let message = self.next().await;
            if message.subject.ends_with("answer") {
                let answer = FieldOrderAnswer::decode(message.payload).unwrap();
                assert_eq!(answer.order_id, order.order_id);
                return answer.problem;
            }
        }
    }
}

fn service<'a>(report: &'a MachineReport, name: &str) -> &'a Service {
    report.services.iter().find(|s| s.name == name).unwrap()
}

fn runs(report: &MachineReport, name: &str) -> bool {
    service(report, name).state() == ServiceState::Running
}

/// Copies files of this repository into the machine.
fn copy(docker: &Docker, from: &str, to: &str) {
    let to = format!("{}:{to}", docker.container("fp1"));
    let done = Command::new("docker").args(["cp", from, &to]).output();
    let done = done.unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{from}: {said}");
}

#[test]
fn inv_07_the_program_manages_a_real_machine() {
    let built = Command::new("docker")
        .args(["build", "--quiet", "--tag", IMAGE])
        .arg(format!("{HERE}/tests/machine"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{said}");
    let docker = Docker::new();
    docker.run("nats", NATS_IMAGE, &["--addr", "0.0.0.0"]);
    let bus = format!("{}:4222", docker.address("nats"));
    // systemd wants its own part of the control groups.
    let options = [
        "--privileged",
        "--cgroupns=private",
        "--tmpfs=/run",
        "--tmpfs=/tmp",
        "--env=container=docker",
    ];
    docker.run_with("fp1", &options, IMAGE, &[]);

    let deploy = format!("{HERE}/../../deploy");
    let config = std::fs::read_to_string(format!("{deploy}/config/fp-manager.conf")).unwrap();
    let config = config.lines().filter(|line| {
        let key = line.split(' ').next().unwrap_or("");
        !["site", "tls"].contains(&key)
    });
    let config = config.collect::<Vec<_>>().join("\n") + &format!("\nno-tls\nsite a {bus}\n");
    let file = std::env::temp_dir().join(format!("caudalis-fp-manager-{:x}", random()));
    std::fs::write(&file, config).unwrap();
    let root = |command: &str| docker.exec("fp1", "root", &["sh", "-c", command]).unwrap();
    root("mkdir -p /etc/caudalis /etc/polkit-1/rules.d /etc/sysusers.d");
    let program = env!("CARGO_BIN_EXE_caudalis-fp-manager");
    for (from, to) in [
        (program, "/usr/bin/caudalis-fp-manager"),
        (file.to_str().unwrap(), "/etc/caudalis/fp-manager.conf"),
        (
            &format!("{deploy}/config/fp-agent.conf"),
            "/etc/caudalis/fp-agent.conf",
        ),
        (
            &format!("{deploy}/systemd/caudalis.sysusers"),
            "/etc/sysusers.d/caudalis.conf",
        ),
        (
            &format!("{deploy}/systemd/caudalis-fp-manager.service"),
            "/etc/systemd/system/",
        ),
        (
            &format!("{deploy}/polkit/50-caudalis-manager.rules"),
            "/etc/polkit-1/rules.d/",
        ),
    ] {
        copy(&docker, from, to);
    }
    std::fs::remove_file(&file).unwrap();
    root(
        "chmod 644 /etc/caudalis/* /etc/polkit-1/rules.d/*.rules && chmod 755 /usr/bin/caudalis-fp-manager",
    );
    root(
        "until systemctl is-system-running 2>/dev/null | grep -qE 'running|degraded'; do sleep 0.2; done",
    );
    root("systemd-sysusers && systemctl daemon-reload && systemctl restart polkit");
    let started = docker.exec(
        "fp1",
        "root",
        &["systemctl", "start", "caudalis-fp-manager"],
    );
    let journal = || root("journalctl --no-pager --unit caudalis-fp-manager --lines 30");
    assert!(started.is_ok(), "{started:?} {}", journal());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut site = Site::new(bus);
        // It reads the machine.
        let known = |r: &MachineReport| r.load_permille.is_some() && runs(r, "agent");
        let report = site.report("the machine is known", known).await;
        assert!(report.system.starts_with("Debian"), "{report:#?}");
        assert!(report.processors > 0 && !report.kernel.is_empty());
        assert!(report.memory_available_bytes.unwrap() < report.memory_bytes.unwrap());
        assert!(report.storage_free_bytes.unwrap() < report.storage_bytes.unwrap());
        let address = docker.address("fp1");
        let has = |a: &str| report.addresses.iter().any(|b| b.address.starts_with(a));
        assert!(has(&address), "{report:#?}");
        let agent = service(&report, "agent");
        assert!(agent.memory_bytes.unwrap() > 0 && agent.since_ms.unwrap() > 0);
        // At its first start it has switched off what no sign needs.
        assert!(runs(&report, "sample") && !runs(&report, "rta"));
        assert!(!service(&report, "rta").enabled);

        let pid = || root("systemctl show --property=MainPID --value caudalis-fp-agent");
        let before = pid();
        let restart = |name: &str| What::RestartService(name.into());
        assert_eq!(site.order(restart("agent")).await, "");
        site.report("the agent runs again", |r| {
            runs(r, "agent") && pid() != before
        })
        .await;

        let switch = |on| {
            What::SwitchFeature(SwitchFeature {
                name: "rta".into(),
                on,
            })
        };
        assert_eq!(site.order(switch(true)).await, "");
        site.report("rta is on", |r| runs(r, "rta")).await;
        assert_eq!(site.order(switch(false)).await, "");
        site.report("rta is off", |r| !runs(r, "rta")).await;
        // It stays off, also when the machine starts everything.
        root("systemctl start caudalis-driver-rta");
        let state = root("systemctl show --property=ActiveState --value caudalis-driver-rta");
        assert_eq!(state, "inactive");

        // Its rights end with what is listed.
        for unit in ["secret", "caudalis-fp-manager"] {
            let stop = ["systemctl", "--no-ask-password", "stop", unit];
            let stopped = docker.exec("fp1", "caudalis-manager", &stop);
            assert!(stopped.is_err(), "{unit}: {stopped:?}");
        }
        let mask = [
            "systemctl",
            "--no-ask-password",
            "disable",
            "caudalis-fp-agent",
        ];
        assert!(docker.exec("fp1", "caudalis-manager", &mask).is_err());

        // Itself: the answer leaves first.
        let pid = || root("systemctl show --property=MainPID --value caudalis-fp-manager");
        let before = pid();
        assert_eq!(site.order(restart("manager")).await, "");
        site.report("the manager is back", |r| {
            pid() != before && runs(r, "manager")
        })
        .await;

        // The whole machine. Here that ends the container.
        assert_eq!(
            site.order(What::RestartMachine(true)).await,
            "",
            "{}",
            journal()
        );
        for _ in 0..100 {
            if docker.exec("fp1", "root", &["true"]).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("the machine still runs");
    });
}
