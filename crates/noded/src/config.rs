use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use caudalis_core::SiteConfig;
use caudalis_db::Database;
use caudalis_host::{BadSettings, Line, Once, Tls, check_server, read_settings, token};
use caudalis_lease::Scope;
use caudalis_node::{NodeAddress, NodeConfig, PLUGIN_SCOPE};
use caudalis_proto::NodeId;

/// A version that stops the program does so within the first.
const TRIALS: (Duration, Duration) = (Duration::from_secs(5), Duration::from_secs(86_400));
/// Within less, no plan could be confirmed. An operator who waits longer has given up.
const PLAN_TIMEOUTS: (Duration, Duration) = (Duration::from_millis(500), Duration::from_secs(60));

/// Everything in the configuration file of a node.
#[derive(Clone, Debug)]
pub struct Program {
    /// Settings of the node. Its road and routes are still empty.
    pub node: NodeConfig,
    /// The file with the road, for as long as the database has not said anything else.
    pub road: PathBuf,
    /// Where the versions from the database are kept.
    pub versions: Option<PathBuf>,
    /// The database with the versions of the road.
    pub database: Option<Database>,
    /// The history of this site, and the file with what that does not have yet.
    pub history: Option<(Database, PathBuf)>,
    /// How long a new version must work before the node keeps it for good.
    pub trial: Duration,
    /// Where the operator API listens.
    pub api: SocketAddr,
    /// The files with its certificate and key.
    pub api_tls: Option<(PathBuf, PathBuf)>,
    /// The file with the operators.
    pub operators: PathBuf,
    /// Where to answer who asks whether the program is well.
    pub health: SocketAddr,
}

/// Reads the configuration file. `deploy/config/node.conf` explains each line.
pub fn read_config(text: &str) -> Result<Program, BadSettings> {
    let mut once = Once::default();
    let mut nodes = BTreeMap::new();
    let mut program = Program {
        node: NodeConfig {
            id: "".into(),
            nodes: BTreeMap::new(),
            etcd: Vec::new(),
            scope: Scope(String::new()),
            road: Default::default(),
            routes: Default::default(),
            log: PathBuf::new(),
            site: SiteConfig::default(),
            plugins: BTreeSet::new(),
            tls: None,
            etcd_tls: None,
        },
        road: PathBuf::new(),
        versions: None,
        database: None,
        history: None,
        trial: Duration::from_secs(60),
        api: SocketAddr::from(([127, 0, 0, 1], 8_080)),
        api_tls: None,
        operators: PathBuf::new(),
        health: SocketAddr::from(([127, 0, 0, 1], 8_081)),
    };
    let (mut database, mut database_tls) = (None::<Line>, None);
    let (mut history, mut audit) = (None::<Line>, None);
    let node = &mut program.node;
    for line in read_settings(text)? {
        if !matches!(line.key(), "site-node" | "plugin") {
            once.check(&line)?;
        }
        match line.key() {
            "node" => node.id = identifier(&line, line.exactly::<1>()?[0])?.into(),
            "network" => {
                let name = identifier(&line, line.exactly::<1>()?[0])?;
                // The lease of a plugin is kept under `plugin-NAME`, beside that of the network.
                if name.starts_with(PLUGIN_SCOPE) {
                    return Err(
                        line.wrong("a network is not called plugin-: a plugin could take control")
                    );
                }
                node.scope = Scope(name.to_owned());
            }
            "installation" => {
                node.site.lab = match line.exactly()? {
                    ["lab"] => true,
                    ["production"] => false,
                    _ => return Err(line.wrong("an installation is lab or production")),
                }
            }
            "release" => {
                let name: String = line.only()?;
                if name.split('.').any(|part| part.parse::<u32>().is_err()) {
                    return Err(line.wrong("use numbers and dots, such as 1.2.3"));
                }
                node.site.release = name;
            }
            "site-node" => {
                let [id, site, bus] = line.exactly()?;
                check_server(bus).map_err(|error| line.wrong(error))?;
                let address = NodeAddress {
                    site: identifier(&line, site)?.into(),
                    bus: bus.to_owned(),
                };
                let id = NodeId::new(identifier(&line, id)?);
                if nodes.values().any(|node: &NodeAddress| node.bus == bus) {
                    return Err(line.wrong("another node has this bus server"));
                }
                if nodes.insert(id, address).is_some() {
                    return Err(line.wrong("this node is there already"));
                }
            }
            "etcd" => {
                let ([first], rest) = line.first()?;
                node.etcd = [&[first.to_owned()], rest].concat();
                let url =
                    |url: &&String| !url.starts_with("http://") && !url.starts_with("https://");
                if let Some(bad) = node.etcd.iter().find(url) {
                    return Err(line.wrong(format!("{bad:?} is not a URL")));
                }
                // Each counts as a member when the node works out how long to wait for one.
                let different: BTreeSet<_> = node.etcd.iter().collect();
                if different.len() < node.etcd.len() {
                    return Err(line.wrong("a member is there twice"));
                }
            }
            "tls" => node.tls = Some(Tls::from_line(&line)?),
            "etcd-tls" => node.etcd_tls = Some(Tls::from_line(&line)?),
            "no-tls" => line.exactly::<0>().map(|_| ())?,
            "api-tls" => {
                let [certificate, key] = line.exactly()?;
                program.api_tls = Some((certificate.into(), key.into()));
            }
            "event-log" => node.log = line.path()?,
            "plan-timeout" => {
                node.site.plan_timeout = line.time_within(PLAN_TIMEOUTS.0, PLAN_TIMEOUTS.1)?
            }
            "shadow-steps" => {
                node.site.shadow_steps = line.only()?;
                if node.site.shadow_steps == 0 {
                    return Err(line.wrong("the gate cannot open without a comparison"));
                }
            }
            "plugin" => {
                let [plugin] = line.exactly()?;
                if !node.plugins.insert(identifier(&line, plugin)?.to_owned()) {
                    return Err(line.wrong("this plugin is there already"));
                }
            }
            "road" => program.road = line.path()?,
            "versions" => program.versions = Some(line.path()?),
            "database" => database = Some(line.clone()),
            "history" => history = Some(line.clone()),
            "audit-log" => audit = Some(line.path()?),
            "database-tls" => database_tls = Some(Tls::from_line(&line)?),
            "version-trial" => {
                program.trial = line.time_within(TRIALS.0, TRIALS.1)?;
            }
            "api" => program.api = line.address()?,
            "operators" => program.operators = line.path()?,
            "health" => program.health = line.address()?,
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&[
        "node",
        "network",
        "installation",
        "etcd",
        "event-log",
        "road",
        "operators",
    ])?;
    if !nodes.contains_key(&node.id) {
        return Err(BadSettings {
            line: 0,
            problem: format!("no site-node line for {}", node.id),
        });
    }
    node.nodes = nodes;
    if once.has("release") && !node.site.lab {
        return Err(BadSettings {
            line: 0,
            problem: "release is for a lab only: a node has the one of its build".to_owned(),
        });
    }
    let whole = |problem: &str| {
        Err(BadSettings {
            line: 0,
            problem: problem.to_owned(),
        })
    };
    if once.has("no-tls") {
        if !node.site.lab {
            return whole("no-tls is for a lab only");
        }
        if node.tls.is_some() || node.etcd_tls.is_some() {
            return whole("no-tls contradicts tls and etcd-tls");
        }
    } else if node.tls.is_none() || node.etcd_tls.is_none() {
        return whole("needs both tls and etcd-tls, or no-tls in a lab");
    }
    if database.is_some() != program.versions.is_some() {
        return whole("database and versions belong together");
    }
    if once.has("no-tls") && database_tls.is_some() {
        return whole("no-tls contradicts database-tls");
    }
    let any = database.is_some() || history.is_some();
    if any && database_tls.is_none() && !once.has("no-tls") {
        return whole("a database needs database-tls, or no-tls in a lab");
    }
    let open = |line: &Line| {
        let [settings] = line.exactly()?;
        Database::new(settings, database_tls.clone()).map_err(|error| line.wrong(error))
    };
    program.database = database.as_ref().map(open).transpose()?;
    program.history = match (&history, audit) {
        (Some(line), Some(audit)) => Some((open(line)?, audit)),
        (None, None) => None,
        _ => return whole("history and audit-log belong together"),
    };
    // An override of the gate is carried out whether or not somebody writes it down, and it only
    // means something if it cannot be done unaudited (ADR 0015).
    if program.history.is_none() && !node.site.lab {
        return whole("a production node needs history and audit-log");
    }
    let scheme = if node.etcd_tls.is_some() {
        "https://"
    } else {
        "http://"
    };
    if node.etcd.iter().any(|url| !url.starts_with(scheme)) {
        return whole("the etcd URLs need https:// with etcd-tls, and http:// without");
    }
    // Tokens of operators must not cross a network in the open.
    if program.api_tls.is_none() && !program.api.ip().is_loopback() && !node.site.lab {
        return whole("an API for other machines needs api-tls");
    }
    Ok(program)
}

fn identifier<'a>(line: &Line, word: &'a str) -> Result<&'a str, BadSettings> {
    token(word).map_err(|error| line.wrong(error))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/config/node.conf");

    /// Spec 020, AC1.
    #[test]
    fn the_timers_are_those_of_adr_0016() {
        let site = read_config(EXAMPLE).unwrap().node.site;
        assert_eq!(site.plan_timeout, Duration::from_secs(5));
        assert!(EXAMPLE.contains("\n#plan-timeout 5s\n"));
        // Not decided by the ADR.
        assert_eq!(site.shadow_steps, 360);
        assert!(EXAMPLE.contains("\n#shadow-steps 360\n"));
    }

    /// AC1.
    #[test]
    fn the_example_is_read() {
        let program = read_config(EXAMPLE).unwrap();
        assert_eq!(program.node.id, "a1".into());
        assert_eq!((program.node.nodes.len(), program.node.etcd.len()), (4, 5));
        assert!(!program.node.site.lab);
    }

    #[test]
    fn mistakes_are_refused() {
        let good = "node a\nnetwork n\ninstallation lab\netcd http://e:1\nevent-log l\nroad r\n\
                    operators o\nsite-node a s b:1\nno-tls\n";
        assert!(read_config(good).unwrap().node.site.lab);
        let other = read_config(&format!("{good}\nrelease 99.0")).unwrap();
        assert_eq!(other.node.site.release, "99.0");
        for (added, problem) in [
            ("node b", "line 10: node: may be given only once"),
            ("site-node a s c:1", "there already"),
            ("site-node b s x:port", "x:port"),
            ("site-node b s b:1", "another node has"),
            ("plan-timeout 0s", "from 500ms to 60s"),
            ("plan-timeout 61s", "from 500ms to 60s"),
            ("shadow-steps 0", "without a comparison"),
            ("plugin p\nplugin p", "there already"),
            ("api 8080", "8080"),
            ("colour red", "no such setting"),
            ("tls a c k", "contradicts"),
            ("etcd-tls a c k", "contradicts"),
            ("no-tls", "only once"),
            ("api-tls c", "api-tls"),
        ] {
            let error = read_config(&format!("{good}{added}")).unwrap_err();
            assert!(error.to_string().contains(problem), "{added}: {error}");
        }
        for (from, to, problem) in [
            ("node a\n", "node b\n", "no site-node line for b"),
            ("node a\n", "", "node is missing"),
            ("installation lab", "installation test", "lab or production"),
            ("installation lab\n", "", "installation is missing"),
            ("http://e:1", "http://e:1 e:2", "is not a URL"),
            ("http://e:1", "http://e:1 http://e:1", "there twice"),
            ("event-log l", "event-log \"\"", "needs a name"),
            ("network n", "network n.m", "n.m"),
            (
                "network n",
                "network plugin-p",
                "a plugin could take control",
            ),
            ("no-tls", "no-tls\nversions v", "belong together"),
            ("no-tls", "no-tls\ndatabase host=d", "belong together"),
            ("no-tls", "no-tls\nversions v\ndatabase d", "database:"),
            (
                "no-tls",
                "no-tls\nversions v\ndatabase host=d\ndatabase-tls a c k",
                "contradicts",
            ),
            (
                "no-tls",
                "tls a c k\netcd-tls a c k\nversions v\ndatabase host=d",
                "needs database-tls",
            ),
            ("no-tls", "", "needs both tls and etcd-tls"),
            ("no-tls", "tls a c k", "needs both tls and etcd-tls"),
            ("no-tls", "tls a c k\netcd-tls a c k", "need https://"),
            ("no-tls", "no-tls yes", "no-tls"),
            (
                "installation lab",
                "installation production",
                "for a lab only",
            ),
            ("http://e:1", "https://e:1", "http:// without"),
            ("no-tls", "no-tls\nrelease 1.2-rc1", "numbers and dots"),
            // A production node says what it is.
            (
                "installation lab\n",
                "installation production\nrelease 1.2\n",
                "release is for a lab only",
            ),
        ] {
            let error = read_config(&good.replacen(from, to, 1)).unwrap_err();
            assert!(error.to_string().contains(problem), "{to}: {error}");
        }
    }

    /// AC5 of spec 010.
    #[test]
    fn a_production_api_for_others_has_tls() {
        let example = include_str!("../../../deploy/config/node.conf");
        for (added, good) in [
            ("api 127.0.0.1:1", true),
            ("api [::1]:1", true),
            ("api 0.0.0.0:1", false),
            ("api 192.0.2.1:1", false),
            ("api 0.0.0.0:1\napi-tls c k", true),
        ] {
            let result = read_config(&format!("{example}\n{added}"));
            assert_eq!(result.is_ok(), good, "{added}: {result:?}");
        }
        let program = read_config(example).unwrap();
        assert!(program.node.tls.is_some() && program.node.etcd_tls.is_some());
    }

    /// ADR 0015: nothing overrides the gate of a production node unaudited.
    #[test]
    fn a_production_node_has_an_audit_log() {
        assert!(read_config(EXAMPLE).unwrap().history.is_some());
        let lines = EXAMPLE.lines();
        let without =
            |line: &&str| !line.starts_with("history ") && !line.starts_with("audit-log ");
        let silent = lines.filter(without).collect::<Vec<_>>().join("\n");
        assert_ne!(silent, EXAMPLE.trim_end());
        let error = read_config(&silent).unwrap_err();
        assert!(
            error.to_string().contains("needs history and audit-log"),
            "{error}"
        );
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(
            lines in proptest::collection::vec(
                "(node|network|installation|site-node|etcd|event-log|plan-timeout|shadow-steps|plugin|api|tls|no-tls)\
                 ( [a-z0-9:.]{0,6}| lab| 3s| http://x| \"\")*",
                0..12,
            )
        ) {
            let _ = read_config(&lines.join("\n"));
        }
    }
}
