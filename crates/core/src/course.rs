use std::collections::BTreeSet;

use crate::Staged;

/// A version of the road, and the assignment that brought it. Version 0 is the file of the
/// installation. A higher serial number is a later assignment, at whichever site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Source {
    /// Which assignment.
    pub serial: u64,
    /// Which version.
    pub version: u64,
}

/// A version for each site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setting {
    /// The version of this node's site.
    pub ours: Source,
    /// The version of the other site.
    pub other: Source,
}

/// What a node runs of what the database assigned, and what it has heard of (spec 011, A3, A8
/// and A9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Course {
    /// What it runs with: the version of its own site for everything, and that of the other site
    /// to know the way to its signs.
    pub now: Setting,
    /// The latest assignments that it has ever heard of. Its neighbour may run them even if it
    /// does not itself.
    pub known: Setting,
}

impl Course {
    /// Hears what the database says. True if it knows less than this node, because a server lags
    /// behind or somebody has restored it. Nothing that is older counts.
    pub fn hear(&mut self, told: Setting) -> bool {
        let mut behind = false;
        for (told, known) in [
            (told.ours, &mut self.known.ours),
            (told.other, &mut self.known.other),
        ] {
            if told.serial > known.serial {
                *known = told;
            }
            behind |= told != *known;
        }
        behind
    }

    /// What to run next: what is known, except assignments that are `refused`. If there is a
    /// reason to wait in `may_take_staged`, it does not take a version that only its own site is
    /// to run, and returns that reason with the rest.
    pub fn next(
        &self,
        refused: impl Fn(Source) -> bool,
        may_take_staged: Result<(), Staged>,
    ) -> (Self, Option<Staged>) {
        let later = |known: Source, now: Source| {
            let better = known.serial > now.serial && !refused(known);
            if better { known } else { now }
        };
        let mut next = *self;
        next.now.other = later(self.known.other, self.now.other);
        next.now.ours = later(self.known.ours, self.now.ours);
        let waits = may_take_staged.err().filter(|_| next.is_staged(self));
        if waits.is_some() {
            next.now.ours = self.now.ours;
        }
        (next, waits)
    }

    /// Would a node that ran `before` now take a version that only its own site is to run?
    pub fn is_staged(&self, before: &Self) -> bool {
        let Setting { ours, other } = self.known;
        let staged = ours.version != other.version && ours.serial > other.serial;
        staged && self.now.ours == ours && before.now.ours != ours
    }

    /// Everything that a node of this installation may run now, oldest first. This node has to
    /// know the way to the signs of all of it.
    pub fn sources(&self) -> BTreeSet<Source> {
        let (now, known) = (self.now, self.known);
        [now.ours, now.other, known.ours, known.other].into()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const fn source(serial: u64, version: u64) -> Source {
        Source { serial, version }
    }

    const fn setting(ours: Source, other: Source) -> Setting {
        Setting { ours, other }
    }

    const FREE: Result<(), Staged> = Ok(());

    fn all(_: Source) -> bool {
        false
    }

    #[test]
    fn an_older_assignment_is_no_news() {
        let mut course = Course::default();
        let told = setting(source(3, 7), source(4, 7));
        assert!(!course.hear(told) && !course.hear(told));
        let (course, waits) = course.next(all, FREE);
        assert_eq!((course.now, waits), (told, None));
        for old in [
            Setting::default(),
            setting(source(3, 7), source(2, 6)),
            // The database was made anew.
            setting(source(3, 8), source(4, 7)),
        ] {
            let mut heard = course;
            assert!(heard.hear(old));
            assert_eq!(heard, course);
        }
    }

    /// A9, and what the node has to know all the same (A8).
    #[test]
    fn a_staged_version_waits_but_is_known() {
        let mut course = Course::default();
        course.hear(setting(source(1, 7), Source::default()));
        for why in [Staged::InControl, Staged::Unknown] {
            let (held, waits) = course.next(all, Err(why));
            assert_eq!((held.now, waits), (Setting::default(), Some(why)));
            assert!(held.sources().contains(&source(1, 7)));
        }
        let (taken, waits) = course.next(all, FREE);
        assert_eq!((taken.now.ours, waits), (source(1, 7), None));
        assert!(taken.is_staged(&course));
        // It has it already, so there is nothing to wait for.
        assert_eq!(taken.next(all, Err(Staged::InControl)), (taken, None));
        // The other site has it too.
        course.hear(setting(source(1, 7), source(2, 7)));
        let (taken, waits) = course.next(all, Err(Staged::InControl));
        assert_eq!((taken.now, waits), (course.known, None));
        // What a neighbour may run counts although this node has refused it.
        let (left, _) = course.next(|source| source.serial == 1, FREE);
        assert_eq!(left.now.ours, Source::default());
        assert!(left.sources().contains(&source(1, 7)));
    }

    proptest! {
        /// Whatever a node hears, from whichever server: in the end it runs the latest.
        #[test]
        fn a_node_catches_up(
            serials in prop::collection::vec((0..20_u64, 0..20_u64), 1..20),
            waits in prop::collection::vec(any::<bool>(), 20),
        ) {
            let mut course = Course::default();
            for ((ours, other), waits) in serials.iter().zip(waits) {
                let told = setting(source(2 * ours, *ours), source(2 * other + 1, *other));
                course.hear(told);
                let may = if waits { Err(Staged::Unknown) } else { FREE };
                let before = course;
                course = course.next(all, may).0;
                prop_assert!(course.now.ours >= before.now.ours);
                prop_assert!(course.now.other >= before.now.other);
                prop_assert!(course.sources().contains(&course.known.ours));
            }
            let last = |serial: fn(&(u64, u64)) -> u64| serials.iter().map(serial).max();
            course = course.next(all, FREE).0;
            prop_assert_eq!(Some(course.now.ours.version), last(|s| s.0));
            prop_assert_eq!(Some(course.now.other.version), last(|s| s.1));
        }
    }
}
