use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use caudalis_core::SiteConfig;
use caudalis_host::{BadSettings, Line, Once, check_server, read_settings, token};
use caudalis_lease::Scope;
use caudalis_node::{NodeAddress, NodeConfig};
use caudalis_proto::NodeId;

/// Within less, no plan could be confirmed. An operator who waits longer has given up.
const PLAN_TIMEOUTS: (Duration, Duration) = (Duration::from_millis(500), Duration::from_secs(60));

/// Everything in the configuration file of a node.
#[derive(Clone, Debug)]
pub struct Program {
    /// Settings of the node. Its road and routes are still empty.
    pub node: NodeConfig,
    /// The file with the road.
    pub road: PathBuf,
    /// Where the operator API listens.
    pub api: SocketAddr,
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
        },
        road: PathBuf::new(),
        api: SocketAddr::from(([127, 0, 0, 1], 8_080)),
        operators: PathBuf::new(),
        health: SocketAddr::from(([127, 0, 0, 1], 8_081)),
    };
    let node = &mut program.node;
    for line in read_settings(text)? {
        if !matches!(line.key(), "site-node" | "plugin") {
            once.check(&line)?;
        }
        match line.key() {
            "node" => node.id = identifier(&line, line.exactly::<1>()?[0])?.into(),
            "network" => {
                node.scope = Scope(identifier(&line, line.exactly::<1>()?[0])?.to_owned());
            }
            "installation" => {
                node.site.lab = match line.exactly()? {
                    ["lab"] => true,
                    ["production"] => false,
                    _ => return Err(line.wrong("an installation is lab or production")),
                }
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
                let url = |url: &&String| !url.starts_with("http://");
                if let Some(bad) = node.etcd.iter().find(url) {
                    return Err(line.wrong(format!("{bad:?} does not start with http://")));
                }
                // Each counts as a member when the node works out how long to wait for one.
                let different: BTreeSet<_> = node.etcd.iter().collect();
                if different.len() < node.etcd.len() {
                    return Err(line.wrong("a member is there twice"));
                }
            }
            "event-log" => node.log = line.path()?,
            "plan-timeout" => {
                node.site.plan_timeout = line.time_within(PLAN_TIMEOUTS.0, PLAN_TIMEOUTS.1)?
            }
            "plugin" => {
                let [plugin] = line.exactly()?;
                if !node.plugins.insert(identifier(&line, plugin)?.to_owned()) {
                    return Err(line.wrong("this plugin is there already"));
                }
            }
            "road" => program.road = line.path()?,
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
    Ok(program)
}

fn identifier<'a>(line: &Line, word: &'a str) -> Result<&'a str, BadSettings> {
    token(word).map_err(|error| line.wrong(error))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_core::PROVISIONAL_PLAN_TIMEOUT;
    use proptest::prelude::*;

    use super::*;

    /// AC1.
    #[test]
    fn the_example_is_read() {
        let program = read_config(include_str!("../../../deploy/config/node.conf")).unwrap();
        assert_eq!(program.node.id, "a1".into());
        assert_eq!((program.node.nodes.len(), program.node.etcd.len()), (4, 5));
        assert_eq!(program.node.site.plan_timeout, PROVISIONAL_PLAN_TIMEOUT);
        assert!(!program.node.site.lab);
    }

    #[test]
    fn mistakes_are_refused() {
        let good = "node a\nnetwork n\ninstallation lab\netcd http://e:1\nevent-log l\nroad r\n\
                    operators o\nsite-node a s b:1\n";
        assert!(read_config(good).unwrap().node.site.lab);
        for (added, problem) in [
            ("node b", "line 9: node: may be given only once"),
            ("site-node a s c:1", "there already"),
            ("site-node b s x:port", "x:port"),
            ("site-node b s b:1", "another node has"),
            ("plan-timeout 0s", "from 500ms to 60s"),
            ("plan-timeout 61s", "from 500ms to 60s"),
            ("plugin p\nplugin p", "there already"),
            ("api 8080", "8080"),
            ("colour red", "no such setting"),
        ] {
            let error = read_config(&format!("{good}{added}")).unwrap_err();
            assert!(error.to_string().contains(problem), "{added}: {error}");
        }
        for (from, to, problem) in [
            ("node a\n", "node b\n", "no site-node line for b"),
            ("node a\n", "", "node is missing"),
            ("installation lab", "installation test", "lab or production"),
            ("installation lab\n", "", "installation is missing"),
            ("http://e:1", "http://e:1 e:2", "does not start with"),
            ("http://e:1", "http://e:1 http://e:1", "there twice"),
            ("event-log l", "event-log \"\"", "needs a name"),
            ("network n", "network n.m", "n.m"),
        ] {
            let error = read_config(&good.replacen(from, to, 1)).unwrap_err();
            assert!(error.to_string().contains(problem), "{to}: {error}");
        }
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(
            lines in proptest::collection::vec(
                "(node|network|installation|site-node|etcd|event-log|plan-timeout|plugin|api)\
                 ( [a-z0-9:.]{0,6}| lab| 3s| http://x| \"\")*",
                0..12,
            )
        ) {
            let _ = read_config(&lines.join("\n"));
        }
    }
}
