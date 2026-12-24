use std::collections::BTreeMap;

use caudalis_proto::SiteId;

/// What a site is to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Assigned {
    /// Counts all assignments, so that the same version can be assigned anew.
    pub serial: u64,
    /// The version.
    pub version: u64,
    /// The one before, which a revert brings back.
    pub previous: Option<u64>,
}

/// What each site is to run. A site that is not in it runs what it has on its own disk.
pub type Standing = BTreeMap<SiteId, Assigned>;

/// A site, its version, and what a revert brings back.
type Change = Vec<(SiteId, u64, Option<u64>)>;

/// The step is not in order (spec 011, A5).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotNow {
    /// ADR 0011: the site that is not in control goes first.
    #[error("site {0} is in control. Stage at the other site first")]
    InControl(SiteId),
    /// The site has this version already.
    #[error("site {0} has version {1} already")]
    There(SiteId, u64),
    /// Another version is on its way.
    #[error("site {0} has version {1}, which is not finished. Finish it or revert first")]
    Unfinished(SiteId, u64),
    /// Nothing is staged.
    #[error("both sites have version {0} already")]
    Finished(u64),
    /// The site in control has not been given any version.
    #[error(
        "site {0} is in control and was not given a version. Hand over to the other site first"
    )]
    NotActivated(SiteId),
    /// The site in control is not running the version, or not since it was assigned.
    #[error("site {0} is in control and does not run version {1} yet")]
    NotRunning(SiteId, u64),
    /// There is nothing before what the sites have.
    #[error("there is nothing to go back to")]
    NothingBefore,
}

/// Gives a version to the site that is not in control.
pub fn stage(
    standing: &Standing,
    site: &SiteId,
    in_control: &SiteId,
    version: u64,
) -> Result<Change, NotNow> {
    if site == in_control {
        return Err(NotNow::InControl(site.clone()));
    }
    let there = standing.get(site).map(|a| a.version);
    if there == Some(version) {
        return Err(NotNow::There(site.clone(), version));
    }
    // Otherwise the version that the other site runs would be lost as the one to go back to.
    if let Some(there) = there
        && standing.get(in_control).map(|a| a.version) != Some(there)
    {
        return Err(NotNow::Unfinished(site.clone(), there));
    }
    Ok(vec![(site.clone(), version, there)])
}

/// Gives the other site what the one in control was given first, and runs. `runs` is the serial
/// number of the assignment that it runs, as the file of the installation may have the same
/// version number.
pub fn finish(
    standing: &Standing,
    in_control: &SiteId,
    runs: u64,
    other: &SiteId,
) -> Result<Change, NotNow> {
    let Some(first) = standing.get(in_control) else {
        return Err(NotNow::NotActivated(in_control.clone()));
    };
    let there = standing.get(other);
    if there.map(|a| a.version) == Some(first.version) {
        return Err(NotNow::Finished(first.version));
    }
    // The last one staged is on the way out, and the one before it was finished.
    if there.is_some_and(|there| there.serial > first.serial) {
        return Err(NotNow::NotActivated(in_control.clone()));
    }
    if runs != first.serial {
        return Err(NotNow::NotRunning(in_control.clone(), first.version));
    }
    let before = there.map(|a| a.version);
    Ok(vec![(other.clone(), first.version, before)])
}

/// Takes the last version away from every site that has it. It can always be done.
///
/// A second one does not bring the version back, and does not go back further.
pub fn revert(standing: &Standing) -> Result<Change, NotNow> {
    let last = standing.values().max_by_key(|a| a.serial);
    let last = last.ok_or(NotNow::NothingBefore)?.version;
    let have = standing.iter().filter(|(_, a)| a.version == last);
    let back = have.filter_map(|(site, a)| Some((site.clone(), a.previous?, None)));
    let back: Change = back.collect();
    if back.is_empty() {
        return Err(NotNow::NothingBefore);
    }
    Ok(back)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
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

        fn have(&self) -> [Option<u64>; 2] {
            ["a", "b"].map(|site| self.0.get(&SiteId::new(site)).map(|a| a.version))
        }
    }

    #[test]
    fn one_site_after_the_other() {
        let mut sites = Sites::new();
        // Site a is in control.
        assert_eq!(sites.stage("a", "a", 1), Err(NotNow::InControl("a".into())));
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
        sites.stage("b", "a", 1).unwrap();
        assert_eq!(sites.finish("a", 0), Err(NotNow::NotActivated("a".into())));
        // It has control, and still runs something else.
        assert_eq!(sites.finish("b", 0), Err(NotNow::NotRunning("b".into(), 1)));
        sites.finish("b", 1).unwrap();
        assert_eq!(sites.have(), [Some(1), Some(1)]);
        assert_eq!(sites.finish("b", 1), Err(NotNow::Finished(1)));

        sites.stage("a", "b", 2).unwrap();
        assert_eq!(sites.stage("a", "b", 2), Err(NotNow::There("a".into(), 2)));
        assert_eq!(
            sites.stage("a", "b", 3),
            Err(NotNow::Unfinished("a".into(), 2))
        );
        // Site b is still in control, and has the older one.
        assert_eq!(sites.finish("b", 1), Err(NotNow::NotActivated("b".into())));
        sites.finish("a", 3).unwrap();
        assert_eq!(sites.have(), [Some(2), Some(2)]);
    }

    #[test]
    fn back_at_any_time() {
        let mut sites = Sites::new();
        sites.stage("b", "a", 1).unwrap();
        sites.finish("b", 1).unwrap();
        // Before the other site has it, only one goes back.
        sites.stage("a", "b", 2).unwrap();
        sites.revert().unwrap();
        assert_eq!(sites.have(), [Some(1), Some(1)]);
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
        // Once both have it, both do.
        sites.stage("a", "b", 3).unwrap();
        assert_eq!(sites.finish("a", 3), Err(NotNow::NotRunning("a".into(), 3)));
        sites.finish("a", 5).unwrap();
        sites.revert().unwrap();
        assert_eq!(sites.have(), [Some(1), Some(1)]);
        assert_eq!(sites.revert(), Err(NotNow::NothingBefore));
        sites.stage("b", "a", 3).unwrap();
        assert_eq!(sites.have(), [Some(1), Some(3)]);
    }
}
