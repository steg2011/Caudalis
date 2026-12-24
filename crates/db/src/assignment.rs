use std::collections::BTreeMap;

use caudalis_proto::SiteId;

/// What a site is to run. By default the `road.conf` of the installation, which is version 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Assigned {
    /// Counts all assignments, so that the same version can be assigned anew. Zero if there has
    /// been none.
    pub serial: u64,
    /// The version.
    pub version: u64,
    /// The one before, which a revert brings back.
    pub previous: Option<u64>,
}

/// What each site is to run. One that is not in it has the default.
pub type Standing = BTreeMap<SiteId, Assigned>;

/// A site, its version, and what a revert brings back.
pub type Change = Vec<(SiteId, u64, Option<u64>)>;

/// The step is not in order (spec 011, A5).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotNow {
    /// ADR 0011: the site that is not in control goes first.
    #[error("site {0} is in control. Stage at the other site first")]
    InControl(SiteId),
    /// The site in control has this version already, and the other one has another.
    #[error("site {0} has version {1} already. Revert to give it to the other one too")]
    There(SiteId, u64),
    /// The site in control runs a version that the other one does not have.
    #[error("site {0} is in control with version {1}, which is not finished. Finish it or revert")]
    Unfinished(SiteId, u64),
    /// Nothing is staged.
    #[error("both sites have version {0} already")]
    Finished(u64),
    /// What is staged is staged at the other site.
    #[error("site {0} is in control and was not given a new version. Hand over first")]
    NotActivated(SiteId),
    /// The site in control is not running the version, or not since it was assigned.
    #[error("site {0} is in control and does not run version {1} yet")]
    NotRunning(SiteId, u64),
    /// There is nothing before what the sites have.
    #[error("there is nothing to go back to")]
    NothingBefore,
}

fn at(standing: &Standing, site: &SiteId) -> Assigned {
    standing.get(site).copied().unwrap_or_default()
}

/// Gives a version to the site that is not in control. If another was staged there and not
/// finished, this one takes its place.
pub fn stage(
    standing: &Standing,
    site: &SiteId,
    in_control: &SiteId,
    version: u64,
) -> Result<Change, NotNow> {
    if site == in_control {
        return Err(NotNow::InControl(site.clone()));
    }
    let (there, control) = (at(standing, site), at(standing, in_control));
    if there.version != control.version && there.serial < control.serial {
        return Err(NotNow::Unfinished(in_control.clone(), control.version));
    }
    if version == there.version && version == control.version {
        // For nodes that have refused it. It undoes nothing, so a revert goes where it did.
        return Ok(vec![(site.clone(), version, there.previous)]);
    }
    if version == control.version {
        return Err(NotNow::There(in_control.clone(), version));
    }
    // What the site in control runs has worked. What was staged here may not have.
    Ok(vec![(site.clone(), version, Some(control.version))])
}

/// Gives the other site what the one in control was given first, and runs. `runs` is the serial
/// number of the assignment that it runs, because the same version may have been assigned before.
pub fn finish(
    standing: &Standing,
    in_control: &SiteId,
    runs: u64,
    other: &SiteId,
) -> Result<Change, NotNow> {
    let (first, there) = (at(standing, in_control), at(standing, other));
    if there.version == first.version {
        return Err(NotNow::Finished(first.version));
    }
    if there.serial > first.serial {
        return Err(NotNow::NotActivated(in_control.clone()));
    }
    if runs != first.serial {
        return Err(NotNow::NotRunning(in_control.clone(), first.version));
    }
    Ok(vec![(other.clone(), first.version, Some(there.version))])
}

/// Undoes the last `stage`, and its `finish` if there was one: both sites then have what they
/// had before. It can be done at any time, but only once, because nobody can tell any more
/// whether what was there still earlier would work.
pub fn revert(standing: &Standing) -> Result<Change, NotNow> {
    let last = standing.values().max_by_key(|a| a.serial);
    let last = last.ok_or(NotNow::NothingBefore)?;
    let before = last.previous.ok_or(NotNow::NothingBefore)?;
    let have = standing.iter().filter(|(_, a)| a.version == last.version);
    Ok(have.map(|(site, _)| (site.clone(), before, None)).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;

    /// The two sites, and what the database would do.
    struct Sites(Standing, u64);

    impl Sites {
        fn new() -> Self {
            Self(Standing::new(), 0)
        }

        fn take(&mut self, change: Change) {
            for (site, version, previous) in change {
                self.1 += 1;
                let serial = self.1;
                self.0.insert(
                    site,
                    Assigned {
                        serial,
                        version,
                        previous,
                    },
                );
            }
        }

        fn stage(&mut self, site: &str, in_control: &str, version: u64) -> Result<(), NotNow> {
            let change = stage(&self.0, &site.into(), &in_control.into(), version)?;
            self.take(change);
            Ok(())
        }

        fn finish(&mut self, in_control: &str, runs: u64) -> Result<(), NotNow> {
            let other = if in_control == "a" { "b" } else { "a" };
            let change = finish(&self.0, &in_control.into(), runs, &other.into())?;
            self.take(change);
            Ok(())
        }

        fn revert(&mut self) -> Result<(), NotNow> {
            let change = revert(&self.0)?;
            self.take(change);
            Ok(())
        }

        fn have(&self) -> [u64; 2] {
            ["a", "b"].map(|site| at(&self.0, &site.into()).version)
        }
    }

    #[test]
    fn one_site_after_the_other() {
        let mut sites = Sites::new();
        // Site a is in control.
        assert_eq!(sites.stage("a", "a", 1), Err(NotNow::InControl("a".into())));
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
        assert_eq!(sites.finish("a", 0), Err(NotNow::Finished(0)));
        sites.stage("b", "a", 1).unwrap();
        assert_eq!(sites.finish("a", 0), Err(NotNow::NotActivated("a".into())));
        // It has control, and still runs something else.
        assert_eq!(sites.finish("b", 0), Err(NotNow::NotRunning("b".into(), 1)));
        sites.finish("b", 1).unwrap();
        assert_eq!(sites.have(), [1, 1]);
        assert_eq!(sites.finish("b", 1), Err(NotNow::Finished(1)));

        sites.stage("a", "b", 2).unwrap();
        assert_eq!(sites.stage("a", "b", 1), Err(NotNow::There("b".into(), 1)));
        // Site b is still in control, and has the older one.
        assert_eq!(sites.finish("b", 1), Err(NotNow::NotActivated("b".into())));
        // Now a has it, and b must get the same before there is another.
        let unfinished = NotNow::Unfinished("a".into(), 2);
        assert_eq!(sites.stage("b", "a", 3), Err(unfinished));
        sites.finish("a", 3).unwrap();
        assert_eq!(sites.have(), [2, 2]);
    }

    /// The version that is staged does not work, and never will.
    #[test]
    fn what_is_staged_can_be_replaced() {
        for first in [false, true] {
            let mut sites = Sites::new();
            let mut before = 0;
            if first {
                sites.stage("b", "a", 9).unwrap();
                sites.finish("b", 1).unwrap();
                before = 9;
            }
            sites.stage("b", "a", 10).unwrap();
            sites.stage("b", "a", 11).unwrap();
            assert_eq!(sites.have(), [before, 11]);
            // The same once more, for a node that had refused it.
            sites.stage("b", "a", 11).unwrap();
            sites.finish("b", sites.1).unwrap();
            assert_eq!(sites.have(), [11, 11]);
            // Nobody goes back to what never worked.
            sites.revert().unwrap();
            assert_eq!(sites.have(), [before, before]);
        }
    }

    /// A node that has refused a version tries it only if it is assigned anew (A7).
    #[test]
    fn the_same_version_can_be_assigned_anew() {
        let mut sites = Sites::new();
        sites.stage("b", "a", 1).unwrap();
        sites.finish("b", 1).unwrap();
        for (site, control, serial) in [("b", "a", 3), ("a", "b", 4)] {
            sites.stage(site, control, 1).unwrap();
            assert_eq!(at(&sites.0, &site.into()).serial, serial);
            assert_eq!(sites.have(), [1, 1]);
        }
        sites.revert().unwrap();
        assert_eq!(sites.have(), [0, 0]);
        sites.stage("b", "a", 0).unwrap();
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
    }

    #[test]
    fn back_at_any_time_but_only_once() {
        let mut sites = Sites::new();
        sites.stage("b", "a", 1).unwrap();
        sites.finish("b", 1).unwrap();
        sites.stage("b", "a", 2).unwrap();
        sites.finish("b", 3).unwrap();
        // Before the other site has it, only one goes back.
        sites.stage("a", "b", 3).unwrap();
        sites.revert().unwrap();
        assert_eq!(sites.have(), [2, 2]);
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
        assert_eq!(sites.have(), [2, 2]);
        // Once both have it, both do.
        sites.stage("a", "b", 3).unwrap();
        assert_eq!(sites.finish("a", 5), Err(NotNow::NotRunning("a".into(), 3)));
        sites.finish("a", 7).unwrap();
        sites.revert().unwrap();
        assert_eq!(sites.have(), [2, 2]);
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
    }

    proptest! {
        /// Whatever people try, and wherever control goes in between: the sites differ only by
        /// what is staged, a revert makes them equal, and it goes back to something that both
        /// had.
        #[test]
        fn no_steps_lead_into_a_dead_end(
            steps in prop::collection::vec((0..4_u8, any::<bool>(), 0..5_u64), 0..40),
        ) {
            let mut sites = Sites::new();
            let mut had = BTreeSet::from([0]);
            for (step, a_in_control, version) in steps {
                let (site, control) = if a_in_control { ("b", "a") } else { ("a", "b") };
                let runs = at(&sites.0, &control.into()).serial;
                match step {
                    0 | 1 => drop(sites.stage(site, control, version)),
                    2 => drop(sites.finish(control, runs)),
                    _ => if sites.revert().is_ok() {
                        prop_assert_eq!(sites.have()[0], sites.have()[1]);
                        prop_assert!(had.contains(&sites.have()[0]));
                        prop_assert!(sites.revert().is_err());
                    },
                }
                let [a, b] = sites.have();
                if a == b {
                    had.insert(a);
                } else {
                    // There is always a way on: finish, or back.
                    prop_assert!(revert(&sites.0).is_ok());
                }
            }
        }
    }
}
