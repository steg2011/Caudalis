//! `caudalis config`: versions of the road, one site after the other (spec 011, A5).

use std::fmt::Write;

use caudalis_db::{NotNow, Session, Standing, finish, revert, stage};
use caudalis_noded::read_road;
use caudalis_proto::SiteId;

use crate::{Failure, Settings, USAGE};

pub async fn run(settings: &Settings, author: &str, arguments: &[&str]) -> Result<String, Failure> {
    let open = async || -> Result<Session, Failure> {
        let database = settings.database.as_ref();
        let database = database.ok_or("the settings name no database")?;
        Ok(database.connect().await?)
    };
    let version = |word: &str| -> Result<u64, Failure> {
        let number = word.parse();
        number.map_err(|_| format!("{word:?} is not the number of a version").into())
    };
    match arguments {
        ["migrate"] => {
            let changes = open().await?.migrate().await?;
            Ok(format!("{changes} changes made"))
        }
        ["add", file, note] => {
            let text = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
            // A version is never changed, so a mistake in it would stay for ever.
            read_road(&text).map_err(|error| format!("{file}: {error}"))?;
            let number = open().await?.add(author, note, &text).await?;
            Ok(format!("version {number}"))
        }
        ["list"] => {
            let session = open().await?;
            let mut text = standing_text(&session.standing().await?);
            for version in session.versions().await? {
                let (number, made_at) = (version.number, version.made_at);
                writeln!(
                    text,
                    "{number}  {made_at}  {}  {}",
                    version.author, version.note
                )?;
            }
            Ok(text)
        }
        ["show", number] => Ok(open().await?.road(version(number)?).await?),
        ["stage", number] => {
            let number = version(number)?;
            let mut session = open().await?;
            // This release must be able to read it too, whichever added it.
            let text = session.road(number).await?;
            read_road(&text).map_err(|error| format!("version {number}: {error}"))?;
            let in_control = SiteId::new(settings.nodes.in_control().await?.site_id);
            let site = settings.nodes.other_than(&in_control)?;
            let change = |now: &Standing| stage(now, &site, &in_control, number);
            let standing = session.assign(author, change).await?;
            let next = format!(
                "Next: see in the status that site {site} runs it and compares well, and hand over."
            );
            Ok(standing_text(&standing) + &next)
        }
        ["finish"] => {
            let mut session = open().await?;
            let node = settings.nodes.in_control().await?;
            let in_control = SiteId::new(node.site_id);
            let other = settings.nodes.other_than(&in_control)?;
            let runs = node.road.unwrap_or_default().assignment;
            let change = |now: &Standing| finish(now, &in_control, runs, &other);
            Ok(standing_text(&session.assign(author, change).await?))
        }
        // It asks nobody. It is for when something is wrong.
        ["revert"] => {
            let standing = open().await?.assign(author, back).await?;
            Ok(standing_text(&standing))
        }
        _ => Err(USAGE.into()),
    }
}

fn back(now: &Standing) -> Result<Vec<(SiteId, u64, Option<u64>)>, NotNow> {
    revert(now)
}

fn standing_text(standing: &Standing) -> String {
    let mut text = String::new();
    for (site, assigned) in standing {
        text += &format!("site {site}: version {}", assigned.version);
        if let Some(previous) = assigned.previous {
            text += &format!(", before that {previous}");
        }
        text += "\n";
    }
    if standing.is_empty() {
        text += "both sites run the file of the installation\n";
    }
    text
}
