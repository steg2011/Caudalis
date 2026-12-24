//! The availability probe. Its first argument, or `CAUDALIS_CONFIG`, names the configuration
//! file, which `deploy/config/probe.conf` explains. `caudalis-probe report FILE` shows what it
//! has measured.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use caudalis_host::{Clock, SystemClock, run_program, start_logging};
use caudalis_probe::{read_settings_file, report_of, run};

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("report") {
        let file = arguments.next();
        let file = file.or_else(|| std::env::var("CAUDALIS_CONFIG").ok());
        return match report(file) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = writeln!(std::io::stderr(), "error: {error}");
                ExitCode::FAILURE
            }
        };
    }
    run_program(work, |_| Err("it has no bus".into()))
}

/// What the program has saved so far, which may be a few seconds old. It need not run.
fn report(file: Option<String>) -> Result<(), Failure> {
    let file = file.ok_or("usage: report FILE, with the configuration file")?;
    let now = SystemClock::new()?.now().wall;
    let text = std::fs::read_to_string(&file).map_err(|error| format!("{file}: {error}"))?;
    Ok(write!(std::io::stdout(), "{}", report_of(&text, now)?)?)
}

fn work(settings: &str) -> Result<(), Failure> {
    let settings = read_settings_file(settings)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new()?);
    start_logging(clock.clone(), format!("probe-{}", settings.site));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(run(settings, clock))?)
}
