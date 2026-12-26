//! Spec 040, AC7: the driver in a process of its own, between a real bus and signs on UDP.
#![allow(clippy::unwrap_used)]

mod bench;

use std::fs;
use std::process::{Child, Command};
use std::sync::Arc;

use bench::{SIGNS, conformance_signs, serve};
use caudalis_host::{SystemClock, random};
use caudalis_integration::{Docker, NATS_IMAGE};
use caudalis_plugin_sdk::check_driver_at;

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn the_driver_in_a_process_of_its_own() {
    let docker = Docker::new();
    docker.run("nats", NATS_IMAGE, &["--addr", "0.0.0.0"]);
    let bus = format!("{}:4222", docker.address("nats"));
    let file = std::env::temp_dir().join(format!("caudalis-ntcip-{:x}.conf", random()));
    let kinds = ["message 3 18", "lane 48 48", "speed 32 40"];
    let config = SIGNS.iter().zip(kinds).map(|(sign, kind)| {
        let at = serve(sign);
        format!(
            "sign {sign} {at} {kind}\n\
             community secret\n\
             messages volatile 1 18\n\
             graphics 1 18\n"
        )
    });
    let config: String = config.collect();
    fs::write(&file, config).unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_caudalis-ntcip-dms"));
    program
        .env("CAUDALIS_DRIVER", "ntcip")
        .env("CAUDALIS_BUS", &bus)
        .env("CAUDALIS_NO_TLS", "1")
        .env("CAUDALIS_SIGNS", &file);
    let _driver = Killed(program.spawn().unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let clock = Arc::new(SystemClock::new().unwrap());
    let signs = conformance_signs();
    let broken = runtime.block_on(check_driver_at(bus, None, "ntcip", clock, &signs));
    fs::remove_file(&file).unwrap();
    assert_eq!(broken, Vec::<String>::new());
}
