//! The program `caudalis`, with which an administrator looks after an installation.
//!
//! What belongs here: commands that a person or a script gives, which ask nodes through the
//! operator API and write to the database. What does not: anything that must go on by itself.

mod config;
mod gate;
mod handover;
mod history;
mod look;
mod nodes;
mod settings;
mod upgrade;

use caudalis_host::Clock;
use look::Look;
pub use nodes::Nodes;
pub use settings::{Settings, read_settings_file};

/// Anything that a person has to read.
pub type Failure = Box<dyn std::error::Error>;

/// What the program can do.
pub const USAGE: &str = "usage: caudalis [--settings FILE] COMMAND

  status                 how every node is, and what somebody should look at
  handover SITE          move control there. To a newer release or road only if every node there has
                         given the same results as the node in control for long enough
  handover SITE --override REASON
                         the same, though the results differ, because they are meant to. Only this once.
                         The history says who did it and why
  upgrade                which step of an upgrade comes next. Changes nothing

  config add FILE NOTE   check a road.conf and add it as a new version
  config group SIGN...   add a version in which these speed signs act together, or the one alone
  config ungroup SIGN... add a version in which the distance decides about them again
  config list            every version, and which site is to run which
  config show VERSION    the text of a version
  config stage VERSION   give a version to the site that is not in control
  config finish          give it to the other site, once the first is in control with it
  config revert          take the last version away again, wherever it is
  config migrate         bring the database up to date, before the nodes of a new release

  history events FROM UNTIL           what operators and nodes did, and alarms
  history sign SIGN FROM UNTIL        what a sign showed, and why
  history station STATION FROM UNTIL  what a detector station measured
  history keep DAYS                   how long to keep measurements
  history migrate                     bring the databases up to date, as above

History comes from the databases of both sites. A time is one that Postgres can read, such as
`2026-12-24 17:30` or `yesterday`. It is UTC, unless it says otherwise.

The settings are in /etc/caudalis/cli.conf, or in the file that CAUDALIS_CLI names.";

/// Does what the arguments say, and returns what to print.
pub async fn run(
    settings: &Settings,
    clock: &dyn Clock,
    author: &str,
    arguments: &[&str],
) -> Result<String, Failure> {
    match arguments {
        ["status"] => Ok(Look::at(&settings.nodes).await.text()),
        ["handover", site] => handover::run(settings, clock, site, None).await,
        ["handover", site, "--override", reason] => {
            handover::run(settings, clock, site, Some(reason)).await
        }
        ["upgrade"] => upgrade::run(settings, clock).await,
        ["config", rest @ ..] => config::run(settings, author, rest).await,
        ["history", rest @ ..] => history::run(settings, rest).await,
        _ => Err(USAGE.into()),
    }
}
