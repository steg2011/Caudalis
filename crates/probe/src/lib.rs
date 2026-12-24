//! Measures what ADR 0001 promises: once a second it does what an operator at a console does,
//! commands a sign, and keeps count (spec 013).
//!
//! What belongs here: asking, counting and the report.
//!
//! What does not: the command itself. The node in control makes it, and only that node knows
//! what became of it.

mod ask;
mod report;
mod run;
mod settings;

pub use ask::{Outcome, Trouble, ask};
pub use report::{Day, End, Interruption, Report};
pub use run::{report_of, run};
pub use settings::{Settings, read_settings_file};
