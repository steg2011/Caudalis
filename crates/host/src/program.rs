use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::probe;

/// What somebody wants of a program.
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted {
    /// To run, with this configuration file.
    Run(PathBuf),
    /// To ask a program that runs whether it is well: `health 127.0.0.1:8081 [readyz]`.
    Probe(std::net::SocketAddr, String),
}

/// Reads the arguments and the variable `CAUDALIS_CONFIG`.
pub fn wanted(
    arguments: impl IntoIterator<Item = String>,
    config: Option<String>,
) -> Result<Wanted, &'static str> {
    const USAGE: &str = "usage: FILE, or CAUDALIS_CONFIG=FILE, or health ADDRESS [healthz|readyz]";
    let arguments: Vec<_> = arguments.into_iter().collect();
    let words: Vec<_> = arguments.iter().map(String::as_str).collect();
    match (words.as_slice(), config) {
        (["health", address, what @ ..], _) => {
            let what = match what {
                [] => "healthz",
                [what @ ("healthz" | "readyz")] => what,
                _ => return Err(USAGE),
            };
            let address = address.parse().map_err(|_| USAGE)?;
            Ok(Wanted::Probe(address, what.to_owned()))
        }
        ([file], _) if !file.starts_with('-') && *file != "health" => Ok(Wanted::Run(file.into())),
        ([], Some(file)) => Ok(Wanted::Run(file.into())),
        _ => Err(USAGE),
    }
}

/// The main function of our programs. `run` gets the text of the configuration file, and
/// returns only if the program cannot go on.
pub fn run_program(run: impl FnOnce(&str) -> Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    let wanted = wanted(
        std::env::args().skip(1),
        std::env::var("CAUDALIS_CONFIG").ok(),
    );
    let result = match wanted {
        Err(usage) => Err(usage.into()),
        Ok(Wanted::Probe(address, what)) => {
            // An error here is an answer too: nobody listens.
            let well = probe(address, &what).unwrap_or(false);
            return ExitCode::from(u8::from(!well));
        }
        Ok(Wanted::Run(file)) => std::fs::read_to_string(&file)
            .map_err(|error: io::Error| format!("{}: {error}", file.display()).into())
            .and_then(|text| run(&text)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Where a person who starts it by hand sees it, and in the journal.
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                format!("error: {error}\n").as_bytes(),
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn arguments_come_before_the_environment() {
        let wanted = |words: &str, config: Option<&str>| {
            super::wanted(
                words.split_whitespace().map(str::to_owned),
                config.map(str::to_owned),
            )
        };
        assert_eq!(
            wanted("a.conf", Some("b")),
            Ok(Wanted::Run("a.conf".into()))
        );
        assert_eq!(wanted("", Some("b")), Ok(Wanted::Run("b".into())));
        let here: std::net::SocketAddr = "127.0.0.1:81".parse().unwrap();
        assert_eq!(
            wanted("health 127.0.0.1:81", None),
            Ok(Wanted::Probe(here, "healthz".into()))
        );
        assert_eq!(
            wanted("health 127.0.0.1:81 readyz", None),
            Ok(Wanted::Probe(here, "readyz".into()))
        );
        for wrong in [
            "",
            "--help",
            "a b",
            "health",
            "health x",
            "health 127.0.0.1:81 x",
        ] {
            assert!(wanted(wrong, None).is_err(), "{wrong}");
        }
    }
}
