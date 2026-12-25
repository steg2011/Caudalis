//! `caudalis upgrade`: which step of ADR 0011 comes next (spec 014, A1).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_core::compare_releases;
use caudalis_db::merge;
use caudalis_host::{Clock, utc};
use caudalis_proto::log::AuditEntry;
use caudalis_proto::log::audit_entry::What;
use caudalis_proto::{NodeId, SiteId, Timestamp};

use crate::gate::{gate, notes, reasons, steps, way_past};
use crate::look::Look;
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
    let active = look.in_control().ok().map(|(_, active)| active);
    let entries = merge(found).entries;
    let since = active.and_then(|active| in_control_since(&entries, &active.release, active.epoch));
    let steps = active.map_or(0, |active| steps(active, settings.shadow_steps));
    text += &next_step(&look, steps, settings.soak, since, now)?;
    Ok(text)
}

/// Since when this release has been in control without another one in between, up to this epoch.
/// `None` if nobody knows. If the history of a site is missing here, it is a later moment, so that
/// nobody ends the soak period too early.
fn in_control_since(entries: &[AuditEntry], release: &str, epoch: u64) -> Option<Timestamp> {
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by_key(|entry| entry.at_ms);
    let mut running: BTreeMap<&str, &str> = BTreeMap::new();
    // Epochs have an order whatever the clocks say.
    let mut taken = BTreeMap::new();
    for entry in entries {
        match &entry.what {
            Some(What::Started(started)) => {
                running.insert(&entry.node, &started.release);
            }
            Some(What::ControlTaken(epoch)) => {
                // One whose start is not in the history may have been of any release.
                let ours = running.get(entry.node.as_str()) == Some(&release);
                taken.insert(*epoch, (ours, entry.at_ms));
            }
            _ => {}
        }
    }
    let epochs = (0..=epoch).rev();
    let ours = epochs.map_while(|epoch| taken.get(&epoch).filter(|(ours, _)| *ours));
    ours.last().map(|(_, at_ms)| Timestamp::from_millis(*at_ms))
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
            let there = look.nodes.iter().filter(|(_, (at, _))| at == standby);
            let silent = there
                .filter(|(_, (_, said))| said.is_err())
                .map(|(id, _)| id);
            let silent: Vec<_> = silent.collect();
            if !silent.is_empty() {
                text += &format!(
                    "Every node that answers runs release {one}.\nNext: find out what is wrong with \
                     {}. Site {standby} may hold the way back\n",
                    names(&silent)
                );
                return Ok(text);
            }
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
        let gate = gate(look, active, standby, steps);
        let reasons = reasons(&gate);
        for note in notes(look, active, standby) {
            text += &format!("note: {note}\n");
        }
        text += &match reasons.is_empty() {
            true => format!("The gate is open.\nNext: caudalis handover {standby}\n"),
            false => format!("The gate is shut:\n  {}\n", reasons.join("\n  ")),
        };
        if let Some(past) = way_past(&gate, standby) {
            text += &format!("{past}\n");
        }
        return Ok(text);
    }
    let shut = reasons(&gate(look, active, standby, steps));
    let back = match shut.is_empty() {
        true => format!("The way back, at once: caudalis handover {standby}\n"),
        false => format!("The way back is SHUT:\n  {}\n", shut.join("\n  ")),
    };
    let left = behind(site);
    if !left.is_empty() && of(standby, Ordering::Equal, new).is_empty() {
        // It went first at the wrong site, and has taken control by itself.
        text += &format!(
            "WARNING: {} has taken control with release {new}, which no other node has. Nothing has \
             been compared with it.\nNext: caudalis handover {standby}, and then put release {old} \
             back on it\n{back}",
            active.node_id
        );
        return Ok(text);
    }
    if !left.is_empty() {
        text += &format!(
            "Next: put release {new} on {} too, beside the node in control\n",
            names(&left)
        );
        return Ok(text);
    }
    let left = behind(standby);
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
        // It took over, and no other node has it.
        let alone = look("1.0").with(&["a1"], |said| said.release = "1.1".into());
        let text = step(&alone, None);
        assert!(
            text.contains("WARNING: a1 has taken control with release 1.1"),
            "{text}"
        );
        assert!(text.contains("Next: caudalis handover b,"), "{text}");
        // The other site may have the old release still, but nobody can ask.
        let silent = look("1.0").without("b1").without("b2");
        let text = step(&silent, None);
        assert!(
            text.contains("Next: find out what is wrong with b1 and b2"),
            "{text}"
        );
        assert!(!text.contains("put the new release"), "{text}");
        let gone = look("1.0").without("b2");
        assert!(step(&gone, None).starts_with("b2 does not answer"));
        let three = look("1.0")
            .with(&["b1"], |said| said.release = "1.1".into())
            .with(&["b2"], |said| said.release = "1.2".into());
        assert!(step(&three, None).contains("3 releases at once"));
        let nobody = look("1.0").with(&["a1"], |said| said.in_control = false);
        assert!(step(&nobody, None).contains("no node says"));
    }

    /// AC4: the program does not promise a way back that is shut.
    #[test]
    fn a_way_back_that_is_shut_is_told() {
        let soak = look("1.0").with(&["a1", "a2"], |said| said.release = "1.1".into());
        assert!(step(&soak, None).ends_with("The way back, at once: caudalis handover b\n"));
        let nobody = soak.with(&["b1", "b2"], |said| said.ready = false);
        let text = step(&nobody, None);
        assert!(
            text.contains("SHUT:\n  no node at site b is ready"),
            "{text}"
        );
        // Somebody staged a road there meanwhile.
        let staged = nobody.with(&["b1", "b2"], |said| {
            said.ready = true;
            let road = said.road.as_mut().unwrap();
            (road.version, road.assignment) = (2, 2);
        });
        let text = step(&staged, None);
        assert!(text.contains("The way back is SHUT:\n  b1: "), "{text}");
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
        let since = |entries: &[AuditEntry], release: &str, epoch: u64| {
            in_control_since(entries, release, epoch).map(Timestamp::as_millis)
        };
        assert_eq!(since(&entries, "1.1", 5), Some(7));
        assert_eq!(since(&entries, "1.0", 5), None);
        // The last change of control is not in the history yet.
        assert_eq!(since(&entries, "1.1", 6), None);
        entries.reverse();
        assert_eq!(since(&entries, "1.1", 5), Some(7));
        // Without the history of site a, nobody hears that it had control in between.
        let mut half = entries.clone();
        half.retain(|entry| entry.node != "a1");
        assert_eq!(since(&half, "1.1", 5), Some(7));
        entries.push(entry("a2", What::ControlTaken(6)));
        assert_eq!(since(&entries, "1.1", 6), None, "nobody knows what a2 ran");
        assert_eq!(since(&[], "1.1", 5), None);
    }
}
