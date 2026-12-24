//! Checks a running driver against the contract (spec 007, A11). It shows values on the
//! driver's signs, so use it on a test bench only.
//!
//! `caudalis-conformance <bus server> <driver> <device>=<speed|lane|message>...`
//!
//! `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE` and `CAUDALIS_TLS_KEY` name the files
//! with which it proves to be the field processor agent.

use std::process::ExitCode;
use std::sync::Arc;

use caudalis_host::{SystemClock, Tls, check_server, token};
use caudalis_plugin_sdk::{TestSign, check_driver_at};
use caudalis_proto::DeviceId;
use caudalis_proto::field::LaneState;
use caudalis_proto::field::output_value::Value;

type Error = Box<dyn std::error::Error>;

fn sign(argument: &str) -> Result<TestSign, Error> {
    let (device, kind) = argument.split_once('=').ok_or("a device without a kind")?;
    let values = match kind {
        "speed" => [50, 80].map(|kmh| Value::SpeedKmh(kmh).into()),
        "lane" => [LaneState::Closed, LaneState::Open].map(|lane| Value::Lane(lane.into()).into()),
        "message" => ["TEST 1", "TEST 2"].map(|text| Value::Text(text.into()).into()),
        _ => return Err(format!("no such kind: {kind}").into()),
    };
    Ok(TestSign {
        device: DeviceId::new(token(device)?),
        values,
    })
}

async fn check() -> Result<Vec<String>, Error> {
    let mut arguments = std::env::args().skip(1);
    let usage = "arguments: <bus server> <driver> <device>=<speed|lane|message>...";
    let server = arguments.next().ok_or(usage)?;
    let driver = arguments.next().ok_or(usage)?;
    check_server(&server)?;
    token(&driver)?;
    let signs = arguments.map(|a| sign(&a)).collect::<Result<Vec<_>, _>>()?;
    if signs.is_empty() {
        return Err(usage.into());
    }
    let clock = Arc::new(SystemClock::new()?);
    Ok(check_driver_at(server, Tls::from_environment()?, &driver, clock, &signs).await)
}

#[tokio::main(flavor = "current_thread")]
#[allow(clippy::print_stdout, clippy::print_stderr)]
async fn main() -> ExitCode {
    match check().await {
        Ok(broken) if broken.is_empty() => {
            println!("it keeps to the contract");
            ExitCode::SUCCESS
        }
        Ok(broken) => {
            for rule in broken {
                println!("broken: {rule}");
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}
