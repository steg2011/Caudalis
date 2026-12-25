//! The gate of ADR 0011, and the override of ADR 0015.
#![allow(clippy::unwrap_used)]

use std::cmp::Ordering;
use std::collections::BTreeMap;

use caudalis_core::{Gate, Question, Said, ShadowCounts, Way, compare_releases, gate};
use caudalis_proto::NodeId;
use caudalis_proto::log::{Comparison, Standing, StandingRoad};
use proptest::prelude::*;

const STEPS: u64 = 12;

type There = BTreeMap<NodeId, Result<Said, String>>;

/// A node with a release, on the road that both sites run.
fn standing(release: &str) -> Standing {
    Standing {
        release: release.into(),
        road: Some(StandingRoad {
            version: 1,
            assignment: 1,
            other_site: 1,
            ..StandingRoad::default()
        }),
        comparisons: Vec::new(),
    }
}

/// Enough of everything.
fn passed() -> Comparison {
    Comparison {
        release: "1.0".into(),
        compared: 12,
        agreed: 10,
        quiet: 2,
        ..Comparison::default()
    }
}

/// Both nodes of site b have release 1.1 and have found this.
fn upgraded(found: &Comparison) -> There {
    let said = Said {
        ready: true,
        standing: Some(Standing {
            comparisons: vec![found.clone()],
            ..standing("1.1")
        }),
    };
    ["b1", "b2"]
        .map(|node| (node.into(), Ok(said.clone())))
        .into()
}

fn change(there: &mut There, node: &str, change: impl Fn(&mut Said)) {
    change(there.get_mut(node).unwrap().as_mut().unwrap());
}

/// a1 is in control with release 1.0.
fn ask(there: &There) -> Gate {
    gate(&Question {
        active: &"a1".into(),
        standing: &standing("1.0"),
        to: &"b".into(),
        there,
        steps: STEPS,
    })
}

/// AC1: whatever is missing at any node keeps control where it is, and nobody can override it.
#[test]
fn inv_30_the_gate_asks_every_node() {
    let open = ask(&upgraded(&passed()));
    assert_eq!((open.way, open.release.as_str()), (Way::Forward, "1.1"));
    assert!(
        open.shut.is_empty() && open.mismatches.is_empty(),
        "{open:?}"
    );
    type Change = fn(&mut Said);
    let changes: [(Change, &str); 8] = [
        (|s| s.ready = false, "not ready"),
        (
            |s| s.standing.as_mut().unwrap().comparisons.clear(),
            "0 of 12",
        ),
        (|s| found(s).compared = 11, "repeated 11 of 12"),
        (|s| found(s).agreed = 9, "in 11 of 12 steps"),
        (|s| found(s).apart = true, "other limits"),
        (|s| found(s).blind = true, "lacks measurements"),
        (
            |s| s.standing.as_mut().unwrap().release = "1.2".into(),
            "beside it has",
        ),
        (
            |s| road(s).other_site = 0,
            "has heard that the other site is to run road 0",
        ),
    ];
    for (change_to, reason) in changes {
        for node in ["b1", "b2"] {
            let mut there = upgraded(&passed());
            change(&mut there, node, change_to);
            let gate = ask(&there);
            assert!(gate.shut.iter().any(|r| r.contains(reason)), "{gate:?}");
            assert!(gate.mismatches.is_empty(), "{gate:?}");
        }
    }
    let mut silent = upgraded(&passed());
    silent.insert("b2".into(), Err("nothing heard".into()));
    assert_eq!(
        ask(&silent).shut,
        ["b2: does not answer, but could take control: nothing heard"]
    );
}

fn found(said: &mut Said) -> &mut Comparison {
    &mut said.standing.as_mut().unwrap().comparisons[0]
}

fn road(said: &mut Said) -> &mut StandingRoad {
    said.standing.as_mut().unwrap().road.as_mut().unwrap()
}

/// AC2: different results, and what follows from them, are apart from the rest.
#[test]
fn an_override_covers_different_results_and_nothing_else() {
    let differs = Comparison {
        mismatched: 5,
        agreed: 3,
        apart: true,
        differed: vec!["north".into(), "south".into()],
        ..passed()
    };
    let gate = ask(&upgraded(&differs));
    assert!(gate.shut.is_empty(), "{gate:?}");
    assert_eq!(gate.mismatches.len(), 2);
    assert!(
        gate.mismatches[0].starts_with("b1: from the same input as release 1.0"),
        "{gate:?}"
    );
    assert_eq!(gate.corridors, ["north".into(), "south".into()].into());
    // It has not run for long enough to know in how much it differs.
    let early = Comparison {
        compared: 11,
        ..differs.clone()
    };
    let gate = ask(&upgraded(&early));
    assert!(gate.shut[0].contains("repeated 11 of 12"), "{gate:?}");
    // That has nothing to do with the algorithm.
    let blind = Comparison {
        blind: true,
        ..differs
    };
    let gate = ask(&upgraded(&blind));
    assert!(gate.shut[0].contains("lacks measurements"), "{gate:?}");
}

/// AC3: whatever they have found, and if they are of a release that does not say.
#[test]
fn inv_29_the_way_back_is_open() {
    let mut there = upgraded(&Comparison {
        mismatched: 9,
        apart: true,
        blind: true,
        ..passed()
    });
    for node in ["b1", "b2"] {
        change(&mut there, node, |said| {
            said.standing.as_mut().unwrap().release = "0.9".into();
        });
    }
    let open = |there: &There| {
        let gate = ask(there);
        assert_eq!(gate.way, Way::Back);
        gate.shut.is_empty() && gate.mismatches.is_empty()
    };
    assert!(open(&there));
    for node in ["b1", "b2"] {
        change(&mut there, node, |said| said.standing = None);
    }
    assert!(open(&there));
    // One of them is enough.
    there.insert("b1".into(), Err("nothing heard".into()));
    assert!(open(&there));
    change(&mut there, "b2", |said| said.ready = false);
    assert!(!open(&there));
}

proptest! {
    /// There is a reason whenever the rule of the comparison says no, and only then.
    #[test]
    fn inv_30_the_reasons_follow_the_rule(
        compared in 0u64..5, agreed in 0u64..5, quiet in 0u64..5, mismatched in 0u64..2,
        apart: bool, no_detectors: bool, steps in 1u64..5,
    ) {
        let found = Comparison {
            release: "1.0".into(),
            compared, agreed, quiet, mismatched, apart, no_detectors,
            ..Comparison::default()
        };
        let counts = ShadowCounts {
            compared, agreed, quiet, mismatched, apart, no_detectors,
            ..ShadowCounts::default()
        };
        let gate = gate(&Question {
            active: &"a1".into(),
            standing: &standing("1.0"),
            to: &"b".into(),
            there: &upgraded(&found),
            steps,
        });
        let open = gate.shut.is_empty() && gate.mismatches.is_empty();
        prop_assert_eq!(open, counts.may_take_over(steps));
        prop_assert_eq!(gate.mismatches.is_empty(), mismatched == 0);
    }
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
