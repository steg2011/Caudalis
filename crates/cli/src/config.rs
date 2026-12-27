//! `caudalis config`: versions of the road, one site after the other (spec 011, A5).

use std::collections::BTreeSet;
use std::fmt::Write;

use caudalis_db::{Session, Standing, finish, revert, stage};
use caudalis_gateway::Routes;
use caudalis_noded::{moved, read_road, read_road_and_notes, regroup};
use caudalis_proto::{DeviceId, SiteId};

use crate::look::Look;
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
            let read = read_road_and_notes(&text).map_err(|error| format!("{file}: {error}"))?;
            let number = open().await?.add(author, note, &text).await?;
            // What an administrator should look at before the version is used.
            let (.., notes) = read;
            let notes: String = notes.iter().map(|note| format!("\nnote: {note}")).collect();
            Ok(format!("version {number}{notes}"))
        }
        // From the version of the site in control, which the other one is to get next (spec 036, A8).
        [which @ ("group" | "ungroup"), signs @ ..] if !signs.is_empty() => {
            let mut session = open().await?;
            let in_control = SiteId::new(settings.nodes.in_control().await?.site_id);
            let now = session.standing().await?;
            let now = now.get(&in_control).map_or(0, |now| now.version);
            if now == 0 {
                let file = "both sites run the road.conf of the installation: write a `group` line in it, and add \
                            it as a version";
                return Err(file.into());
            }
            let named: Vec<_> = signs.iter().copied().map(DeviceId::new).collect();
            let before = session.road(now).await?;
            let (text, ..) = regroup(&before, &named, *which == "ungroup")?;
            let note = format!("{which} {}", signs.join(" "));
            let number = session.add(author, &note, &text).await?;
            Ok(format!(
                "version {number}, made from version {now}\nNext: `caudalis config stage {number}`"
            ))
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
        ["show", number] => match version(number)? {
            0 => Err("version 0 is the road.conf of each node".into()),
            number => Ok(open().await?.road(number).await?),
        },
        ["stage", number] => {
            let number = version(number)?;
            let mut session = open().await?;
            // Checked again, because it may have been added with another release.
            let road = routes(&session, number).await?;
            let in_control = SiteId::new(settings.nodes.in_control().await?.site_id);
            let site = settings.nodes.other_than(&in_control)?;
            one_release(&Look::at(&settings.nodes).await)?;
            let now = session.standing().await?;
            let now = now.get(&in_control).copied().unwrap_or_default();
            if let Some(problem) = moved(&road, &routes(&session, now.version).await?) {
                return Err(problem.into());
            }
            let change = |now: &Standing| stage(now, &site, &in_control, number);
            let standing = session.assign(author, change).await?;
            let next = format!(
                "Next: `caudalis handover {site}`, which goes through once the nodes there have compared \
                 long enough"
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
            let standing = open().await?.assign(author, revert).await?;
            Ok(standing_text(&standing))
        }
        _ => Err(USAGE.into()),
    }
}

/// While two releases run, a new road at the old site would shut the way back to it.
fn one_release(look: &Look) -> Result<(), String> {
    let releases: BTreeSet<_> = look.answers().map(|(.., said)| &said.release).collect();
    if releases.len() > 1 {
        return Err(format!(
            "releases {releases:?} run now. Finish the upgrade first, or the way back would be shut"
        ));
    }
    Ok(())
}

/// Reads and checks a version. The file of the installation is not here to be read.
async fn routes(session: &Session, version: u64) -> Result<Routes, Failure> {
    if version == 0 {
        return Ok(Routes::new());
    }
    let text = session.road(version).await?;
    let read = read_road(&text).map_err(|error| format!("version {version}: {error}"))?;
    Ok(read.1)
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
        text += "both sites: version 0, the file of the installation\n";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::tests::look;

    #[test]
    fn no_road_is_staged_during_an_upgrade() {
        assert_eq!(one_release(&look("1.0")), Ok(()));
        let upgrade = look("1.0").with(&["b1"], |said| said.release = "1.1".into());
        assert!(one_release(&upgrade).is_err());
    }
}
