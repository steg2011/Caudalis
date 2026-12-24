//! Spec 016: the program itself, as systemd starts it. No node is there.
#![allow(clippy::unwrap_used)]

#[path = "../../host/tests/common/program.rs"]
mod program;

use program::Program;

const EXE: &str = env!("CARGO_BIN_EXE_caudalis-probe");

const PROBE: &str = "site a
node a1 127.0.0.1:1
state DIR/report
token DIR/token
no-tls
health 127.0.0.1:HEALTH
";

#[test]
fn a_probe_that_reaches_nobody_counts_an_interruption() {
    let program = Program::start(EXE, "probe", PROBE, &[("token", "t")]);
    let failed = r#"caudalis_probes_total{result="failed"} "#;
    let of = |page: &str, name: &str| -> f64 {
        let line = page.lines().find_map(|line| line.strip_prefix(name));
        line.map_or(0.0, |value| value.trim().parse().unwrap())
    };
    let page = program.tells_until(|page| of(page, failed) >= 3.0);
    assert!(of(&page, "caudalis_interruption_seconds ") >= 1.0, "{page}");
    assert_eq!(
        of(&page, r#"caudalis_probes_total{result="answered"} "#),
        0.0
    );
    let error = Program::refused(EXE, "bad-probe", &PROBE.replace("site a", "site"), &[]);
    assert!(error.contains("line 1: site"), "{error}");
}
