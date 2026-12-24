//! The versions of the road on this node's own disk (spec 011, A6 and A7).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::{fs, io};

use caudalis_control::RoadModel;
use caudalis_gateway::Routes;
use caudalis_host::{BadSettings, Line, read_settings, write_atomically};

use crate::read_road;

/// How often the program may stop while it tries something new.
const CHANCES: u32 = 2;

/// A version, and the assignment that brought it. The file of the installation is number 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Source {
    /// Which assignment.
    pub serial: u64,
    /// Which version.
    pub version: u64,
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
}

impl State {
    /// The program starts.
    fn start(&mut self) {
        if self.now == self.good {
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

    /// What to run if the sites are to run these. A site without one keeps what it has, and so
    /// does one whose assignment did not work.
    fn wanted(&self, ours: Option<Source>, other: Option<Source>) -> Setting {
        let or = |wanted: Option<Source>, now| {
            let works = |source: &Source| !self.refused.contains_key(&source.serial);
            wanted.filter(works).unwrap_or(now)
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
                _ => return Err(line.wrong("there is no such setting")),
            }
        }
        Ok(state)
    }
}

/// The road to run, and the way to every sign that this node may have to reach.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    /// The version of this site.
    pub road: RoadModel,
    /// The routes of both sites' versions. Ours counts where they differ.
    pub routes: Routes,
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
    /// Reads what a node has, and changes nothing.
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
        let before = versions.state.now;
        versions.state.start();
        if versions.state.now != before {
            loaded = versions.load_or_go_back()?;
        }
        if let Err(error) = versions.save() {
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
        let (road, ours) = self.read(setting.ours)?;
        let mut routes = self.read(setting.other)?.1;
        routes.extend(ours);
        Ok(Loaded { road, routes })
    }

    fn read(&self, source: Source) -> Result<(RoadModel, Routes), Unusable> {
        let path = self.path(source.serial);
        let unusable = |problem: String| Unusable {
            source,
            file: path.display().to_string(),
            problem,
        };
        let text = fs::read_to_string(&path).map_err(|error| unusable(error.to_string()))?;
        let (mut road, routes) = read_road(&text).map_err(|error| unusable(error.to_string()))?;
        if source.serial > 0 {
            // The number is the database's, whatever stands in the text.
            road.version = source.version;
        }
        Ok((road, routes))
    }

    fn path(&self, serial: u64) -> PathBuf {
        match &self.dir {
            Some(dir) if serial > 0 => dir.join(format!("{serial}.conf")),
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

    /// What to run if the database says so.
    pub fn wanted(&self, ours: Option<Source>, other: Option<Source>) -> Setting {
        self.state.wanted(ours, other)
    }

    /// Whether the text of an assignment is there.
    pub fn has(&self, source: Source) -> bool {
        self.path(source.serial).exists()
    }

    /// Keeps the text of an assignment.
    pub fn keep(&self, source: Source, text: &str) -> io::Result<()> {
        write_atomically(&self.path(source.serial), text.as_bytes())
    }

    /// The node is about to run with this. If the program stops too often, it goes back.
    pub fn begin(&mut self, setting: Setting) -> io::Result<()> {
        let before = (self.state.now, self.state.starts);
        (self.state.now, self.state.starts) = (setting, 1);
        self.save()
            .inspect_err(|_| (self.state.now, self.state.starts) = before)
    }

    /// The node goes on with what it had.
    pub fn withdraw(&mut self, before: Setting) -> io::Result<()> {
        self.state.now = before;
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
    pub fn forget_all_but(&mut self, assigned: &[Source]) {
        let still = |serial: &u64| assigned.iter().any(|source| source.serial == *serial);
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
        let keep: BTreeSet<PathBuf> = [ours, other].map(|s| self.path(s.serial)).into();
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
        let setting = versions.wanted(Some(ours), Some(other));
        for source in [setting.ours, setting.other] {
            versions.keep(source, FILE).unwrap();
        }
        let loaded = versions.load(&setting).unwrap();
        versions.begin(setting).unwrap();
        loaded
    }

    #[test]
    fn a_version_that_works_stays() {
        let disk = Disk::new();
        let (mut versions, loaded) = disk.start();
        let first = loaded.road.version;
        assert_eq!(versions.now(), Setting::default());
        // The database counts, and not what stands in the text.
        let loaded = take(&mut versions, source(7, 70), source(5, 50));
        assert_eq!(loaded.road.version, 70);
        versions.is_good().unwrap();
        for _ in 0..5 {
            let (versions, loaded) = disk.start();
            assert_eq!(loaded.road.version, 70);
            assert_eq!(versions.now().other, source(5, 50));
        }
        let (mut versions, _) = disk.start();
        take(&mut versions, source(9, 90), source(5, 50));
        assert!(disk.files().contains("7.conf"));
        versions.is_good().unwrap();
        let expected = ["5.conf", "9.conf", "road", "state"];
        assert_eq!(disk.files(), expected.map(str::to_owned).into());
        assert_ne!(first, 90);
    }

    /// AC4.
    #[test]
    fn a_version_that_stops_the_program_twice_is_left() {
        let disk = Disk::new();
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        take(&mut versions, source(3, 11), source(2, 10));
        // It stopped once. That may have been the power.
        let (versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 11);
        assert_eq!(versions.last_refusal(), None);
        // Twice.
        let (mut versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, 10);
        assert_eq!(versions.refusal(source(3, 11)).unwrap().version, 11);
        // It is not tried again, until somebody assigns it anew.
        let again = versions.wanted(Some(source(3, 11)), Some(source(2, 10)));
        assert_eq!(again, versions.now());
        for _ in 0..5 {
            assert_eq!(disk.start().1.road.version, 10);
        }
        let anew = versions.wanted(Some(source(4, 11)), Some(source(2, 10)));
        assert_eq!(anew.ours, source(4, 11));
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

    /// AC1.
    #[test]
    fn a_text_that_cannot_be_read_is_refused() {
        let disk = Disk::new();
        let (mut versions, loaded) = disk.start();
        let setting = versions.wanted(Some(source(1, 10)), None);
        assert!(!versions.has(setting.ours));
        versions.keep(setting.ours, "version 1\ncorridor").unwrap();
        let error = versions.load(&setting).unwrap_err();
        assert_eq!(error.source, setting.ours);
        versions.refuse(error.source, error).unwrap();
        assert_eq!(versions.wanted(Some(source(1, 10)), None), versions.now());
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
        fs::write(disk.0.join("1.conf"), "corridor").unwrap();
        let (versions, loaded) = disk.start();
        assert_eq!(loaded.road.version, first.road.version);
        assert!(versions.last_refusal().is_some());
        fs::write(disk.0.join("state"), "now 1 2").unwrap();
        assert_eq!(disk.start().1.road, first.road.clone());
        // The one that was good is damaged as well.
        let (mut versions, _) = disk.start();
        take(&mut versions, source(1, 10), source(2, 10));
        versions.is_good().unwrap();
        fs::write(disk.0.join("1.conf"), "corridor").unwrap();
        fs::remove_file(disk.0.join("2.conf")).unwrap();
        let (versions, loaded) = disk.start();
        assert_eq!(
            (versions.now(), loaded.road),
            (Setting::default(), first.road)
        );
        // Without a road it cannot do anything.
        fs::write(disk.0.join("road"), "corridor").unwrap();
        assert!(Versions::start(Some(disk.0.clone()), disk.0.join("road")).is_err());
    }

    #[test]
    fn both_sites_signs_can_be_reached() {
        let disk = Disk::new();
        let (versions, loaded) = disk.start();
        let less = FILE.lines().filter(|line| !line.starts_with("station"));
        let stations: Vec<_> = FILE
            .lines()
            .filter(|line| line.starts_with("station"))
            .map(|line| line.split_whitespace().last().unwrap())
            .collect();
        assert!(!stations.is_empty());
        let mut less = less.collect::<Vec<_>>().join("\n");
        for station in &stations {
            less = less.replace(&format!(" {station}"), "");
        }
        versions.keep(source(1, 10), &less).unwrap();
        let load = |ours, other| versions.load(&Setting { ours, other }).unwrap();
        let (with, without) = (source(0, 0), source(1, 10));
        assert_eq!(load(without, with).routes, loaded.routes);
        assert_eq!(load(with, without).routes, loaded.routes);
        assert!(load(without, without).routes.len() < loaded.routes.len());
    }
}
