//! `caudalis upgrade`: which step of ADR 0011 comes next (spec 014, A1).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_db::merge;
use caudalis_host::{Clock, utc};
use caudalis_proto::log::AuditEntry;
use caudalis_proto::log::audit_entry::What;
use caudalis_proto::{NodeId, SiteId, Timestamp};

use crate::gate::{notes, reasons};
use crate::look::{Look, compare_releases};
use crate::{Failure, Settings};

pub async fn run(settings: &Settings, clock: &dyn Clock) -> Result<String, Failure> {
    let look = Look::at(&settings.nodes).await;
    let now = clock.now().wall;
    let mut found = Vec::new();
    let mut text = String::new();
    for (site, database) in &settings.history {
        let read = async { database.history().await?.takeovers(now).await };
        match read.await {
            Ok(entries) => found.push(entries),
            Err(error) => text += &format!("The history of site {site} is missing here: {error}\n"),
        }
    }
    let release = look.in_control().map(|(_, active)| active.release.clone());
    let since = release.ok();
    let since = since.and_then(|release| in_control_since(&merge(found).entries, &release));
    text += &next_step(&look, settings.shadow_steps, settings.soak, since, now)?;
    Ok(text)
}

/// Since when this release has been in control without another one in between. `None` if nobody
/// knows.
fn in_control_since(entries: &[AuditEntry], release: &str) -> Option<Timestamp> {
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by_key(|entry| entry.at_ms);
    let mut running: BTreeMap<&str, &str> = BTreeMap::new();
    let mut since = None;
    for entry in entries {
        match &entry.what {
            Some(What::Started(started)) => {
                running.insert(&entry.node, &started.release);
            }
            Some(What::ControlTaken(_)) => match running.get(entry.node.as_str()) {
                Some(of) if *of == release => {
                    since = since.or(Some(Timestamp::from_millis(entry.at_ms)));
                }
                // One whose start is not in the history may have been of any release.
                _ => since = None,
            },
            _ => {}
        }
    }
    since
}

/// What to do next.
fn next_step(
    look: &Look,
    steps: u64,
    soak: Duration,
    since: Option<Timestamp>,
    now: Timestamp,
) -> Result<String, String> {
    let (site, active) = look.in_control()?;
    let standby = look.sites().into_iter().find(|other| *other != site);
    let standby = standby.ok_or("there is no other site")?;
    let mut text = String::new();
    for (id, (_, said)) in &look.nodes {
        if let Err(error) = said {
            text += &format!("{id} does not answer, so its release is unknown: {error}\n");
        }
    }
    let mut releases: Vec<_> = look.answers().map(|(.., said)| &said.release).collect();
    releases.sort_by(|a, b| compare_releases(a, b));
    releases.dedup();
    let of = |at: &SiteId, order: Ordering, than: &str| -> Vec<&NodeId> {
        let there = look.answers().filter(|(_, site, _)| *site == at);
        let such = there.filter(|(.., said)| compare_releases(&said.release, than) == order);
        such.map(|(id, ..)| id).collect()
    };
    let (old, new) = match releases[..] {
        [one] => {
            let nodes = names(&of(standby, Ordering::Equal, one));
            text += &format!(
                "Every node that answers runs release {one}. An upgrade begins at site {standby}, \
                 which is not in control.\nNext: put the new release on {nodes}, one after the \
                 other\n"
            );
            return Ok(text);
        }
        [old, new] => (old, new),
        _ => {
            return Err(format!(
                "there are {} releases at once, {releases:?}, and each works only with the one \
                 before it",
                releases.len()
            ));
        }
    };
    text += &format!("An upgrade from release {old} to {new}.\n");
    let behind = |at| of(at, Ordering::Less, new);
    if active.release == *old {
        let early = of(site, Ordering::Greater, old);
        if !early.is_empty() {
            text += &format!(
                "WARNING: {} at site {site} has the new release already, although that site is in \
                 control. If it takes over, nothing has been compared.\nNext: put release {old} \
                 back there\n",
                names(&early)
            );
            return Ok(text);
        }
        let left = behind(standby);
        if !left.is_empty() {
            text += &format!("Next: put release {new} on {}\n", names(&left));
            return Ok(text);
        }
        let reasons = reasons(look, active, standby, steps);
        for note in notes(look, active, standby) {
            text += &format!("note: {note}\n");
        }
        text += &match reasons.is_empty() {
            true => format!("The gate is open.\nNext: caudalis handover {standby}\n"),
            false => format!("The gate is shut:\n  {}\n", reasons.join("\n  ")),
        };
        return Ok(text);
    }
    let left = behind(site);
    if !left.is_empty() {
        text += &format!(
            "Next: put release {new} on {} too, beside the node in control\n",
            names(&left)
        );
        return Ok(text);
    }
    let left = behind(standby);
    let back = format!("The way back, at once: caudalis handover {standby}\n");
    let days = soak.as_secs() / 86_400;
    let begun = !of(standby, Ordering::Equal, new).is_empty();
    let at = |moment: Timestamp| utc(moment.as_millis());
    text += &match since {
        _ if begun => format!("Next: put release {new} on {} too\n", names(&left)),
        Some(since) if now >= since + soak => format!(
            "Release {new} has been in control since {}, which is more than {days} days.\nNext: \
             put it on {}, one after the other\n{back}",
            at(since),
            names(&left)
        ),
        Some(since) => format!(
            "Release {new} has been in control since {}.\nNext: leave site {standby} as it is \
             until {}\n{back}",
            at(since),
            at(since + soak)
        ),
        None => format!(
            "The history does not tell since when release {new} is in control.\nNext: leave site \
             {standby} as it is for {days} days after the handover\n{back}"
        ),
    };
    Ok(text)
}

fn names(nodes: &[&NodeId]) -> String {
    let names: Vec<_> = nodes.iter().map(|id| id.as_str()).collect();
    names.join(" and ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::api::ShadowCount;
    use caudalis_proto::log::Started;

    use super::*;
    use crate::look::tests::look;

    const DAY: Duration = Duration::from_secs(86_400);
    const NOW: Timestamp = Timestamp::from_millis(1_800_000_000_000);

    fn step(look: &Look, since: Option<Timestamp>) -> String {
        next_step(look, 12, DAY * 7, since, NOW).unwrap_or_else(|error| error)
    }

    /// AC6: from the first node to the last.
    #[test]
    fn each_step_follows_from_what_the_nodes_say() {
        let upgrade = |look: Look, nodes: &[&str]| look.with(nodes, |s| s.release = "1.1".into());
        let old = look("1.0");
        assert!(step(&old, None).contains("Next: put the new release on b1 and b2, one after"));
        let one = upgrade(old, &["b1"]);
        assert!(step(&one, None).contains("Next: put release 1.1 on b2\n"));
        let both = upgrade(one, &["b2"]);
        let shut = step(&both, None);
        assert!(
            shut.contains("The gate is shut:\n  b1: has not worked beside"),
            "{shut}"
        );
        assert!(!shut.contains("Next"), "{shut}");
        let passed = both.with(&["b1", "b2"], |said| {
            said.shadow = vec![ShadowCount {
                release: "1.0".into(),
                compared: 12,
                agreed: 12,
                ..ShadowCount::default()
            }];
        });
        assert!(step(&passed, None).contains("open.\nNext: caudalis handover b\n"));

        let over = passed
            .with(&["a1"], |said| said.in_control = false)
            .with(&["b2"], |said| said.in_control = true);
        let back = "The way back, at once: caudalis handover a\n";
        let unknown = step(&over, None);
        assert!(
            unknown.contains("for 7 days after") && unknown.ends_with(back),
            "{unknown}"
        );
        let since = NOW - DAY * 6;
        let soak = step(&over, Some(since));
        let until = utc((NOW + DAY).as_millis());
        assert!(
            soak.contains(&format!("leave site a as it is until {until}")),
            "{soak}"
        );
        assert!(soak.ends_with(back));
        let done = step(&over, Some(NOW - DAY * 7));
        assert!(
            done.contains("Next: put it on a1 and a2, one after the other"),
            "{done}"
        );
        assert!(done.ends_with(back));
        let last = upgrade(over, &["a2"]);
        // The way back is half gone.
        assert!(step(&last, Some(since)).ends_with("Next: put release 1.1 on a1 too\n"));
        let all = step(&upgrade(last, &["a1"]), None);
        assert!(
            all.contains("Every node that answers runs release 1.1"),
            "{all}"
        );
        assert!(all.contains("begins at site a"), "{all}");
    }

    #[test]
    fn what_should_not_be_is_told() {
        let early = look("1.0").with(&["a2"], |said| said.release = "1.1".into());
        assert!(step(&early, None).contains("WARNING: a2 at site a"));
        // It took over, and the node beside it is behind.
        let behind = look("1.0").with(&["a1", "b1"], |said| said.release = "1.1".into());
        assert!(step(&behind, None).contains("put release 1.1 on a2 too, beside"));
        let gone = look("1.0").without("b2");
        assert!(step(&gone, None).starts_with("b2 does not answer"));
        let three = look("1.0")
            .with(&["b1"], |said| said.release = "1.1".into())
            .with(&["b2"], |said| said.release = "1.2".into());
        assert!(step(&three, None).contains("3 releases at once"));
        let nobody = look("1.0").with(&["a1"], |said| said.in_control = false);
        assert!(step(&nobody, None).contains("no node says"));
    }

    /// A9.
    #[test]
    fn the_soak_period_starts_with_the_last_change_of_release() {
        let mut at_ms = 0;
        let mut entry = |node: &str, what| {
            at_ms += 1;
            AuditEntry {
                node: node.into(),
                at_ms,
                what: Some(what),
                ..AuditEntry::default()
            }
        };
        let started = |release: &str| {
            What::Started(Started {
                release: release.into(),
                ..Started::default()
            })
        };
        let mut entries = vec![
            entry("a1", started("1.0")),
            entry("a1", What::ControlTaken(1)),
            entry("b1", started("1.1")),
            entry("b2", started("1.1")),
            entry("b1", What::ControlTaken(2)),
            // The way back, and forward again.
            entry("a1", What::ControlTaken(3)),
            entry("b1", What::ControlTaken(4)),
            entry("b2", What::ControlTaken(5)),
        ];
        let since = |entries: &[AuditEntry], release: &str| {
            in_control_since(entries, release).map(Timestamp::as_millis)
        };
        assert_eq!(since(&entries, "1.1"), Some(7));
        assert_eq!(since(&entries, "1.0"), None);
        entries.reverse();
        assert_eq!(since(&entries, "1.1"), Some(7));
        entries.push(entry("a2", What::ControlTaken(6)));
        assert_eq!(since(&entries, "1.1"), None, "nobody knows what a2 ran");
        assert_eq!(since(&[], "1.1"), None);
    }
}
