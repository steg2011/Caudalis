//! Whether control may go to the other site (ADR 0011).

use std::cmp::Ordering;

use caudalis_core::ShadowCounts;
use caudalis_proto::SiteId;
use caudalis_proto::api::{NodeStatus, ShadowCount};

use crate::look::{Look, compare_releases, mismatch, missing_road};

/// What kind of step a handover is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// To a newer release, or a newer version of the road. The gate is asked.
    Forward,
    /// To what ran before.
    Back,
    /// Both sites run the same.
    Swap,
}

/// Which way it is from this node in control to a site (spec 014, A2).
pub fn way(look: &Look, active: &NodeStatus, to: &SiteId) -> Way {
    let there = look.answers().filter(|(_, site, _)| *site == to);
    let compared = there.flat_map(|(.., said)| {
        let road = version(said).cmp(&version(active));
        [compare_releases(&said.release, &active.release), road]
    });
    // Whatever is newer needs the gate, even if something else is older.
    match compared.max_by_key(|order| match order {
        Ordering::Greater => 2,
        Ordering::Less => 1,
        Ordering::Equal => 0,
    }) {
        Some(Ordering::Greater) => Way::Forward,
        Some(Ordering::Less) => Way::Back,
        _ => Way::Swap,
    }
}

fn version(said: &NodeStatus) -> u64 {
    said.road.as_ref().map_or(0, |road| road.version)
}

/// Why control may not go there. Empty if it may.
pub fn reasons(look: &Look, active: &NodeStatus, to: &SiteId, steps: u64) -> Vec<String> {
    let there = look.nodes.iter().filter(|(_, (site, _))| site == to);
    if way(look, active, to) != Way::Forward {
        let mut ready = there.filter_map(|(_, (_, said))| said.as_ref().ok());
        return match ready.any(|said| said.ready) {
            true => Vec::new(),
            false => vec![format!("no node at site {to} is ready to take over")],
        };
    }
    let mut reasons = Vec::new();
    let mut same: Option<&NodeStatus> = None;
    for (id, (_, said)) in there {
        let found = match said {
            Err(error) => vec![error.clone()],
            Ok(said) => {
                let first = *same.get_or_insert(said);
                node_reasons(active, first, said, steps)
            }
        };
        reasons.extend(found.into_iter().map(|reason| format!("{id}: {reason}")));
    }
    reasons
}

/// Why this node may not take control. `first` is one beside it, which has to run the same.
fn node_reasons(
    active: &NodeStatus,
    first: &NodeStatus,
    said: &NodeStatus,
    steps: u64,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if !said.ready {
        reasons.push("is not ready to take over".to_owned());
    }
    if said.release != first.release {
        reasons.push(format!(
            "has release {}, and {} beside it has {}",
            said.release, first.node_id, first.release
        ));
    }
    let road = said.road.clone().unwrap_or_default();
    reasons.extend(missing_road(&road));
    if road.version != version(first) {
        let (here, beside) = (road.version, version(first));
        reasons.push(format!(
            "runs road {here}, and {} beside it runs {beside}",
            first.node_id
        ));
    }
    // Before a version has been assigned, every node runs the file of the installation.
    let assigned = active.road.as_ref().is_some_and(|road| road.assignment > 0);
    if assigned && road.other_site < version(active) {
        reasons.push(format!(
            "has not heard that the other site runs road {}. Can it reach the database?",
            version(active)
        ));
    }
    let shadow = said.shadow.iter().find(|s| s.release == active.release);
    match shadow {
        None => reasons.push(format!(
            "has not worked beside release {} yet: 0 of {steps} steps",
            active.release
        )),
        Some(shadow) => reasons.extend(shut(shadow, steps)),
    }
    reasons
}

/// What the comparison lacks. Says the same as [`ShadowCounts::may_take_over`].
fn shut(shadow: &ShadowCount, steps: u64) -> Option<String> {
    let counts = ShadowCounts {
        compared: shadow.compared,
        agreed: shadow.agreed,
        quiet: shadow.quiet,
        mismatched: shadow.mismatched,
        apart: shadow.apart,
        no_detectors: shadow.no_detectors,
        ..ShadowCounts::default()
    };
    if counts.may_take_over(steps) {
        return None;
    }
    let ShadowCount {
        compared,
        agreed,
        quiet,
        ..
    } = shadow;
    Some(if shadow.mismatched > 0 {
        format!(
            "{}. There is no way around this: take the new release away again",
            mismatch(shadow)
        )
    } else if shadow.apart {
        "would set other limits now than the node in control, or lacks its measurements".to_owned()
    } else if *compared < steps {
        format!("has repeated {compared} of {steps} steps")
    } else {
        let same = agreed.saturating_add(*quiet);
        format!("has measured the same as the node in control in {same} of {steps} steps")
    })
}

/// What a person should know even if the gate is open.
pub fn notes(look: &Look, active: &NodeStatus, to: &SiteId) -> Vec<String> {
    let there = look.answers().filter(|(_, site, _)| *site == to);
    let mut notes = Vec::new();
    for (id, _, said) in there {
        let shadow = said.shadow.iter().find(|s| s.release == active.release);
        let Some(shadow) = shadow else { continue };
        if !shadow.changed.is_empty() {
            notes.push(format!(
                "{id}: nobody could compare these corridors, because they have changed: {}",
                shadow.changed.join(", ")
            ));
        }
        if shadow.quiet > shadow.agreed {
            notes.push(format!(
                "{id}: in {} of {} steps no detector measured anything",
                shadow.quiet, shadow.compared
            ));
        }
    }
    notes
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::api::RoadStatus;
    use proptest::prelude::*;

    use super::*;
    use crate::look::tests::look;

    /// Enough of everything.
    fn passed(release: &str) -> ShadowCount {
        ShadowCount {
            release: release.into(),
            compared: 12,
            agreed: 10,
            quiet: 2,
            ..ShadowCount::default()
        }
    }

    /// Site b has a newer release, which has passed.
    fn upgraded() -> Look {
        let look = look("1.0").with(&["a1", "a2"], |said| {
            said.road.as_mut().unwrap().assignment = 1;
        });
        look.with(&["b1", "b2"], |said| {
            said.release = "1.1".into();
            said.shadow = vec![passed("1.0")];
        })
    }

    fn ask(look: &Look, to: &str) -> (Way, Vec<String>) {
        let (_, active) = look.in_control().unwrap();
        let to = SiteId::new(to);
        (way(look, active, &to), reasons(look, active, &to, 12))
    }

    /// AC3: each thing that is missing keeps control where it is, at any node of the site.
    #[test]
    fn inv_30_nothing_newer_goes_through_a_gate_that_is_shut() {
        assert_eq!(ask(&upgraded(), "b"), (Way::Forward, vec![]));
        type Change = fn(&mut NodeStatus);
        let changes: [(Change, &str); 11] = [
            (|s| s.ready = false, "not ready"),
            (|s| s.shadow.clear(), "0 of 12 steps"),
            // It was compared with another release only.
            (|s| s.shadow[0].release = "0.9".into(), "0 of 12 steps"),
            (|s| s.shadow[0].compared = 11, "repeated 11 of 12"),
            (
                |s| s.shadow[0].agreed = 9,
                "the same as the node in control in 11 of 12",
            ),
            (|s| s.shadow[0].apart = true, "other limits"),
            (|s| s.shadow[0].mismatched = 1, "no way around"),
            (|s| s.release = "1.0".into(), "beside it has"),
            (|s| s.release = "1.2".into(), "beside it has"),
            (|s| s.road.as_mut().unwrap().version = 2, "beside it runs"),
            (
                |s| s.road.as_mut().unwrap().other_site = 0,
                "not heard that the other site runs road 1",
            ),
        ];
        for (change, reason) in changes {
            for node in ["b1", "b2"] {
                let (way, reasons) = ask(&upgraded().with(&[node], change), "b");
                assert_eq!(way, Way::Forward);
                assert!(reasons.iter().any(|r| r.contains(reason)), "{reasons:?}");
            }
        }
        let nothing_assigned = upgraded()
            .with(&["a1"], |said| said.road.as_mut().unwrap().assignment = 0)
            .with(&["b1", "b2"], |said| {
                said.road.as_mut().unwrap().other_site = 0
            });
        assert_eq!(ask(&nothing_assigned, "b"), (Way::Forward, vec![]));
        let (_, reasons) = ask(&upgraded().without("b2"), "b");
        assert_eq!(reasons, ["b2: connection refused"]);
        let refused = upgraded().with(&["b2"], |said| {
            let road = said.road.as_mut().unwrap();
            (road.wanted, road.problem) = (3, "line 1".into());
        });
        assert_eq!(ask(&refused, "b").1, ["b2: does not run road 3: line 1"]);
    }

    /// AC3: the same for the road.
    #[test]
    fn inv_30_a_newer_road_needs_the_gate_as_well() {
        let newer = look("1.0").with(&["b1", "b2"], |said| {
            said.road.as_mut().unwrap().version = 2;
        });
        let (way, reasons) = ask(&newer, "b");
        assert_eq!((way, reasons.len()), (Way::Forward, 2));
        let newer = newer.with(&["b1", "b2"], |said| {
            let mut shadow = passed("1.0");
            shadow.changed = vec!["north".into()];
            said.shadow = vec![shadow];
        });
        assert_eq!(ask(&newer, "b"), (Way::Forward, vec![]));
        let (_, active) = newer.in_control().unwrap();
        let notes = notes(&newer, active, &"b".into());
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("have changed: north"), "{notes:?}");
        // Whatever is newer counts, even beside something older.
        let mixed = newer.with(&["b1", "b2"], |said| {
            said.release = "0.9".into();
            said.shadow.clear();
        });
        let (way, reasons) = ask(&mixed, "b");
        assert_eq!((way, reasons.len()), (Way::Forward, 2));
    }

    /// AC4: whatever the nodes there have found.
    #[test]
    fn the_way_back_is_open() {
        let after = upgraded()
            .with(&["a1"], |said| said.in_control = false)
            .with(&["b1"], |said| said.in_control = true)
            .with(&["a1", "a2"], |said| {
                said.shadow = vec![ShadowCount {
                    mismatched: 9,
                    apart: true,
                    ..passed("1.1")
                }];
            });
        assert_eq!(ask(&after, "a"), (Way::Back, vec![]));
        // One of them is enough.
        let one = after.without("a1");
        assert_eq!(ask(&one, "a"), (Way::Back, vec![]));
        let none = one.with(&["a2"], |said| said.ready = false);
        assert_eq!(ask(&none, "a").1.len(), 1);
        // An older road is a way back too.
        let road = look("1.0").with(&["b1", "b2"], |said| {
            said.road = Some(RoadStatus::default())
        });
        assert_eq!(ask(&road, "b"), (Way::Back, vec![]));
    }

    #[test]
    fn a_swap_needs_one_node_that_is_ready() {
        assert_eq!(ask(&look("1.0"), "b"), (Way::Swap, vec![]));
        let one = look("1.0").without("b1");
        assert_eq!(ask(&one, "b"), (Way::Swap, vec![]));
        let none = one.without("b2");
        assert_eq!(
            ask(&none, "b").1,
            ["no node at site b is ready to take over"]
        );
    }

    /// AC5 too: rounds in which nobody measured anything are told, and count.
    #[test]
    fn people_hear_that_nothing_was_measured() {
        let quiet = upgraded().with(&["b1", "b2"], |said| {
            (said.shadow[0].agreed, said.shadow[0].quiet) = (0, 12);
        });
        assert_eq!(ask(&quiet, "b"), (Way::Forward, vec![]));
        let (_, active) = quiet.in_control().unwrap();
        let notes = notes(&quiet, active, &"b".into());
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("12 of 12 steps no detector"), "{notes:?}");
    }

    proptest! {
        /// There is a reason whenever the rule of the core says no, and only then.
        #[test]
        fn inv_30_the_reasons_follow_the_rule(
            compared in 0u64..5, agreed in 0u64..5, quiet in 0u64..5, mismatched in 0u64..2,
            apart: bool, no_detectors: bool, steps in 1u64..5,
        ) {
            let shadow = ShadowCount {
                release: "1".into(),
                changed: Vec::new(),
                compared, agreed, quiet, mismatched, apart, no_detectors,
            };
            let enough = no_detectors || agreed + quiet >= steps;
            let open = mismatched == 0 && !apart && compared >= steps && enough;
            prop_assert_eq!(shut(&shadow, steps).is_none(), open);
        }
    }
}
