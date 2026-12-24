//! Spec 009, AC2 and AC3: the program itself, as systemd starts it. Nothing that it needs is there.
#![allow(clippy::unwrap_used)]

#[path = "../../host/tests/common/program.rs"]
mod program;

use program::Program;

const EXE: &str = env!("CARGO_BIN_EXE_caudalis-fp-agent");

const AGENT: &str = "field-processor fp1
state DIR/state
site a 127.0.0.1:1
cabinet-bus 127.0.0.1:2
no-tls
driver sample s1
device s1 speed 100
health 127.0.0.1:HEALTH
";

#[test]
fn an_agent_without_a_site_lives_and_is_not_ready() {
    let program = Program::start(EXE, "agent", AGENT, &[]);
    program.lives_but_is_not_ready();
}

#[test]
fn a_mistake_keeps_it_from_starting() {
    let error = Program::refused(EXE, "bad-agent", &AGENT.replace("speed 100", "speed"), &[]);
    assert!(error.contains("line 7: device"), "{error}");
    // It could never save, and so would refuse every command.
    let config = AGENT.replace("DIR/state", "DIR/nowhere/state");
    let error = Program::refused(EXE, "no-state", &config, &[]);
    assert!(error.contains("there is no directory"), "{error}");
}
