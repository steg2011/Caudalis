//! The administrator's program. `deploy/config/cli.conf` explains its settings.

use std::io::Write;
use std::process::ExitCode;

use caudalis_cli::{Failure, USAGE, read_settings_file, run};
use caudalis_host::SystemClock;

fn main() -> ExitCode {
    let (mut out, mut errors) = (std::io::stdout(), std::io::stderr());
    let told = match work() {
        Ok(text) => writeln!(out, "{}", text.trim_end()),
        Err(error) => {
            let _ = writeln!(errors, "error: {error}");
            return ExitCode::FAILURE;
        }
    };
    ExitCode::from(u8::from(told.is_err()))
}

fn work() -> Result<String, Failure> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let file = match arguments[..] {
        ["--settings", file, ..] => {
            arguments.drain(..2);
            file.to_owned()
        }
        _ => std::env::var("CAUDALIS_CLI").unwrap_or_else(|_| "/etc/caudalis/cli.conf".to_owned()),
    };
    if matches!(arguments[..], [] | ["help" | "--help" | "-h", ..]) {
        return Ok(USAGE.to_owned());
    }
    // Who it was, for the others. The database knows for certain only who may write.
    let author = ["SUDO_USER", "USER"].iter();
    let author = author.filter_map(|name| std::env::var(name).ok()).next();
    let author = author.unwrap_or_else(|| "unknown".to_owned());
    let settings = read_settings_file(file.as_ref())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let clock = SystemClock::new()?;
    runtime.block_on(run(&settings, &clock, &author, &arguments))
}
