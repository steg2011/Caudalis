//! The versions of the road on this node's own disk (spec 011, A6 and A7).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::{fs, io};

use caudalis_control::RoadModel;
use caudalis_gateway::{Routes, to_keep};
use caudalis_host::{BadSettings, Line, read_settings, write_atomically};
use caudalis_proto::DeviceId;

use crate::{moved, read_road};

/// How often the program may stop while it tries something new.
const CHANCES: u32 = 2;

/// A version, and the assignment that brought it. Version 0 is the file of the installation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Source {
    /// Which assignment.
    pub serial: u64,
    /// Which version.
    pub version: u64,
}

impl Source {
    fn is_file(self) -> bool {
        self.version == 0
    }
}

/// What a node runs with: the version of its own site for everything, and that of the other site
/// to know the way to its signs (A8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setting {
    /// The version of this site.
    pub ours: Source,
    /// The version of the other site.
    pub other: Source,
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
    now: Setting,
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
        if self.now == self.good {
            // Nothing is on trial.
            return;
        }
        if self.starts >= CHANCES {
            // If both are new, then it is ours that did not work, until that turns out wrong.
            let bad = if self.now.ours == self.good.ours {
                self.now.other
            } else {
                self.now.ours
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
        let (now, good) = (&mut self.now, self.good);
        for (now, good) in [(&mut now.ours, good.ours), (&mut now.other, good.other)] {
            if *now == bad {
                *now = good;
                self.starts = 0;
            }
        }
    }

    /// What to run if the sites are to run these. A site keeps what it has if its assignment did
    /// not work, and if it is an older one: some server of the database lags behind (A3).
    fn wanted(&self, ours: Source, other: Source) -> Setting {
        let or = |wanted: Source, now: Source| {
            let works = !self.refused.contains_key(&wanted.serial);
            if works && wanted.serial > now.serial {
                wanted
            } else {
                now
            }
        };
        Setting {
            ours: or(ours, self.now.ours),
            other: or(other, self.now.other),
        }
    }

    fn write(&self) -> String {
        let setting = |s: &Setting| {
            let Setting { ours, other } = s;
            let (serial, version) = (other.serial, other.version);
            format!("{} {} {serial} {version}", ours.serial, ours.version)
        };
        let mut text = format!(
            "now {}\ngood {}\nstarts {}\n",
            setting(&self.now),
            setting(&self.good),
            self.starts
        );
        for (serial, Refusal { version, problem }) in &self.refused {
            let problem = problem.replace(['"', '\n', '\r'], "'");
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
                "now" => state.now = setting(&line)?,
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
#[derive(Debug)]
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
        if versions.state.now != before.now {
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
            let error = match self.load(&self.state.now) {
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

    /// Reads and checks both versions of a setting.
    pub fn load(&self, setting: &Setting) -> Result<Loaded, Unusable> {
        let Setting { ours, other } = *setting;
        let (road, mut routes) = self.read(ours)?;
        let (others, others_routes) = match self.read(other) {
            // Then this node may lack the way to a sign of the other site. That is no reason to
            // stop.
            Err(error) if other.is_file() && !ours.is_file() => {
                tracing::error!(%error, "the file of the installation cannot be used");
                Default::default()
            }
            read => read?,
        };
        if let Some(problem) = moved(&routes, &others_routes) {
            let source = ours.max(other);
            return Err(self.unusable(source, problem));
        }
        routes.extend(others_routes);
        let signs = road.signs().chain(others.signs()).cloned().collect();
        Ok(Loaded {
            road,
            routes,
            signs,
        })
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
        if !source.is_file() {
            // The number is the database's, whatever stands in the text.
            road.version = source.version;
        }
        Ok((road, routes))
    }

    fn path(&self, source: Source) -> PathBuf {
        // The serial number is enough, unless the database was made anew.
        let Source { serial, version } = source;
        match &self.dir {
            Some(dir) if !source.is_file() => dir.join(format!("{serial}-{version}.conf")),
            _ => self.file.clone(),
        }
    }

    fn save(&self) -> io::Result<()> {
        match &self.dir {
            Some(dir) => write_atomically(&dir.join("state"), self.state.write().as_bytes()),
            None => Ok(()),
        }
    }

    /// What the node runs with.
    pub fn now(&self) -> Setting {
        self.state.now
    }

    /// It has worked for long enough.
    pub fn settled(&self) -> bool {
        self.state.now == self.state.good
    }

    /// What to run if the database says so.
    pub fn wanted(&self, ours: Source, other: Source) -> Setting {
        self.state.wanted(ours, other)
    }

    /// Whether the node has seen a later assignment than the database has.
    pub fn is_behind(&self, ours: Source, other: Source) -> bool {
        let Setting { ours: a, other: b } = self.state.now;
        let old = |told: Source, now: Source| told != now && told.serial <= now.serial;
        old(ours, a) || old(other, b)
    }

    /// Whether the text of an assignment is there.
    pub fn has(&self, source: Source) -> bool {
        self.path(source).exists()
    }

    /// Keeps the text of an assignment.
    pub fn keep(&self, source: Source, text: &str) -> io::Result<()> {
        write_atomically(&self.path(source), text.as_bytes())
    }

    /// The node is about to run with this instead of `before`. If the program stops too often, it
    /// goes back.
    pub fn begin(&mut self, setting: Setting, before: &Loaded, loaded: &Loaded) -> io::Result<()> {
        let old = self.state.clone();
        self.state.kept = self.to_keep(before, loaded);
        (self.state.now, self.state.starts) = (setting, 1);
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
        if self.state.good == self.state.now {
            return Ok(());
        }
        self.state.good = self.state.now;
        self.save()?;
        self.clean()
    }

    /// Forgets the assignments that did not work and are gone, and their texts.
    /// Those that are later than what the database says are not gone: it lags behind.
    pub fn forget_all_but(&mut self, assigned: &[Source]) {
        let serials: BTreeSet<_> = assigned.iter().map(|source| source.serial).collect();
        let last = serials.last().copied().unwrap_or_default();
        let still = |serial: &u64| *serial > last || serials.contains(serial);
        self.state.refused.retain(|serial, _| still(serial));
    }

    /// Why this assignment does not run.
    pub fn refusal(&self, source: Source) -> Option<&Refusal> {
        self.state.refused.get(&source.serial)
    }

    /// The last assignment that did not work.
    pub fn last_refusal(&self) -> Option<&Refusal> {
        self.state.refused.values().next_back()
    }

    /// Deletes texts that nothing needs.
    fn clean(&self) -> io::Result<()> {
        let Some(dir) = &self.dir else { return Ok(()) };
        let Setting { ours, other } = self.state.good;
        let keep: BTreeSet<PathBuf> = [ours, other].map(|s| self.path(s)).into();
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
        let before = versions.load(&versions.now()).unwrap();
        let setting = versions.wanted(ours.0, other.0);
        for (source, text) in [ours, other] {
            if !source.is_file() {
                versions.keep(source, text).unwrap();
            }
        }
        let loaded = versions.load(&setting).unwrap();
        versions.begin(setting, &before, &loaded).unwrap();
        loaded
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
        assert_eq!(versions.now(), Setting::default());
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
            assert_eq!(versions.now().other, source(5, 50));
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
        assert_eq!(disk.start().0.now().ours, source(10, 0));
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
        assert_eq!(versions.last_refusal(), None);
        // Twice.
        let (mut versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 10);
        assert_eq!(versions.refusal(source(3, 11)).unwrap().version, 11);
        // It is not tried again, until somebody assigns it anew.
        let again = versions.wanted(source(3, 11), source(2, 10));
        assert_eq!(again, versions.now());
        for _ in 0..5 {
            assert_eq!(disk.start().1.road.version, 10);
        }
        let anew = versions.wanted(source(4, 11), source(2, 10));
        assert_eq!(anew.ours, source(4, 11));
        // A server that lags behind does not make it forget.
        versions.forget_all_but(&[source(1, 10), source(2, 10)]);
        assert!(versions.last_refusal().is_some());
        versions.forget_all_but(&[source(4, 11), source(2, 10)]);
        assert_eq!(versions.last_refusal(), None);
    }

    /// It is not known which of two new versions is wrong.
    #[test]
    fn the_other_sites_version_can_be_the_bad_one() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        take(&mut versions, source(3, 11), source(4, 12));
        let settings: Vec<_> = (0..5).map(|_| disk.start().0.now()).collect();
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

    /// A3: a server of the database that lags behind, or one that was made anew.
    #[test]
    fn an_older_assignment_is_no_news() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        take(&mut versions, source(5, 10), source(6, 10));
        let now = versions.now();
        for (ours, other) in [
            (source(3, 9), source(4, 9)),
            (source(0, 0), source(0, 0)),
            (source(5, 9), source(6, 10)),
        ] {
            assert_eq!(versions.wanted(ours, other), now);
            assert!(versions.is_behind(ours, other));
        }
        assert!(!versions.is_behind(now.ours, now.other));
        assert!(!versions.is_behind(source(7, 9), now.other));
        assert_eq!(versions.wanted(source(7, 9), now.other).ours, source(7, 9));
    }

    /// AC1.
    #[test]
    fn a_text_that_cannot_be_read_is_refused() {
        let disk = Disk::new();
        let (mut versions, loaded) = disk.start();
        let setting = versions.wanted(source(1, 10), source(0, 0));
        assert!(!versions.has(setting.ours));
        versions.keep(setting.ours, "version 1\ncorridor").unwrap();
        let error = versions.load(&setting).unwrap_err();
        assert_eq!(error.source, setting.ours);
        versions.refuse(error.source, error).unwrap();
        let wanted = versions.wanted(source(1, 10), source(0, 0));
        assert_eq!(wanted, versions.now());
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
        assert!(versions.last_refusal().is_some());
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
            (versions.now(), &loaded.road),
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
        // A version that has it stops the program, which may have set it before.
        take_texts(&mut versions, (source(4, 12), FILE), (source(2, 10), &less));
        assert!(versions.kept().is_empty());
        disk.start();
        let (versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 11);
        assert!(route(&versions, &loaded));
        assert_eq!(versions.kept().len(), 1);
        assert!(first.signs.contains(&sign));
    }

    /// Neither site could release what the other has set.
    #[test]
    fn a_sign_does_not_move_from_one_version_to_the_next() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        let less = without("speed3");
        let line = less
            .lines()
            .find(|line| line.starts_with("field-processor"));
        let line = line.unwrap();
        let moved = less.replace(line, &format!("{line} speed3"));
        let moved = moved.replace("gantry north 1500", "gantry north 1500 speed speed3");
        let now = versions.now();
        versions.keep(source(1, 10), &moved).unwrap();
        let load = |versions: &Versions, ours, other| {
            versions
                .load(&Setting { ours, other })
                .map_err(|error| error.source)
        };
        assert_eq!(
            load(&versions, source(1, 10), now.other),
            Err(source(1, 10))
        );
        assert_eq!(load(&versions, now.ours, source(1, 10)), Err(source(1, 10)));
        // With a version between them it does. Until the sign is free, the old way counts.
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
        let old = versions.kept()[&DeviceId::new("speed3")].clone();
        assert_ne!(loaded.routes["speed3"], old);
        assert_eq!(versions.routes(&loaded)["speed3"], old);
        versions.let_go(&["speed3".into()].into()).unwrap();
        assert_ne!(versions.routes(&loaded)["speed3"], old);
    }
}
