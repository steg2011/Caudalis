//! Whether control may go to another site (ADR 0011, ADR 0015).
//!
//! The node in control decides by this, and the administrator's program tells people beforehand
//! what the node is going to say.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::log::{Comparison, Standing, StandingRoad};
use caudalis_proto::{NodeId, SiteId};

use crate::ShadowCounts;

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

/// What a node says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    /// It has caught up and could take control.
    pub ready: bool,
    /// What it runs and has found. `None` if it is of a release that does not say.
    pub standing: Option<Standing>,
}

/// The node in control, and what it knows of the site that is to take over.
#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    /// The node in control.
    pub active: &'a NodeId,
    /// What it runs.
    pub standing: &'a Standing,
    /// The site that is to take over.
    pub to: &'a SiteId,
    /// Every node of that site, or why nobody knows how it is.
    pub there: &'a BTreeMap<NodeId, Result<Said, String>>,
    /// How many steps have to agree.
    pub steps: u64,
}

/// Why control may not go there. It may if everything is empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    /// Which way it is.
    pub way: Way,
    /// What nobody can override.
    pub shut: Vec<String>,
    /// Nodes that give other results than the one in control. An administrator may override these
    /// for one handover, with a reason.
    pub mismatches: Vec<String>,
    /// The corridors in which they did.
    pub corridors: BTreeSet<String>,
    /// The release that is to take over, if anybody knows it.
    pub release: String,
}

/// Which way it is from the node in control to a site (spec 014, A2).
pub fn way(question: &Question<'_>) -> Way {
    let said = question
        .there
        .values()
        .filter_map(|said| said.as_ref().ok());
    let compared = said.flat_map(|said| match &said.standing {
        // It is of the release before.
        None => [Ordering::Less, Ordering::Less],
        Some(there) => {
            let release = compare_releases(&there.release, &question.standing.release);
            [release, compare_roads(there, question.standing)]
        }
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

/// Whether the road of a node is newer than that of the node in control. What counts is when it
/// was assigned, and not its number: somebody may stage an old version again.
fn compare_roads(there: &Standing, here: &Standing) -> Ordering {
    let (one, other) = (road_number(there), road_number(here));
    let (there, here) = (road(there), road(here));
    match (one, other) {
        // The files of two machines may differ.
        (0, 0) => there.version.cmp(&here.version),
        (one, other) if one == other => Ordering::Equal,
        // Both sites are to run this one, which only a revert does: the node in control follows.
        (number, _) if there.assignment > here.assignment && there.other_site == number => {
            Ordering::Less
        }
        // What that site had before the node in control got its own.
        (number, _) if there.assignment <= here.assignment && here.other_site == number => {
            Ordering::Less
        }
        // It is staged there, or that site should no longer run it.
        _ => Ordering::Greater,
    }
}

/// Asks whether control may go there.
pub fn gate(question: &Question<'_>) -> Gate {
    let way = way(question);
    let mut gate = Gate {
        way,
        shut: Vec::new(),
        mismatches: Vec::new(),
        corridors: BTreeSet::new(),
        release: String::new(),
    };
    let said = question
        .there
        .values()
        .filter_map(|said| said.as_ref().ok());
    let ready = said.clone().any(|said| said.ready);
    if !ready && way != Way::Forward {
        let to = question.to;
        gate.shut
            .push(format!("no node at site {to} is ready to take over"));
    }
    let mut standings = said.filter_map(|said| said.standing.as_ref());
    let Some(first) = standings.next() else {
        return gate;
    };
    gate.release.clone_from(&first.release);
    if way != Way::Forward {
        return gate;
    }
    let mut beside: Option<(&NodeId, &Standing)> = None;
    let unknown = Standing::default();
    for (id, said) in question.there {
        let mut shut = Vec::new();
        match said {
            // It may take control all the same, and nobody knows what it runs.
            Err(why) => shut.push(silent(why)),
            Ok(said) => {
                if !said.ready {
                    shut.push("is not ready to take over".to_owned());
                }
                let standing = said.standing.as_ref().unwrap_or(&unknown);
                let first = *beside.get_or_insert((id, standing));
                shut.extend(unlike(question, first, standing));
                let release = &question.standing.release;
                let mut comparisons = standing.comparisons.iter();
                match comparisons.find(|c| c.release == *release) {
                    None if question.steps == 0 => {}
                    None => shut.push(format!(
                        "has not worked beside release {release} yet: 0 of {} steps",
                        question.steps
                    )),
                    Some(compared) => {
                        if compared.mismatched > 0 {
                            gate.mismatches
                                .push(format!("{id}: {}", mismatch(compared)));
                            gate.corridors.extend(compared.differed.iter().cloned());
                        }
                        shut.extend(lacks(compared, question.steps));
                    }
                }
            }
        }
        let shut = shut.into_iter().map(|reason| format!("{id}: {reason}"));
        gate.shut.extend(shut);
    }
    gate
}

/// Why a node of which nobody knows anything is in the way.
pub fn silent(why: &str) -> String {
    format!("does not answer, but could take control: {why}")
}

/// Where a node differs from what it should run. `first` is one beside it.
fn unlike(
    question: &Question<'_>,
    (beside, first): (&NodeId, &Standing),
    said: &Standing,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let (active, here) = (question.active, road(question.standing));
    if said.release != first.release {
        reasons.push(format!(
            "has release {}, and {beside} beside it has {}",
            said.release, first.release
        ));
    }
    let road = road(said);
    let number = road_number(said);
    reasons.extend(missing_road(&road));
    if number != road_number(first) {
        reasons.push(format!(
            "runs road {}, and {beside} beside it runs {}",
            road_name(number),
            road_name(road_number(first))
        ));
    }
    let runs = road_number(question.standing);
    // Unless the node in control has refused what it should run.
    if road.other_site != runs && (here.problem.is_empty() || road.other_site != here.wanted) {
        reasons.push(format!(
            "has heard that the other site is to run road {}, but {active} runs road {runs}. Can it \
             reach the database?",
            road.other_site
        ));
    }
    if here.other_site != number {
        reasons.push(format!(
            "runs road {number}, but {active} has heard that it is to run road {}. Can both reach \
             the database?",
            here.other_site
        ));
    }
    reasons
}

/// What the comparison lacks beside the mismatch. Without one it says the same as
/// [`ShadowCounts::may_take_over`]. With one, limits that differ and steps that did not agree follow
/// from it, and say nothing more.
fn lacks(compared: &Comparison, steps: u64) -> Option<String> {
    let counts = ShadowCounts {
        compared: compared.compared,
        agreed: compared.agreed,
        quiet: compared.quiet,
        apart: compared.apart,
        no_detectors: compared.no_detectors,
        ..ShadowCounts::default()
    };
    let differs = compared.mismatched > 0;
    if compared.blind {
        return Some("lacks measurements that the node in control has".to_owned());
    }
    if counts.may_take_over(steps) {
        return None;
    }
    if compared.apart && !differs {
        Some(
            "would set other limits now than the node in control, or lacks its measurements"
                .to_owned(),
        )
    } else if compared.compared < steps {
        let done = compared.compared;
        Some(format!("has repeated {done} of {steps} steps"))
    } else if differs {
        None
    } else {
        let same = compared.agreed.saturating_add(compared.quiet);
        Some(format!(
            "has measured the same as the node in control in {same} of {steps} steps"
        ))
    }
}

/// Says that a node gives other results than a release.
pub fn mismatch(compared: &Comparison) -> String {
    let corridors = match compared.differed.as_slice() {
        [] => String::new(),
        corridors => format!(", in corridor {}", corridors.join(", ")),
    };
    format!(
        "from the same input as release {} it worked out something else, in {} of {} steps{corridors}",
        compared.release, compared.mismatched, compared.compared
    )
}

/// Why a node does not run the version that it should.
pub fn missing_road(road: &StandingRoad) -> Option<String> {
    (!road.problem.is_empty())
        .then(|| format!("does not run road {}: {}", road.wanted, road.problem))
}

fn road(said: &Standing) -> StandingRoad {
    said.road.clone().unwrap_or_default()
}

/// The number of a node's road in the database, or 0 for the file of the installation.
pub fn road_number(said: &Standing) -> u64 {
    let road = said.road.as_ref().filter(|road| !road.file);
    road.map_or(0, |road| road.version)
}

/// The road of a node, for people.
pub fn road_name(number: u64) -> String {
    match number {
        0 => "of its file".to_owned(),
        number => number.to_string(),
    }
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
