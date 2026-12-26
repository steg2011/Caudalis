//! The operator interface on a simulated road: `caudalis-demo [ADDRESS] [PROTOCOL] [DIRECTORY]`. `just demo`
//! runs it. The protocol is that of the signs: `rta`, `ntcip` or `mixed`.

use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use caudalis_api::{Api, ApiConfig, Operator, Operators, Role, token_hash};
use caudalis_demo::{Demo, Protocol, pages};
use caudalis_host::{SystemClock, random};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("caudalis-demo: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let listen: SocketAddr = match arguments.next() {
        Some(address) => address.parse().map_err(|e| format!("{address}: {e}"))?,
        None => ([127, 0, 0, 1], 8080).into(),
    };
    let protocol: Protocol = arguments
        .next()
        .map_or(Ok(Protocol::default()), |p| p.parse())?;
    let interface = arguments.next().unwrap_or_else(|| "ui/dist".to_owned());

    println!("Starting the simulated motorways...");
    let demo = Demo::start(Arc::new(SystemClock::new()?), protocol)?;
    let pages = pages(demo.clone(), Path::new(&interface))?;
    // Another one each time, so that a page of somebody else cannot know it.
    let token = format!("{:016x}{:016x}", random(), random());
    let mut operators = Operators::default();
    let operator = Operator {
        name: "demo".to_owned(),
        role: Role::Administrator,
    };
    operators.add(operator, token_hash(&token));
    let config = ApiConfig {
        listen,
        tls: None,
        operators,
        history: None,
        pages: Some(pages),
    };
    let api = Api::start(demo, config).map_err(|e| format!("{listen}: {e}"))?;
    println!("Open this in a browser. Ctrl-C stops it.\n");
    println!("  http://{}/#token={token}\n", api.address());
    println!("Everything here is simulated. No real sign is connected.");
    loop {
        std::thread::park();
    }
}
