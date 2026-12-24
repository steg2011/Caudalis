//! The versions of the road on this node's own disk (spec 011, A6 and A7).

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::{fs, io};

use caudalis_control::RoadModel;
use caudalis_core::{Course, Setting, Source};
use caudalis_gateway::{Routes, to_keep};
use caudalis_host::{BadSettings, Line, read_settings, write_atomically};
use caudalis_proto::DeviceId;

use crate::read_road;

/// How often the program may stop while it tries something new.
const CHANCES: u32 = 2;

fn is_file(source: Source) -> bool {
    source.version == 0
}

/// Why a node does not run a version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The version.
    pub version: u64,
    /// What is wrong.
    pub problem: String,
}

/// What a node remembers of versions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct State {
    course: Course,
    /// The last one that worked.
    good: Setting,
    /// How often the program has started with `now`, unless that is good.
    starts: u32,
    /// The assignments that did not work, which are not tried again.
    refused: BTreeMap<u64, Refusal>,
    /// The way to signs that some version had and that somebody may still hold (A8).
    kept: Routes,
}

impl State {
    /// The program starts.
    fn start(&mut self) {
        if self.course.now == self.good {
            // Nothing is on trial.
            return;
        }
        if self.starts >= CHANCES {
            // If both are new, then it is ours that did not work, until that turns out wrong.
            let bad = if self.course.now.ours == self.good.ours {
                self.course.now.other
            } else {
                self.course.now.ours
            };
            self.refuse(bad, "the program stopped twice while it tried this version");
        }
        self.starts += 1;
    }

    /// An assignment does not work. If it is in `now`, the good one takes its place.
    fn refuse(&mut self, bad: Source, problem: impl ToString) {
        let refusal = Refusal {
            version: bad.version,
            problem: problem.to_string(),
        };
        self.refused.insert(bad.serial, refusal);
        let (now, good) = (&mut self.course.now, self.good);
        for (now, good) in [(&mut now.ours, good.ours), (&mut now.other, good.other)] {
            if *now == bad {
                *now = good;
                self.starts = 0;
            }
        }
    }

    fn write(&self) -> String {
        let setting = |s: &Setting| {
            let Setting { ours, other } = s;
            let (serial, version) = (other.serial, other.version);
            format!("{} {} {serial} {version}", ours.serial, ours.version)
        };
        let mut text = format!(
            "now {}\nknown {}\ngood {}\nstarts {}\n",
            setting(&self.course.now),
            setting(&self.course.known),
            setting(&self.good),
            self.starts
        );
        for (serial, Refusal { version, problem }) in &self.refused {
            let problem = problem
                .replace(['"', '\\'], "'")
                .replace(char::is_control, " ");
            text += &format!("refused {serial} {version} \"{problem}\"\n");
        }
        for (sign, field) in &self.kept {
            text += &format!("kept {sign} {field}\n");
        }
        text
    }

    fn read(text: &str) -> Result<Self, BadSettings> {
        let mut state = Self::default();
        let setting = |line: &Line| {
            let words: [&str; 4] = line.exactly()?;
            let [serial, version, other, others_version] = words.map(|word| line.parse(word));
            Ok(Setting {
                ours: Source {
                    serial: serial?,
                    version: version?,
                },
                other: Source {
                    serial: other?,
                    version: others_version?,
                },
            })
        };
        for line in read_settings(text)? {
            match line.key() {
                "now" => state.course.now = setting(&line)?,
                "known" => state.course.known = setting(&line)?,
                "good" => state.good = setting(&line)?,
                "starts" => state.starts = line.only()?,
                "refused" => {
                    let [serial, version, problem] = line.exactly()?;
                    let refusal = Refusal {
                        version: line.parse(version)?,
                        problem: problem.to_owned(),
                    };
                    state.refused.insert(line.parse(serial)?, refusal);
                }
                "kept" => {
                    let [sign, field] = line.exactly()?;
                    state.kept.insert(sign.into(), field.into());
                }
                _ => return Err(line.wrong("there is no such setting")),
            }
        }
        Ok(state)
    }
}

/// The road to run, and the way to the devices of both sites' versions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    /// The version of this site.
    pub road: RoadModel,
    /// Which field processor each device is on.
    pub routes: Routes,
    /// Those of the devices that are signs.
    pub signs: BTreeSet<DeviceId>,
}

/// The text of a version cannot be used.
#[derive(Debug)]
pub struct Unusable {
    /// Which one.
    pub source: Source,
    file: String,
    problem: String,
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.file, self.problem)
    }
}

impl std::error::Error for Unusable {}

/// The versions on disk.
#[derive(Clone, Debug)]
pub struct Versions {
    /// Without one, the file of the installation is all there is.
    dir: Option<PathBuf>,
    /// The file of the installation.
    file: PathBuf,
    state: State,
}

impl Versions {
    /// Reads what a node has, and changes nothing on the disk.
    pub fn look(dir: Option<PathBuf>, file: PathBuf) -> Result<(Self, Loaded), Unusable> {
        let state = dir
            .as_ref()
            .map(|dir| fs::read_to_string(dir.join("state")));
        let state = match state {
            Some(Ok(text)) => State::read(&text).map_err(|error| error.to_string()),
            Some(Err(error)) if error.kind() != io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(State::default()),
        };
        // It is written so that it cannot be half there. If it is damaged all the same, a node
        // that starts with the file of the installation is better than none.
        let state = state.unwrap_or_else(|problem| {
            tracing::error!(problem, "the versions on disk are damaged");
            State::default()
        });
        let mut versions = Self { dir, file, state };
        let loaded = versions.load_or_go_back()?;
        Ok((versions, loaded))
    }

    /// The same for a program that starts to run with it, which counts.
    pub fn start(dir: Option<PathBuf>, file: PathBuf) -> Result<(Self, Loaded), Unusable> {
        if let Some(dir) = &dir
            && let Err(error) = fs::create_dir_all(dir)
        {
            tracing::error!(%error, dir = %dir.display(), "cannot keep versions");
        }
        let (mut versions, mut loaded) = Self::look(dir, file)?;
        let before = versions.state.clone();
        versions.state.start();
        if versions.state.course.now != before.course.now {
            let good = versions.load_or_go_back()?;
            // It may have been in control with the bad one, and set signs that only that has.
            let kept = versions.to_keep(&loaded, &good);
            versions.state.kept = kept;
            loaded = good;
        }
        if versions.state != before
            && let Err(error) = versions.save()
        {
            tracing::error!(%error, "cannot save which version this is");
        }
        Ok((versions, loaded))
    }

    fn load_or_go_back(&mut self) -> Result<Loaded, Unusable> {
        let file = Source::default();
        loop {
            let error = match self.load(&self.state.course) {
                Ok(loaded) => return Ok(loaded),
                Err(error) if error.source == file => return Err(error),
                Err(error) => error,
            };
            let bad = error.source;
            tracing::error!(%error, "a version of the road cannot be used");
            // If the good one is damaged, only the file is left.
            for good in [&mut self.state.good.ours, &mut self.state.good.other] {
                if *good == bad {
                    *good = file;
                }
            }
            self.state.refuse(bad, error);
        }
    }

    /// Reads and checks the versions of a course.
    pub fn load(&self, course: &Course) -> Result<Loaded, Unusable> {
        let Setting { ours, other } = course.now;
        let mut loaded = Loaded::default();
        // From the oldest to the latest, which count more where they differ.
        for source in course.sources() {
            let read = if source == ours || source == other {
                self.read(source)
            } else {
                // It may even be one that stops the program.
                let read = catch_unwind(AssertUnwindSafe(|| self.read(source)));
                read.unwrap_or_else(|_| Err(self.unusable(source, "it cannot be read".into())))
            };
            let (road, routes) = match read {
                Ok(read) => read,
                // Then this node may lack the way to a sign of others. That is no reason to stop.
                Err(error) if source != ours && (source != other || is_file(other)) => {
                    tracing::warn!(%error, "the signs of a version are not known");
                    continue;
                }
                Err(error) => return Err(error),
            };
            loaded.routes.extend(routes);
            loaded.signs.extend(road.signs().cloned());
            if source == ours {
                loaded.road = road;
            }
        }
        Ok(loaded)
    }

    fn unusable(&self, source: Source, problem: String) -> Unusable {
        Unusable {
            source,
            file: self.path(source).display().to_string(),
            problem,
        }
    }

    /// The routes that the node needs with this: also those to signs that somebody may still
    /// hold. They count more, because a sign has to be let go of where it was set.
    pub fn routes(&self, loaded: &Loaded) -> Routes {
        let mut routes = loaded.routes.clone();
        let kept = self.state.kept.iter();
        routes.extend(kept.map(|(sign, field)| (sign.clone(), field.clone())));
        routes
    }

    /// The signs to which only another version knew the way.
    pub fn kept(&self) -> &Routes {
        &self.state.kept
    }

    /// The routes to keep when `after` takes the place of `before`.
    fn to_keep(&self, before: &Loaded, after: &Loaded) -> Routes {
        let mut signs = before.signs.clone();
        signs.extend(self.state.kept.keys().cloned());
        to_keep(&self.routes(before), &after.routes, &signs)
    }

    /// Nobody holds these signs any more.
    pub fn let_go(&mut self, signs: &BTreeSet<DeviceId>) -> io::Result<()> {
        self.state.kept.retain(|sign, _| !signs.contains(sign));
        self.save()
    }

    fn read(&self, source: Source) -> Result<(RoadModel, Routes), Unusable> {
        let unusable = |problem| self.unusable(source, problem);
        let text = fs::read_to_string(self.path(source));
        let text = text.map_err(|error| unusable(error.to_string()))?;
        let (mut road, routes) = read_road(&text).map_err(|error| unusable(error.to_string()))?;
        if !is_file(source) {
            // The number is the database's, whatever stands in the text.
            road.version = source.version;
        }
        Ok((road, routes))
    }

    fn path(&self, source: Source) -> PathBuf {
        // The serial number is enough, unless the database was made anew.
        let Source { serial, version } = source;
        match &self.dir {
            Some(dir) if !is_file(source) => dir.join(format!("{serial}-{version}.conf")),
            _ => self.file.clone(),
        }
    }

    /// Saves what it runs and why.
    pub fn save(&self) -> io::Result<()> {
        match &self.dir {
            Some(dir) => write_atomically(&dir.join("state"), self.state.write().as_bytes()),
            None => Ok(()),
        }
    }

    /// What the node runs with.
    pub fn now(&self) -> Setting {
        self.state.course.now
    }

    /// It has worked for long enough.
    pub fn settled(&self) -> bool {
        self.state.course.now == self.state.good
    }

    /// What it runs, and what it has heard of.
    pub fn course(&self) -> Course {
        self.state.course
    }

    /// Whether the text of an assignment is there.
    pub fn has(&self, source: Source) -> bool {
        self.path(source).exists()
    }

    /// Keeps the text of an assignment.
    pub fn keep(&self, source: Source, text: &str) -> io::Result<()> {
        write_atomically(&self.path(source), text.as_bytes())
    }

    /// The node is about to go on with this instead of `before`. If it runs another version then,
    /// and the program stops too often, it goes back.
    pub fn begin(&mut self, course: Course, before: &Loaded, loaded: &Loaded) -> io::Result<()> {
        let old = self.state.clone();
        self.state.kept = self.to_keep(before, loaded);
        self.state.course = course;
        if course.now != old.course.now {
            self.state.starts = 1;
        }
        self.save().inspect_err(|_| self.state = old)
    }

    /// Somebody stops the program in good order, which says nothing about the version.
    pub fn stopped(&mut self) -> io::Result<()> {
        if self.settled() {
            return Ok(());
        }
        self.state.starts = self.state.starts.saturating_sub(1);
        self.save()
    }

    /// An assignment that the node does not run cannot be used. It is not tried again.
    pub fn refuse(&mut self, source: Source, problem: impl ToString) -> io::Result<()> {
        self.state.refuse(source, problem);
        self.save()
    }

    /// What the node runs with has worked for long enough.
    pub fn is_good(&mut self) -> io::Result<()> {
        if self.state.good == self.state.course.now {
            return Ok(());
        }
        self.state.good = self.state.course.now;
        let Setting { ours, other } = self.state.course.known;
        let refused = &mut self.state.refused;
        refused.retain(|serial, _| [ours.serial, other.serial].contains(serial));
        self.save()?;
        self.clean()
    }

    /// Why this assignment does not run.
    pub fn refusal(&self, source: Source) -> Option<&Refusal> {
        self.state.refused.get(&source.serial)
    }

    /// Deletes texts that nothing needs.
    fn clean(&self) -> io::Result<()> {
        let Some(dir) = &self.dir else { return Ok(()) };
        // The good one is the present one.
        let sources = self.state.course.sources();
        let keep: BTreeSet<PathBuf> = sources.into_iter().map(|s| self.path(s)).collect();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension() == Some("conf".as_ref()) && !keep.contains(&path) {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_host::random;
    use proptest::prelude::*;

    use super::*;

    const FILE: &str = include_str!("../../../deploy/config/road.conf");

    struct Disk(PathBuf);

    impl Disk {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("caudalis-versions-{:x}", random()));
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("road"), FILE).unwrap();
            Self(dir)
        }

        fn start(&self) -> (Versions, Loaded) {
            Versions::start(Some(self.0.clone()), self.0.join("road")).unwrap()
        }

        fn look(&self) -> Versions {
            Versions::look(Some(self.0.clone()), self.0.join("road"))
                .unwrap()
                .0
        }

        fn files(&self) -> BTreeSet<String> {
            let names = fs::read_dir(&self.0).unwrap();
            names
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn source(serial: u64, version: u64) -> Source {
        Source { serial, version }
    }

    /// What the follower does when a version arrives.
    fn take(versions: &mut Versions, ours: Source, other: Source) -> Loaded {
        take_texts(versions, (ours, FILE), (other, FILE))
    }

    fn take_texts(versions: &mut Versions, ours: (Source, &str), other: (Source, &str)) -> Loaded {
        let before = versions.load(&versions.course()).unwrap();
        let next = next(versions, ours.0, other.0);
        for (source, text) in [ours, other] {
            if !is_file(source) {
                versions.keep(source, text).unwrap();
            }
        }
        let loaded = versions.load(&next).unwrap();
        versions.begin(next, &before, &loaded).unwrap();
        loaded
    }

    /// What it would run if the database said this.
    fn next(versions: &Versions, ours: Source, other: Source) -> Course {
        let mut course = versions.course();
        course.hear(Setting { ours, other });
        let refused = |source| versions.refusal(source).is_some();
        course.next(refused, Ok(())).0
    }

    fn now(versions: &Versions) -> Setting {
        versions.course().now
    }

    /// The road without one sign.
    fn without(sign: &str) -> String {
        let text = FILE.replace(&format!(" speed {sign}"), "");
        let text = text.replace(&format!(" {sign} "), " ");
        assert_ne!(text, FILE);
        text
    }

    #[test]
    fn a_version_that_works_stays() {
        let disk = Disk::new();
        let (mut versions, loaded) = disk.start();
        let first = loaded.road.version;
        assert_eq!(now(&versions), Setting::default());
        assert!(versions.settled());
        // The database counts, and not what stands in the text.
        let loaded = take(&mut versions, source(7, 70), source(5, 50));
        assert_eq!(loaded.road.version, 70);
        assert!(!versions.settled());
        versions.is_good().unwrap();
        assert!(versions.settled());
        for _ in 0..5 {
            let (versions, loaded) = disk.start();
            assert_eq!(loaded.road.version, 70);
            assert_eq!(now(&versions).other, source(5, 50));
        }
        let (mut versions, _) = disk.start();
        take(&mut versions, source(9, 90), source(5, 50));
        assert!(disk.files().contains("7-70.conf"));
        versions.is_good().unwrap();
        let expected = ["5-50.conf", "9-90.conf", "road", "state"];
        assert_eq!(disk.files(), expected.map(str::to_owned).into());
        assert_ne!(first, 90);
        // Back to the file of the installation, which has its own number.
        let loaded = take(&mut versions, source(10, 0), source(11, 0));
        assert_eq!(loaded.road.version, first);
        assert_eq!(now(&disk.start().0).ours, source(10, 0));
    }

    /// AC4.
    #[test]
    fn a_version_that_stops_the_program_twice_is_left() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        take(&mut versions, source(3, 11), source(2, 10));
        // Somebody restarts it, more than once. That is no fault of the version.
        disk.look().stopped().unwrap();
        for _ in 0..4 {
            assert_eq!(disk.start().1.road.version, 11);
            disk.look().stopped().unwrap();
        }
        // It stopped once. That may have been the power.
        disk.start();
        let (versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 11);
        assert_eq!(versions.refusal(source(3, 11)), None);
        // Twice.
        let (mut versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 10);
        assert_eq!(versions.refusal(source(3, 11)).unwrap().version, 11);
        // It is not tried again, until somebody assigns it anew.
        let again = next(&versions, source(3, 11), source(2, 10));
        assert_eq!(again.now, now(&versions));
        for _ in 0..5 {
            assert_eq!(disk.start().1.road.version, 10);
        }
        let anew = next(&versions, source(4, 11), source(2, 10));
        assert_eq!(anew.now.ours, source(4, 11));
        // One that works makes the node forget what was wrong before.
        take(&mut versions, source(4, 11), source(2, 10));
        assert!(versions.refusal(source(3, 11)).is_some());
        versions.is_good().unwrap();
        assert_eq!(versions.refusal(source(3, 11)), None);
    }

    /// It is not known which of two new versions is wrong.
    #[test]
    fn the_other_sites_version_can_be_the_bad_one() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        take(&mut versions, source(3, 11), source(4, 12));
        let settings: Vec<_> = (0..5).map(|_| now(&disk.start().0)).collect();
        let (old, new) = (
            (source(1, 10), source(2, 10)),
            (source(3, 11), source(4, 12)),
        );
        let expected = [
            (new.0, new.1),
            (old.0, new.1),
            (old.0, new.1),
            (old.0, old.1),
            (old.0, old.1),
        ];
        assert_eq!(
            settings,
            expected.map(|(ours, other)| Setting { ours, other })
        );
    }

    /// AC1.
    #[test]
    fn a_text_that_cannot_be_read_is_refused() {
        let disk = Disk::new();
        let (mut versions, loaded) = disk.start();
        let course = next(&versions, source(1, 10), source(0, 0));
        assert!(!versions.has(course.now.ours));
        versions
            .keep(course.now.ours, "version 1\ncorridor")
            .unwrap();
        let error = versions.load(&course).unwrap_err();
        assert_eq!(error.source, course.now.ours);
        versions.refuse(error.source, error).unwrap();
        let without = next(&versions, source(1, 10), source(0, 0));
        assert_eq!(without.now, now(&versions));
        // Its signs would be good to know, but nothing depends on that.
        assert_eq!(versions.load(&without).unwrap(), loaded);
        let refusal = versions.refusal(source(1, 10)).unwrap().clone();
        assert!(refusal.problem.contains("line 2"), "{refusal:?}");
        // It is still known after a restart, and so is the road.
        let (versions, after) = disk.start();
        assert_eq!(versions.refusal(source(1, 10)), Some(&refusal));
        assert_eq!(after, loaded);
    }

    #[test]
    fn damage_does_not_keep_a_node_from_starting() {
        let disk = Disk::new();
        let (mut versions, first) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        // An older release that cannot read the text, for instance.
        fs::write(disk.0.join("1-10.conf"), "corridor").unwrap();
        let (versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, first.road.version);
        assert!(versions.refusal(source(1, 10)).is_some());
        fs::write(disk.0.join("state"), "now 1 2").unwrap();
        assert_eq!(disk.start().1.road, first.road.clone());
        // The one that was good is damaged as well.
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        fs::write(disk.0.join("1-10.conf"), "corridor").unwrap();
        fs::remove_file(disk.0.join("2-10.conf")).unwrap();
        let (mut versions, loaded) = disk.start();
        assert_eq!(
            (now(&versions), &loaded.road),
            (Setting::default(), &first.road)
        );
        // The file is damaged. Nothing depends on it but the way to the other site's signs.
        take(&mut versions, source(3, 10), source(0, 0));
        versions.is_good().unwrap();
        fs::write(disk.0.join("road"), "corridor").unwrap();
        assert_eq!(disk.start().1.road.version, 10);
        // Without a road it cannot do anything.
        fs::write(disk.0.join("3-10.conf"), "corridor").unwrap();
        assert!(Versions::start(Some(disk.0.clone()), disk.0.join("road")).is_err());
    }

    /// AC5: the way to a sign is kept until somebody says that nobody holds it, whatever happens
    /// to the program and to versions.
    #[test]
    fn inv_18_signs_can_be_reached_after_they_are_gone() {
        let disk = Disk::new();
        let (mut versions, first) = disk.start();
        let (less, sign) = (without("speed3"), DeviceId::new("speed3"));
        let route =
            |versions: &Versions, loaded: &Loaded| versions.routes(loaded).contains_key(&sign);
        // The other site still has it.
        let loaded = take_texts(&mut versions, (source(1, 10), &less), (source(0, 0), FILE));
        assert!(loaded.routes.contains_key(&sign) && versions.kept().is_empty());
        assert!(!loaded.road.signs().any(|s| *s == sign));
        // Now nobody has.
        let loaded = take_texts(
            &mut versions,
            (source(1, 10), &less),
            (source(2, 10), &less),
        );
        assert!(!loaded.routes.contains_key(&sign));
        assert!(route(&versions, &loaded));
        let (mut versions, loaded) = disk.start();
        assert!(route(&versions, &loaded));
        // Nor has the next version.
        versions.is_good().unwrap();
        let loaded = take_texts(
            &mut versions,
            (source(3, 11), &less),
            (source(2, 10), &less),
        );
        assert!(route(&versions, &loaded));
        versions.let_go(&[sign.clone()].into()).unwrap();
        assert!(!route(&versions, &loaded));
        let (mut versions, loaded) = disk.start();
        assert!(!route(&versions, &loaded));
        versions.is_good().unwrap();
        // A version that has it stops the program, which may have set it before. So may a
        // neighbour that runs it.
        take_texts(&mut versions, (source(4, 12), FILE), (source(2, 10), &less));
        assert!(versions.kept().is_empty());
        disk.start();
        let (mut versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 11);
        assert!(route(&versions, &loaded) && versions.kept().is_empty());
        let loaded = take_texts(
            &mut versions,
            (source(5, 11), &less),
            (source(2, 10), &less),
        );
        assert!(route(&versions, &loaded) && versions.kept().len() == 1);
        assert!(first.signs.contains(&sign));
    }

    /// The road with the third speed sign on the other field processor.
    fn with_sign_moved() -> String {
        let less = without("speed3");
        let line = less
            .lines()
            .find(|line| line.starts_with("field-processor"));
        let line = line.unwrap();
        let moved = less.replace(line, &format!("{line} speed3"));
        moved.replace("gantry north 1500", "gantry north 1500 speed speed3")
    }

    /// A8a.
    #[test]
    fn a_sign_that_moves_is_first_released_where_it_was() {
        let disk = Disk::new();
        let (mut versions, first) = disk.start();
        let sign = DeviceId::new("speed3");
        let old = first.routes[&sign].clone();
        let (less, moved) = (without("speed3"), with_sign_moved());
        take_texts(
            &mut versions,
            (source(2, 11), &less),
            (source(3, 11), &less),
        );
        let loaded = take_texts(
            &mut versions,
            (source(4, 10), &moved),
            (source(5, 10), &moved),
        );
        assert_eq!(versions.kept()[&sign], old);
        assert_ne!(loaded.routes[&sign], old);
        assert_eq!(versions.routes(&loaded)[&sign], old);
        versions.let_go(&[sign.clone()].into()).unwrap();
        assert_ne!(versions.routes(&loaded)[&sign], old);
    }

    /// A node that was away for several versions, and may not take the last one yet, has the
    /// sign in one place on its own road and in another on that of the other site.
    #[test]
    fn a_node_that_was_away_is_not_left_behind() {
        let disk = Disk::new();
        let (mut versions, first) = disk.start();
        let sign = DeviceId::new("speed3");
        let moved = with_sign_moved();
        for (source, text) in [(source(8, 4), &*moved), (source(6, 3), &*moved)] {
            versions.keep(source, text).unwrap();
        }
        let mut course = versions.course();
        course.hear(Setting {
            ours: source(8, 4),
            other: source(6, 3),
        });
        let (held, waits) = course.next(|_| false, Err(caudalis_core::Staged::Unknown));
        assert!(waits.is_some());
        let loaded = versions.load(&held).unwrap();
        assert_eq!(loaded.road, first.road);
        assert_ne!(loaded.routes[&sign], first.routes[&sign]);
        versions.begin(held, &first, &loaded).unwrap();
        assert_eq!(versions.routes(&loaded)[&sign], first.routes[&sign]);
        let (free, _) = held.next(|_| false, Ok(()));
        let after = versions.load(&free).unwrap();
        versions.begin(free, &loaded, &after).unwrap();
        assert_eq!((now(&versions).ours, after.road.version), (source(8, 4), 4));
        assert_eq!(disk.start().0.course(), free);
    }

    proptest! {
        /// Damage would cost all that a node knows of its signs.
        #[test]
        fn any_state_can_be_read_again(
            numbers in prop::array::uniform13(any::<u64>()),
            starts: u32,
            problem in "\\PC*|.*",
            kept in prop::collection::btree_map("[a-z0-9_-]{1,9}", "[a-z0-9_-]{1,9}", 0..4),
        ) {
            let [a, b, c, d, e, f, g, h, i, j, k, l, serial] = numbers;
            let setting = |a, b, c, d| Setting { ours: source(a, b), other: source(c, d) };
            let refusal = Refusal { version: a, problem: problem.clone() };
            let kept = kept.iter().map(|(sign, field)| (sign.as_str().into(), field.as_str().into()));
            let mut state = State {
                course: Course { now: setting(a, b, c, d), known: setting(e, f, g, h) },
                good: setting(i, j, k, l),
                starts,
                refused: [(serial, refusal)].into(),
                kept: kept.collect(),
            };
            let read = State::read(&state.write()).unwrap();
            // The text is for people.
            state.refused.clone_from(&read.refused);
            prop_assert_eq!(read.refused[&serial].version, a);
            prop_assert_eq!(read, state);
        }
    }
}
