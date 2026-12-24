use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use caudalis_db::Database;
use caudalis_host::{BadSettings, Line, Once, Tls, read_settings};
use caudalis_proto::{NodeId, SiteId};

use crate::{Failure, Nodes};

/// Where everything is.
#[derive(Debug)]
pub struct Settings {
    /// The nodes and how to talk to them.
    pub nodes: Nodes,
    /// The database with the versions of the road, if there is one.
    pub database: Option<Database>,
    /// The history of each site.
    pub history: BTreeMap<SiteId, Database>,
    /// How many steps of the algorithms have to agree before control goes to something newer.
    pub shadow_steps: u64,
    /// How long to leave the old site as it is after an upgrade.
    pub soak: Duration,
}

/// PROVISIONAL (spec 014, A4). No document gives a number. A step takes 10 s, so this is an hour.
const SHADOW_STEPS: u64 = 360;
/// ADR 0011.
const SOAK_DAYS: u32 = 7;
const DAY: Duration = Duration::from_secs(86_400);

/// Reads the settings. The operator's token is in a file of its own.
pub fn read_settings_file(file: &Path) -> Result<Settings, Failure> {
    let name = |error: &dyn std::fmt::Display| format!("{}: {error}", file.display());
    let text = std::fs::read_to_string(file).map_err(|error| name(&error))?;
    let (mut settings, token) = parse(&text).map_err(|error| name(&error))?;
    let token =
        std::fs::read_to_string(&token).map_err(|error| format!("{}: {error}", token.display()))?;
    settings.nodes.token = token.trim().to_owned();
    Ok(settings)
}

/// The settings without the token, and the file with it.
fn parse(text: &str) -> Result<(Settings, PathBuf), BadSettings> {
    let mut once = Once::default();
    let (mut database, mut database_tls) = (None::<Line>, None);
    let mut histories: Vec<Line> = Vec::new();
    let mut token = PathBuf::new();
    let mut nodes = Nodes::default();
    let (mut shadow_steps, mut soak_days) = (SHADOW_STEPS, SOAK_DAYS);
    for line in read_settings(text)? {
        if !matches!(line.key(), "node" | "history") {
            once.check(&line)?;
        }
        match line.key() {
            "node" => {
                let [id, site, api] = line.exactly()?;
                if nodes.all.contains_key(&NodeId::new(id)) {
                    return Err(line.wrong("this node is there already"));
                }
                let at = (SiteId::new(site), api.to_owned());
                nodes.all.insert(NodeId::new(id), at);
            }
            "token" => token = line.path()?,
            "authorities" => nodes.authorities = Some(line.path()?),
            "database" => database = Some(line.clone()),
            "history" => histories.push(line.clone()),
            "shadow-steps" => {
                shadow_steps = line.only()?;
                if shadow_steps == 0 {
                    return Err(line.wrong("nothing goes to the road without a comparison"));
                }
            }
            "soak-days" => {
                soak_days = line.only()?;
                if soak_days > 365 {
                    return Err(line.wrong("must be at most 365"));
                }
            }
            "database-tls" => database_tls = Some(Tls::from_line(&line)?),
            "no-tls" => line.exactly::<0>().map(|_| ())?,
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&["token"])?;
    let whole = |problem: &str| {
        Err(BadSettings {
            line: 0,
            problem: problem.to_owned(),
        })
    };
    let plain = once.has("no-tls");
    if plain == nodes.authorities.is_some() || (plain && database_tls.is_some()) {
        return whole("needs either authorities and database-tls, or no-tls");
    }
    let sites: BTreeSet<_> = nodes.all.values().map(|(site, _)| site).collect();
    if sites.len() != 2 {
        return whole("needs the nodes of two sites");
    }
    let any = database.is_some() || !histories.is_empty();
    if any && !plain && database_tls.is_none() {
        return whole("a database needs database-tls");
    }
    let open = |line: &Line, settings: &str| {
        Database::new(settings, database_tls.clone()).map_err(|error| line.wrong(error))
    };
    let mut history = BTreeMap::new();
    for line in &histories {
        let [site, settings] = line.exactly()?;
        let site = SiteId::new(site);
        if !sites.contains(&site) {
            return Err(line.wrong("no node is at this site"));
        }
        if history.insert(site, open(line, settings)?).is_some() {
            return Err(line.wrong("this site has a history already"));
        }
    }
    let database = match &database {
        None => None,
        Some(line) => {
            let [settings] = line.exactly()?;
            Some(open(line, settings)?)
        }
    };
    let settings = Settings {
        nodes,
        database,
        history,
        shadow_steps,
        soak: DAY * soak_days,
    };
    Ok((settings, token))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_read() {
        let example = include_str!("../../../deploy/config/cli.conf");
        let (settings, token) = parse(example).unwrap();
        assert_eq!(settings.nodes.all.len(), 4);
        assert_eq!(token, Path::new("/etc/caudalis/cli.token"));
        assert!(settings.database.is_some());
        assert_eq!(settings.history.len(), 2);
        assert_eq!((settings.shadow_steps, settings.soak), (360, DAY * 7));
    }

    #[test]
    fn mistakes_are_refused() {
        let good = "node a1 a x:1\nnode b1 b y:1\ntoken t\nno-tls\n";
        assert!(parse(good).is_ok());
        for (from, to, problem) in [
            ("no-tls", "", "needs either"),
            ("no-tls", "no-tls\nauthorities a", "needs either"),
            ("no-tls", "no-tls\ndatabase-tls a c k", "needs either"),
            (
                "no-tls",
                "authorities a\ndatabase host=d",
                "needs database-tls",
            ),
            ("no-tls", "no-tls\ndatabase d", "database:"),
            ("no-tls", "no-tls\nhistory c host=d", "no node is at"),
            (
                "no-tls",
                "no-tls\nhistory a host=d\nhistory a host=e",
                "has a history already",
            ),
            ("b1 b", "b1 a", "two sites"),
            ("node b1", "node a1", "there already"),
            ("token t", "", "token is missing"),
            ("token t", "token t\ncolour red", "no such setting"),
            ("token t", "token t\nshadow-steps 0", "without a comparison"),
            ("token t", "token t\nsoak-days 366", "at most 365"),
        ] {
            let error = parse(&good.replacen(from, to, 1)).unwrap_err();
            assert!(error.to_string().contains(problem), "{to}: {error}");
        }
    }
}
