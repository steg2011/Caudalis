//! How the installation is, from what every node says of itself.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::api::{NodeStatus, RoadStatus, ShadowCount};
use caudalis_proto::{NodeId, SiteId};

use crate::Nodes;

/// What each node has said, or why it has not.
#[derive(Clone, Debug)]
pub struct Look {
    pub nodes: BTreeMap<NodeId, (SiteId, Result<NodeStatus, String>)>,
}

impl Look {
    /// Asks them all.
    pub async fn at(nodes: &Nodes) -> Self {
        let mut said = nodes.ask().await;
        let of = |(id, (site, _)): (&NodeId, &(SiteId, String))| {
            let answer = said.remove(id).unwrap_or_else(|| Err("no answer".into()));
            (id.clone(), (site.clone(), answer))
        };
        Self {
            nodes: nodes.all.iter().map(of).collect(),
        }
    }

    pub fn sites(&self) -> BTreeSet<&SiteId> {
        self.nodes.values().map(|(site, _)| site).collect()
    }

    /// The nodes that have answered.
    pub fn answers(&self) -> impl Iterator<Item = (&NodeId, &SiteId, &NodeStatus)> {
        let nodes = self.nodes.iter();
        nodes.filter_map(|(id, (site, said))| Some((id, site, said.as_ref().ok()?)))
    }

    /// The node in control. An error if that is not known for certain.
    pub fn in_control(&self) -> Result<(&SiteId, &NodeStatus), String> {
        let found: Vec<_> = self
            .answers()
            .filter(|(.., said)| said.in_control)
            .collect();
        match found[..] {
            [(_, site, said)] => Ok((site, said)),
            // For a moment, during a handover. Each tells the truth of its own time.
            [_, _, ..] => Err("control is just changing. Look again".into()),
            [] => Err("no node says that it is in control".into()),
        }
    }

    /// Everything that a person should look at (spec 014, A10).
    pub fn problems(&self) -> Vec<String> {
        let mut problems: Vec<_> = self.in_control().err().into_iter().collect();
        for (id, (_, said)) in &self.nodes {
            let mut add = |problem: &str| problems.push(format!("{id}: {problem}"));
            let said = match said {
                Ok(said) => said,
                Err(error) => {
                    add(error);
                    continue;
                }
            };
            if !said.ready {
                add("is not ready, because it is still catching up or alone");
            }
            let road = said.road.clone().unwrap_or_default();
            if let Some(why) = missing_road(&road) {
                add(&why);
            }
            let history = said.history.clone().unwrap_or_default();
            if !history.problem.is_empty() {
                add(&format!("its history is not written: {}", history.problem));
            }
            if history.lost > 0 {
                add(&format!(
                    "{} entries are missing in its history",
                    history.lost
                ));
            }
            for shadow in said.shadow.iter().filter(|shadow| shadow.mismatched > 0) {
                add(&mismatch(shadow));
            }
        }
        let releases: BTreeSet<_> = self.answers().map(|(.., said)| &said.release).collect();
        if releases.len() > 2 {
            problems.push(format!(
                "three releases at once, {releases:?}: each works only with the one before it"
            ));
        }
        problems
    }

    /// For people.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for site in self.sites() {
            text += &format!("site {site}\n");
            for (id, (_, said)) in self.nodes.iter().filter(|(_, (at, _))| at == site) {
                let line = match said {
                    Ok(said) => line(said),
                    Err(error) => format!("no answer: {error}"),
                };
                text += &format!("  {id}  {line}\n");
            }
        }
        let problems = self.problems();
        text += if problems.is_empty() {
            "nothing is wrong\n"
        } else {
            "problems\n"
        };
        problems
            .iter()
            .for_each(|problem| text += &format!("  {problem}\n"));
        text
    }
}

fn line(said: &NodeStatus) -> String {
    let what = match (said.in_control, said.ready) {
        (true, _) => format!("in control in epoch {}", said.epoch),
        (false, true) => "ready to take over".to_owned(),
        (false, false) => "not ready".to_owned(),
    };
    let road = road_name(said);
    let lab = if said.lab { ", a lab" } else { "" };
    let mut line = format!("{what}, release {}, road {road}{lab}", said.release);
    for shadow in &said.shadow {
        line += &format!(
            "\n      beside release {}: {} steps repeated, {} of them different, {} agreed, {} \
             without a measurement",
            shadow.release, shadow.compared, shadow.mismatched, shadow.agreed, shadow.quiet
        );
    }
    line
}

/// Why a node does not run the version that it should.
pub fn missing_road(road: &RoadStatus) -> Option<String> {
    (!road.problem.is_empty())
        .then(|| format!("does not run road {}: {}", road.wanted, road.problem))
}

pub fn mismatch(shadow: &ShadowCount) -> String {
    format!(
        "from the same input as release {} it worked out something else, in {} of {} steps",
        shadow.release, shadow.mismatched, shadow.compared
    )
}

/// Compares the names of two releases as people read them: numbers between dots, and a
/// pre-release after a dash, which comes before the release itself. What follows a plus is
/// compared last, because another build is another program. Anything else is compared as text.
pub fn compare_releases(one: &str, other: &str) -> Ordering {
    let parts = |release| {
        let (name, build) = str::split_once(release, '+').unwrap_or((release, ""));
        let (numbers, before) = match name.split_once('-') {
            Some((numbers, before)) => (numbers, Some(before)),
            None => (name, None),
        };
        let numbers: Option<Vec<u64>> = numbers.split('.').map(|n| n.parse().ok()).collect();
        // A version without a dash is the greatest of its number.
        numbers.map(|numbers| (numbers, before.is_none(), before.map(words), words(build)))
    };
    // Those that are no versions come first, so that any three have an order.
    let order = parts(one).cmp(&parts(other));
    order.then_with(|| one.cmp(other))
}

/// The numbers and what stands between them, so that rc10 comes after rc2.
fn words(text: &str) -> Vec<(Option<u64>, &str)> {
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let digits = first.is_ascii_digit();
        let end = rest.find(|c: char| c.is_ascii_digit() != digits);
        let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
        // Too long for a number is a word.
        words.push((word.parse().ok(), word));
        rest = after;
    }
    words
}

/// The number of a node's road in the database, or 0 for the file of the installation.
pub fn road_number(said: &NodeStatus) -> u64 {
    let road = said.road.as_ref().filter(|road| !road.file);
    road.map_or(0, |road| road.version)
}

/// The road of a node, for people.
pub fn road_name(said: &NodeStatus) -> String {
    match road_number(said) {
        0 => "of its file".to_owned(),
        number => number.to_string(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use caudalis_proto::api::HistoryStatus;
    use proptest::prelude::*;

    use super::*;

    /// Two sites with two nodes each on one release. a1 is in control.
    pub fn look(release: &str) -> Look {
        let node = |id: &str| {
            let said = NodeStatus {
                node_id: id.into(),
                site_id: id[..1].into(),
                release: release.into(),
                ready: true,
                in_control: id == "a1",
                epoch: 7,
                road: Some(RoadStatus {
                    version: 1,
                    assignment: 1,
                    other_site: 1,
                    ..RoadStatus::default()
                }),
                history: Some(HistoryStatus::default()),
                ..NodeStatus::default()
            };
            (id.into(), (id[..1].into(), Ok(said)))
        };
        Look {
            nodes: ["a1", "a2", "b1", "b2"].map(node).into(),
        }
    }

    impl Look {
        /// Changes what some nodes say.
        pub fn with(mut self, nodes: &[&str], change: impl Fn(&mut NodeStatus)) -> Self {
            for node in nodes {
                let (_, said) = self.nodes.get_mut(*node).unwrap();
                change(said.as_mut().unwrap());
            }
            self
        }

        pub fn without(mut self, node: &str) -> Self {
            self.nodes.get_mut(node).unwrap().1 = Err("connection refused".into());
            self
        }
    }

    /// AC1.
    #[test]
    fn a_status_names_every_node_and_every_problem() {
        let good = look("1.0").text();
        assert!(good.contains("a1  in control in epoch 7, release 1.0, road 1\n"));
        assert!(good.contains("b2  ready to take over"), "{good}");
        assert!(good.ends_with("nothing is wrong\n"), "{good}");

        type Change = fn(&mut NodeStatus);
        let changes: [(&str, Change, &str); 7] = [
            ("b1", |s| s.ready = false, "b1: is not ready"),
            ("a1", |s| s.in_control = false, "no node says"),
            ("b2", |s| s.in_control = true, "control is just changing"),
            (
                "b1",
                |s| {
                    let road = s.road.as_mut().unwrap();
                    (road.wanted, road.problem) = (2, "line 3".into());
                },
                "b1: does not run road 2: line 3",
            ),
            (
                "a2",
                |s| s.history.as_mut().unwrap().problem = "no disk".into(),
                "a2: its history is not written: no disk",
            ),
            (
                "a2",
                |s| s.history.as_mut().unwrap().lost = 3,
                "a2: 3 entries are missing",
            ),
            (
                "b1",
                |s| {
                    s.shadow = vec![ShadowCount {
                        release: "1.0".into(),
                        compared: 9,
                        mismatched: 2,
                        ..ShadowCount::default()
                    }];
                },
                "b1: from the same input as release 1.0 it worked out something else, in 2 of 9",
            ),
        ];
        for (node, change, problem) in changes {
            let look = look("1.0").with(&[node], change);
            let [found] = &look.problems()[..] else {
                panic!("{:?}", look.problems());
            };
            assert!(found.contains(problem), "{found}");
            assert!(look.text().contains(found));
        }
        let gone = look("1.0").without("b1").text();
        assert!(gone.contains("b1  no answer: connection refused"), "{gone}");
        assert!(
            gone.contains("problems\n  b1: connection refused"),
            "{gone}"
        );
        let many = look("1.0")
            .with(&["b1"], |s| s.release = "1.1".into())
            .with(&["b2"], |s| s.release = "1.2".into());
        assert!(many.problems()[0].contains("three releases"));
    }

    #[test]
    fn releases_have_an_order() {
        let sorted = [
            "no version",
            "0.9",
            "1.0.0-rc2",
            "1.0.0-rc10",
            "1.0.0-rc.2",
            "1.0.0-rc.10",
            "1.0.0",
            "1.0.0+x",
            "1.0.1",
            "1.10",
            "1.10+2",
            "1.10+10",
            "2",
        ];
        for pair in sorted.windows(2) {
            assert_eq!(
                compare_releases(pair[0], pair[1]),
                Ordering::Less,
                "{pair:?}"
            );
            assert_eq!(compare_releases(pair[1], pair[0]), Ordering::Greater);
        }
        assert_eq!(compare_releases("1.0", "1.0"), Ordering::Equal);
    }

    proptest! {
        #[test]
        fn any_two_releases_have_an_order(a in "\\PC*|[0-9.-]*", b in "\\PC*|[0-9.-]*") {
            let order = compare_releases(&a, &b);
            prop_assert_eq!(order, compare_releases(&b, &a).reverse());
            prop_assert_eq!(compare_releases(&a, &a), Ordering::Equal);
        }
    }
}
