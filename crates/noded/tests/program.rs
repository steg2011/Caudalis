//! Spec 009, AC2 and AC3: the program itself, as systemd starts it. Nothing that it needs is there.
#![allow(clippy::unwrap_used)]

#[path = "../../host/tests/common/program.rs"]
mod program;

use program::Program;

const EXE: &str = env!("CARGO_BIN_EXE_caudalis-node");

const NODE: &str = "node a1
network n
installation lab
no-tls
site-node a1 a 127.0.0.1:1
site-node b1 b 127.0.0.1:2
etcd http://127.0.0.1:3
event-log DIR/events
road DIR/road.conf
operators DIR/operators.conf
api 127.0.0.1:0
health 127.0.0.1:HEALTH
";

#[test]
fn a_node_that_is_alone_lives_and_is_not_ready() {
    let files = [
        (
            "road.conf",
            include_str!("../../../deploy/config/road.conf"),
        ),
        ("operators.conf", ""),
    ];
    let program = Program::start(EXE, "node", NODE, &files);
    program.lives_but_is_not_ready();
    program.tells(&[
        "caudalis_healthy 1",
        "caudalis_ready 0",
        "caudalis_in_control 0",
        r#"caudalis_commands_total{result="issued"} 0"#,
        r#"caudalis_alarms_total{kind="drift"} 0"#,
        r#"caudalis_bus_connected{node="a1"} 0"#,
        r#"caudalis_bus_connected{node="b1"} 0"#,
        r#"caudalis_field_processors{state="connected"} 0"#,
        r#"caudalis_lease_store_answers{member="http://127.0.0.1:3"} 0"#,
        "caudalis_log_behind_seconds 0",
        "caudalis_road_refused 0",
        "caudalis_road_waits 0",
    ]);
}

#[test]
fn a_mistake_keeps_it_from_starting() {
    let error = Program::refused(EXE, "bad-node", &NODE.replace("network n", "network"), &[]);
    assert!(error.contains("line 2: network"), "{error}");
    let error = Program::refused(EXE, "no-road", NODE, &[("operators.conf", "")]);
    assert!(error.contains("road.conf"), "{error}");
}
