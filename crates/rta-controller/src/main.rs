//! Runs a simulated sign controller at a TCP port. The packets are on the connection as they
//! would be on the line. There is one master at a time: a new connection replaces the old one,
//! but not the session.
//!
//! ```text
//! caudalis-rta-controller 127.0.0.1:4001 02 22 5A5A vms:3x18 lums:48x48 vss:48x48
//! ```
//!
//! The numbers are the address, the seed offset and the password offset, in hexadecimal. Then
//! come the signs, with their rows or lines first. It has no broadcast address. Each change of
//! what a sign shows is drawn on the standard output.

use std::io::Write;
use std::time::Duration;

use caudalis_host::{Clock, SystemClock, random};
use caudalis_rta_controller::{Controller, ControllerConfig, Model};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{interval, timeout};

const USAGE: &str = "usage: HOST:PORT ADDRESS SEED-OFFSET PASSWORD-OFFSET SIGN..., the numbers in \
                     hexadecimal, a sign like vms:3x18, lums:48x48 or vss:48x48, rows first";

/// How often it looks whether a sign has changed by itself.
const LOOK: Duration = Duration::from_millis(50);

/// A master that takes no answer for so long is gone.
const PATIENCE: Duration = Duration::from_secs(5);

fn sign(text: &str) -> Option<Model> {
    let (kind, size) = text.split_once(':')?;
    let (rows, columns) = size.split_once('x')?;
    let (rows, columns) = (rows.parse().ok()?, columns.parse().ok()?);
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
    let [listen, address, seed_offset, password_offset, signs @ ..] = words else {
        return None;
    };
    let config = ControllerConfig {
        address: u8::from_str_radix(address, 16).ok()?,
        broadcast: None,
        seed_offset: u8::from_str_radix(seed_offset, 16).ok()?,
        password_offset: u16::from_str_radix(password_offset, 16).ok()?,
        signs: signs.iter().map(|text| sign(text)).collect::<Option<_>>()?,
        session_timeout: Duration::from_secs(120),
    };
    (!config.signs.is_empty()).then_some((listen, config))
}

/// Waits for bytes of the master, for ever if there is none. No bytes means that it has gone.
async fn read(master: &mut Option<TcpStream>, buffer: &mut [u8]) -> usize {
    match master {
        Some(master) => master.read(buffer).await.unwrap_or(0),
        None => std::future::pending().await,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let words: Vec<_> = std::env::args().skip(1).collect();
    let (listen, config) = arguments(&words).ok_or(USAGE)?;
    let clock = SystemClock::new()?;
    let listener = TcpListener::bind(listen).await?;
    writeln!(std::io::stdout(), "listening on {}", listener.local_addr()?)?;

    let mut faces = vec![None; config.signs.len()];
    let mut controller = Controller::new(config, random());
    let mut master = None;
    let mut buffer = [0; 4096];
    let mut look = interval(LOOK);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                // One that was gone before it was accepted is no reason to stop.
                if let Ok((stream, _)) = accepted {
                    master = Some(stream);
                }
            }
            count = read(&mut master, &mut buffer) => {
                let bytes = buffer.get(..count).unwrap_or(&[]);
                let answer = controller.receive(clock.now(), bytes);
                let sent = match &mut master {
                    Some(master) if count > 0 => timeout(PATIENCE, master.write_all(&answer)).await,
                    _ => Ok(Err(std::io::ErrorKind::NotConnected.into())),
                };
                if !matches!(sent, Ok(Ok(()))) {
                    master = None;
                }
            }
            _ = look.tick() => {}
        }
        for (id, before) in (1..=u8::MAX).zip(&mut faces) {
            let face = controller.face(id, clock.now());
            if face != *before {
                if let Some(face) = &face {
                    writeln!(std::io::stdout(), "sign {id}:\n{face}\n")?;
                }
                *before = face;
            }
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
        let (listen, config) =
            read("localhost:1 0A 22 5A5A vms:3x18 lums:48x32 vss:40x48").unwrap();
        assert_eq!(listen, "localhost:1");
        assert_eq!((config.address, config.seed_offset), (0x0A, 0x22));
        assert_eq!(config.password_offset, 0x5A5A);
        let signs = [
            Model::Vms {
                lines: 3,
                columns: 18,
            },
            Model::Lums {
                rows: 48,
                columns: 32,
            },
            Model::Vss {
                rows: 40,
                columns: 48,
            },
        ];
        assert_eq!(config.signs, signs);
        for wrong in [
            "",
            "localhost:1 02 22 5A5A",
            "localhost:1 100 22 5A5A vms:3x18",
            "localhost:1 02 22 5A5A vms:3x256",
            "localhost:1 02 22 5A5A tv:3x18",
            "localhost:1 02 22 5A5A vms:3",
        ] {
            assert!(read(wrong).is_none(), "{wrong}");
        }
    }
}
