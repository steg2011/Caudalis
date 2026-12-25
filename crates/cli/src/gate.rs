//! What the node in control will say if it is asked to hand over (ADR 0011), from what every node
//! says to this program.

use std::collections::BTreeMap;

use caudalis_core::{Gate, Question, Said, Way, silent};
use caudalis_proto::api::NodeStatus;
use caudalis_proto::{NodeId, SiteId};

use crate::look::{Look, mismatch, standing};

/// How many steps the gate asks for. A node of the release before does not say, and leaves it to
/// this program.
pub fn steps(active: &NodeStatus, setting: u64) -> u64 {
    match active.shadow_steps {
        0 => setting,
        steps => steps,
    }
}

/// Whether control may go there, with the same rule as in the node.
pub fn gate(look: &Look, active: &NodeStatus, to: &SiteId, steps: u64) -> Gate {
    let there = look.nodes.iter().filter(|(_, (site, _))| site == to);
    let there: BTreeMap<_, _> = there
        .map(|(id, (_, said))| {
            let said = said.as_ref().map_err(String::clone);
            let said = said.map(|said| Said {
                ready: said.ready,
                standing: Some(standing(said)),
            });
            (id.clone(), said)
        })
        .collect();
    let mut gate = caudalis_core::gate(&Question {
        active: &NodeId::new(&active.node_id),
        standing: &standing(active),
        to,
        there: &there,
        steps,
    });
    if gate.way == Way::Swap {
        // It may take control all the same, and nobody knows what it runs. The way back cannot
        // wait for that.
        let errors = there
            .iter()
            .filter_map(|(id, said)| Some((id, said.as_ref().err()?)));
        let errors = errors.map(|(id, why)| format!("{id}: {}", silent(why)));
        gate.shut.splice(0..0, errors);
    }
    gate
}

/// Why control may not go there. Empty if it may.
pub fn reasons(gate: &Gate) -> Vec<String> {
    gate.shut.iter().chain(&gate.mismatches).cloned().collect()
}

/// The way past different results, if nothing else is in the way (ADR 0015).
pub fn way_past(gate: &Gate, to: &SiteId) -> Option<String> {
    let only = gate.shut.is_empty() && !gate.mismatches.is_empty();
    only.then(|| {
        format!(
            "If the new release or road is meant to act differently, an administrator may override \
             this for one handover:\n  caudalis handover {to} --override REASON"
        )
    })
}

/// What a person should know even if the gate is open.
pub fn notes(look: &Look, active: &NodeStatus, to: &SiteId) -> Vec<String> {
    let there = look.nodes.iter().filter(|(_, (site, _))| site == to);
    let mut notes = Vec::new();
    for (id, (_, said)) in there {
        let said = match said {
            Ok(said) => said,
            Err(error) => {
                notes.push(format!("{id}: {}", silent(error)));
                continue;
            }
        };
        let shadow = said.shadow.iter().find(|s| s.release == active.release);
        let Some(shadow) = shadow else { continue };
        if shadow.mismatched > 0 {
            notes.push(format!("{id}: {}", mismatch(shadow)));
        }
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
    use caudalis_proto::api::{RoadStatus, ShadowCount};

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
        look("1.0").with(&["b1", "b2"], |said| {
            said.release = "1.1".into();
            said.shadow = vec![passed("1.0")];
        })
    }

    fn ask(look: &Look, to: &str) -> (Way, Vec<String>) {
        let (_, active) = look.in_control().unwrap();
        let to = SiteId::new(to);
        let gate = gate(look, active, &to, 12);
        (gate.way, reasons(&gate))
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
            (|s| s.shadow[0].mismatched = 1, "worked out something else"),
            (|s| s.release = "1.0".into(), "beside it has"),
            (|s| s.release = "1.2".into(), "beside it has"),
            (|s| s.road.as_mut().unwrap().version = 2, "beside it runs"),
            (
                |s| s.road.as_mut().unwrap().other_site = 0,
                "has heard that the other site is to run road 0, but a1 runs road 1",
            ),
        ];
        for (change, reason) in changes {
            for node in ["b1", "b2"] {
                let (way, reasons) = ask(&upgraded().with(&[node], change), "b");
                assert_eq!(way, Way::Forward);
                assert!(reasons.iter().any(|r| r.contains(reason)), "{reasons:?}");
            }
        }
        // Before anything has been assigned.
        let files = upgraded().with(&["a1", "a2", "b1", "b2"], |said| {
            let version = 7;
            said.road = Some(RoadStatus {
                version,
                file: true,
                ..RoadStatus::default()
            });
        });
        assert_eq!(ask(&files, "b"), (Way::Forward, vec![]));
        let (_, reasons) = ask(&upgraded().without("b2"), "b");
        assert_eq!(
            reasons,
            ["b2: does not answer, but could take control: connection refused"]
        );
        let refused = upgraded().with(&["b2"], |said| {
            let road = said.road.as_mut().unwrap();
            (road.wanted, road.problem) = (3, "line 1".into());
        });
        assert_eq!(ask(&refused, "b").1, ["b2: does not run road 3: line 1"]);
    }

    /// AC3: the same for the road.
    #[test]
    fn inv_30_a_newer_road_needs_the_gate_as_well() {
        let newer = roads((1, 1, 2), (2, 2, 1));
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
        let (_, active) = one.in_control().unwrap();
        let notes = notes(&one, active, &"a".into());
        assert!(notes[0].contains("a1: does not answer"), "{notes:?}");
        assert!(notes[1].contains("worked out something else"), "{notes:?}");
        let none = one.with(&["a2"], |said| said.ready = false);
        assert_eq!(ask(&none, "a").1.len(), 1);
    }

    /// Site a is in control. For each site: the assignment, its version, and what it has heard
    /// that the other one is to run. Version 0 is the file, which says that it is version 1.
    fn roads(a: (u64, u64, u64), b: (u64, u64, u64)) -> Look {
        let road = |(assignment, version, other_site): (u64, u64, u64)| RoadStatus {
            assignment,
            version: version.max(1),
            other_site,
            file: version == 0,
            ..RoadStatus::default()
        };
        let look = look("1.0").with(&["a1", "a2"], |said| said.road = Some(road(a)));
        look.with(&["b1", "b2"], |said| said.road = Some(road(b)))
    }

    /// AC3 and AC4: which road is newer follows from when it was assigned.
    #[test]
    fn inv_30_a_road_is_newer_if_it_was_assigned_later() {
        let way = |a, b| ask(&roads(a, b), "b").0;
        // The first version of the database has the number that stands in the file.
        assert_eq!(way((0, 0, 1), (1, 1, 0)), Way::Forward);
        assert_eq!(way((1, 1, 0), (0, 0, 1)), Way::Back);
        // An old version is staged again.
        assert_eq!(way((2, 5, 3), (3, 3, 5)), Way::Forward);
        assert_eq!(way((3, 3, 5), (2, 5, 3)), Way::Back);
        // Finished: the same version, assigned at different times.
        assert_eq!(way((3, 2, 2), (4, 2, 2)), Way::Swap);
        // Version 2 is reverted, and the node in control has not heard it, or has.
        assert_eq!(way((2, 2, 1), (3, 1, 1)), Way::Back);
        assert_eq!(way((2, 2, 0), (3, 0, 0)), Way::Back);
        assert_eq!(way((3, 1, 1), (4, 1, 1)), Way::Swap);
        // It is the other site that has not heard it. Version 2 must not come back.
        assert_eq!(way((5, 1, 1), (4, 2, 2)), Way::Forward);
        assert_eq!(way((1, 1, 1), (2, 2, 1)), Way::Forward);
        for stale in [roads((5, 1, 1), (4, 2, 2)), roads((1, 1, 1), (2, 2, 1))] {
            let compared = stale.with(&["b1", "b2"], |said| said.shadow = vec![passed("1.0")]);
            let (_, reasons) = ask(&compared, "b");
            assert!(!reasons.is_empty());
            assert!(reasons[0].contains("reach the database"), "{reasons:?}");
        }
        // Nor is the gate shut because the node in control has refused what it should run.
        let refused = roads((1, 1, 1), (1, 1, 2)).with(&["a1"], |said| {
            let road = said.road.as_mut().unwrap();
            (road.wanted, road.problem) = (2, "line 1".into());
        });
        let refused = refused.with(&["b1", "b2"], |said| {
            said.release = "1.1".into();
            said.shadow = vec![passed("1.0")];
        });
        assert_eq!(ask(&refused, "b"), (Way::Forward, vec![]));
    }

    /// AC3: a node that does not answer could take control with anything.
    #[test]
    fn a_swap_needs_to_know_every_node() {
        assert_eq!(ask(&look("1.0"), "b"), (Way::Swap, vec![]));
        let one = look("1.0").with(&["b1"], |said| said.ready = false);
        assert_eq!(ask(&one, "b"), (Way::Swap, vec![]));
        let none = one.with(&["b2"], |said| said.ready = false);
        assert_eq!(
            ask(&none, "b").1,
            ["no node at site b is ready to take over"]
        );
        let silent = look("1.0").without("b1");
        assert_eq!(
            ask(&silent, "b"),
            (
                Way::Swap,
                vec!["b1: does not answer, but could take control: connection refused".into()]
            )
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
}
