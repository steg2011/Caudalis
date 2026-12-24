use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use caudalis_api::Client;
use caudalis_host::{BadSettings, Once, read_settings};
use caudalis_proto::{NodeId, SiteId};

/// What the probe needs to know.
#[derive(Debug)]
pub struct Settings {
    /// Where it stands.
    pub site: SiteId,
    /// The nodes that it asks.
    pub nodes: BTreeMap<NodeId, Client>,
    /// The file for its report.
    pub state: PathBuf,
    /// Where it answers `/healthz` and `/availability`.
    pub health: SocketAddr,
}

/// Reads the settings, and the token from a file of its own.
pub fn read_settings_file(text: &str) -> Result<Settings, String> {
    let (settings, token) = parse(text).map_err(|error| error.to_string())?;
    let name = |error| format!("{}: {error}", token.display());
    let token = std::fs::read_to_string(&token).map_err(name)?;
    Ok(settings(token.trim()))
}

/// The settings of somebody with a token, and the file with it.
pub(crate) fn parse(text: &str) -> Result<(impl FnOnce(&str) -> Settings, PathBuf), BadSettings> {
    let mut once = Once::default();
    let mut nodes: BTreeMap<NodeId, String> = BTreeMap::new();
    let (mut site, mut state, mut token) = (String::new(), PathBuf::new(), PathBuf::new());
    let mut authorities = None;
    let mut health = SocketAddr::from(([127, 0, 0, 1], 8083));
    for line in read_settings(text)? {
        if line.key() != "node" {
            once.check(&line)?;
        }
        match line.key() {
            "node" => {
                let [id, api] = line.exactly()?;
                if nodes.insert(NodeId::new(id), api.to_owned()).is_some() {
                    return Err(line.wrong("this node is there already"));
                }
            }
            "site" => site = line.only()?,
            "state" => state = line.path()?,
            "token" => token = line.path()?,
            "health" => health = line.address()?,
            "authorities" => authorities = Some(line.path()?),
            "no-tls" => line.exactly::<0>().map(|_| ())?,
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&["site", "state", "token"])?;
    let whole = |problem: &str| BadSettings {
        line: 0,
        problem: problem.to_owned(),
    };
    if once.has("no-tls") == authorities.is_some() {
        return Err(whole("needs either authorities or no-tls"));
    }
    if nodes.is_empty() {
        return Err(whole("node is missing"));
    }
    let settings = move |secret: &str| {
        let client = |api: String| {
            let client = Client::new(api, secret);
            match &authorities {
                Some(authorities) => client.trusting(authorities),
                None => client,
            }
        };
        let nodes = nodes.into_iter().map(|(id, api)| (id, client(api)));
        Settings {
            site: SiteId::new(site),
            nodes: nodes.collect(),
            state,
            health,
        }
    };
    Ok((settings, token))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_example_is_read() {
        let example = include_str!("../../../deploy/config/probe.conf");
        let (settings, token) = parse(example).unwrap();
        assert_eq!(token, Path::new("/etc/caudalis/probe.token"));
        let settings = settings("t");
        assert_eq!(settings.nodes.len(), 4);
        assert_eq!(settings.health.port(), 8083);
        assert!(settings.health.ip().is_loopback());
    }

    #[test]
    fn mistakes_are_refused() {
        let good = "site a\nnode a1 x:1\nstate s\ntoken t\nno-tls\n";
        assert!(parse(good).is_ok());
        for (from, to, problem) in [
            ("no-tls", "", "needs either"),
            ("no-tls", "no-tls\nauthorities a", "needs either"),
            ("node a1 x:1", "", "node is missing"),
            ("node a1 x:1", "node a1 x:1\nnode a1 y:1", "there already"),
            ("site a", "", "site is missing"),
            ("site a", "site a\nsite b", "only once"),
            ("token t", "token t\ncolour red", "no such setting"),
        ] {
            let error = parse(&good.replacen(from, to, 1)).err().unwrap();
            assert!(error.to_string().contains(problem), "{to}: {error}");
        }
    }
}
