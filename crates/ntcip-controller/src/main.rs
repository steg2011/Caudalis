//! Runs a simulated sign controller at a UDP port.
//!
//! ```text
//! caudalis-ntcip-controller 127.0.0.1:1610 public vms:3x18
//! caudalis-ntcip-controller 127.0.0.1:1610 public lums:48x48 full
//! ```
//!
//! The words are the address, the community, the sign with its rows or lines first, and the
//! colours: `one`, `classic`, or `full` for 24 bits. Each change of what the sign shows is drawn
//! on the standard output.

use std::io::Write;
use std::time::Duration;

use caudalis_host::{Clock, SystemClock, random};
use caudalis_ntcip_controller::{Colours, Controller, ControllerConfig, Model};
use tokio::net::UdpSocket;
use tokio::time::interval;

const USAGE: &str = "usage: HOST:PORT COMMUNITY SIGN [COLOURS], a sign like vms:3x18, lums:48x48 \
                     or vss:48x48, rows first, and the colours one, classic or full";

/// How often it looks whether the sign has changed by itself.
const LOOK: Duration = Duration::from_millis(50);

/// The longest datagram that there is.
const DATAGRAM: usize = 65_535;

fn sign(text: &str) -> Option<Model> {
    let (kind, size) = text.split_once(':')?;
    let (rows, columns) = size.split_once('x')?;
    let (rows, columns) = (rows.parse().ok()?, columns.parse().ok()?);
    if rows == 0 || columns == 0 {
        return None;
    }
    match kind {
        "vms" => Some(Model::Vms {
            lines: rows,
            columns,
        }),
        "lums" => Some(Model::Lums { rows, columns }),
        "vss" => Some(Model::Vss { rows, columns }),
        _ => None,
    }
}

/// Reads the arguments: where to listen, and how the controller is set up.
fn arguments(words: &[String]) -> Option<(&str, ControllerConfig)> {
    let [listen, community, model, colours @ ..] = words else {
        return None;
    };
    let colours = match colours {
        [] => Colours::Classic,
        [one] => match one.as_str() {
            "one" => Colours::One,
            "classic" => Colours::Classic,
            "full" => Colours::Full,
            _ => return None,
        },
        _ => return None,
    };
    let config = ControllerConfig {
        model: sign(model)?,
        colours,
        community: community.clone(),
        volatile_messages: 32,
        changeable_messages: 32,
        graphics: 32,
        graphic_block: 512,
        busy: Duration::from_millis(100),
    };
    Some((listen, config))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<_> = std::env::args().skip(1).collect();
    let (listen, config) = arguments(&words).ok_or(USAGE)?;
    let clock = SystemClock::new()?;
    let socket = UdpSocket::bind(listen).await?;
    writeln!(std::io::stdout(), "listening on {}", socket.local_addr()?)?;

    let mut controller = Controller::new(config, random());
    let mut before = None;
    let mut buffer = vec![0; DATAGRAM];
    let mut look = interval(LOOK);
    loop {
        tokio::select! {
            received = socket.recv_from(&mut buffer) => {
                let (count, from) = received?;
                let datagram = buffer.get(..count).unwrap_or(&[]);
                if let Some(answer) = controller.receive(clock.now(), datagram) {
                    // A station that cannot be reached asks again, or it does not.
                    let _ = socket.send_to(&answer, from).await;
                }
            }
            _ = look.tick() => {}
        }
        let face = Some(controller.face(clock.now()));
        if face != before {
            if let Some(face) = &face {
                writeln!(std::io::stdout(), "{face}\n")?;
            }
            before = face;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Option<(String, ControllerConfig)> {
        let words: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        arguments(&words).map(|(listen, config)| (listen.to_owned(), config))
    }

    #[test]
    fn the_arguments() {
        let (listen, config) = read("localhost:1 public vms:3x18").unwrap();
        assert_eq!((&*listen, &*config.community), ("localhost:1", "public"));
        assert_eq!(config.colours, Colours::Classic);
        let model = Model::Vms {
            lines: 3,
            columns: 18,
        };
        assert_eq!(config.model, model);
        let (_, config) = read("localhost:1 public lums:48x32 full").unwrap();
        assert_eq!(config.colours, Colours::Full);
        let model = Model::Lums {
            rows: 48,
            columns: 32,
        };
        assert_eq!(config.model, model);
        for wrong in [
            "",
            "localhost:1 public",
            "localhost:1 public tv:3x18",
            "localhost:1 public vms:3",
            "localhost:1 public vms:0x18",
            "localhost:1 public vms:3x18 grey",
            "localhost:1 public vms:3x18 one more",
        ] {
            assert!(read(wrong).is_none(), "{wrong}");
        }
    }
}
