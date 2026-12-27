use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;

use caudalis_host::{BadSettings, Once, Tls, check_server, read_settings, token};
use caudalis_proto::{FieldProcessorId, SiteId};

use crate::Listed;

/// Everything in the configuration file of the manager's program.
#[derive(Clone, Debug)]
pub struct Program {
    /// The field processor.
    pub field: FieldProcessorId,
    /// Each site with its bus servers.
    pub sites: BTreeMap<SiteId, Vec<String>>,
    /// How to prove who this is.
    pub tls: Option<Tls>,
    /// Where to keep which features are on.
    pub state: PathBuf,
    /// The services, in the order in which people see them.
    pub listed: Vec<Listed>,
    /// The unit of each service, by name.
    pub units: BTreeMap<String, String>,
    /// Where to answer who asks whether the program is well.
    pub health: SocketAddr,
}

/// Reads the configuration file. `deploy/config/fp-manager.conf` explains each line. `read` gives the
/// configuration of the agent, which says what each driver serves.
pub fn read_config(
    text: &str,
    read: impl FnOnce(&PathBuf) -> Result<String, String>,
) -> Result<Program, BadSettings> {
    let mut once = Once::default();
    let mut field = FieldProcessorId::new("");
    let mut sites = BTreeMap::new();
    let mut tls = None;
    let mut state = PathBuf::new();
    let mut health = SocketAddr::from(([127, 0, 0, 1], 8_083));
    let mut listed: Vec<Listed> = Vec::new();
    let mut units = BTreeMap::new();
    // The driver of the agent that each feature is.
    let mut drivers = BTreeMap::new();
    let mut agent = None;
    for line in read_settings(text)? {
        if !matches!(line.key(), "site" | "service" | "feature" | "driver") {
            once.check(&line)?;
        }
        let name = |word| token(word).map_err(|error| line.wrong(error));
        match line.key() {
            "field-processor" => field = name(line.exactly::<1>()?[0])?.into(),
            "state" => state = line.path()?,
            "health" => health = line.address()?,
            "tls" => tls = Some(Tls::from_line(&line)?),
            "no-tls" => line.exactly::<0>().map(|_| ())?,
            "agent-config" => agent = Some(line.path()?),
            "site" => {
                let ([site], servers) = line.first()?;
                if servers.is_empty() {
                    return Err(line.wrong("a site needs a bus server"));
                }
                for server in servers {
                    check_server(server).map_err(|error| line.wrong(error))?;
                }
                if sites.insert(site.into(), servers.to_vec()).is_some() {
                    return Err(line.wrong("this site is there already"));
                }
            }
            kind @ ("service" | "feature" | "driver") => {
                let [word, unit, title] = line.exactly()?;
                let word = name(word)?.to_owned();
                // It becomes an argument of a program.
                let good = |c: char| c.is_ascii_alphanumeric() || "-_.@".contains(c);
                let is_unit = unit.ends_with(".service") && !unit.starts_with('-');
                if !is_unit || !unit.chars().all(good) {
                    return Err(line.wrong(format!("{unit:?} is no unit of a service")));
                }
                if units.insert(word.clone(), unit.to_owned()).is_some() {
                    return Err(line.wrong(format!("{word} is there already")));
                }
                if kind == "driver" {
                    drivers.insert(word.clone(), line.clone());
                }
                listed.push(Listed {
                    name: word,
                    title: title.to_owned(),
                    feature: kind != "service",
                    devices: Vec::new(),
                });
            }
            _ => return Err(line.wrong("there is no such setting")),
        }
    }
    once.need(&["field-processor", "state", "agent-config"])?;
    let whole = |problem: String| BadSettings { line: 0, problem };
    if sites.is_empty() {
        return Err(whole("there is no site".into()));
    }
    // Nobody should go without by mistake.
    if once.has("no-tls") == tls.is_some() {
        return Err(whole("needs either tls or no-tls".into()));
    }
    let text = read(&agent.unwrap_or_default()).map_err(whole)?;
    let agent = caudalis_fp_agent::read_config(&text);
    let agent = agent.map_err(|error| whole(format!("the agent's configuration: {error}")))?;
    if agent.field.agent.id != field {
        let other = &agent.field.agent.id;
        return Err(whole(format!("the agent's configuration is of {other}")));
    }
    // A driver missing here could not be restarted, and nobody would know that it is needed.
    let known: BTreeSet<_> = drivers.keys().map(String::as_str).collect();
    let needed = agent.drivers.needed();
    let mut names = needed.keys();
    if let Some(name) = names.find(|name| !known.contains(**name)) {
        return Err(whole(format!("the agent's driver {name} has no line here")));
    }
    for service in &mut listed {
        if let Some(devices) = needed.get(service.name.as_str())
            && drivers.contains_key(&service.name)
        {
            service.devices = devices.iter().map(|d| d.as_str().to_owned()).collect();
        }
    }
    Ok(Program {
        field,
        sites,
        tls,
        state,
        listed,
        units,
        health,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../deploy/config/fp-manager.conf");
    const AGENT: &str = include_str!("../../../deploy/config/fp-agent.conf");

    fn read(text: &str) -> Result<Program, BadSettings> {
        read_config(text, |path| {
            assert_eq!(path.to_str(), Some("/etc/caudalis/fp-agent.conf"));
            Ok(AGENT.to_owned())
        })
    }

    #[test]
    fn reads_the_example() {
        let program = read(EXAMPLE).unwrap();
        assert_eq!(program.field, "fp1".into());
        assert_eq!(program.sites.len(), 2);
        let of = |name: &str| program.listed.iter().find(|s| s.name == name).unwrap();
        assert!(!of("agent").feature && of("rta").feature);
        assert_eq!(of("sample").devices.len(), 4);
        assert!(of("rta").devices.is_empty());
        assert_eq!(program.units["agent"], "caudalis-fp-agent.service");
    }

    /// Or a driver that only reads road loops would be switched off, because no sign needs it.
    #[test]
    fn a_driver_is_needed_for_its_stations_too() {
        let agent = |line: &str| {
            let agent = format!("{AGENT}\n{line}\n");
            read_config(EXAMPLE, move |_| Ok(agent.clone()))
        };
        let program = agent("station det1 loops 2").unwrap();
        let loops = program.listed.iter().find(|s| s.name == "loops").unwrap();
        assert_eq!(loops.devices, ["det1"]);
        let error = agent("station det1 unknown 2").unwrap_err().to_string();
        assert!(error.contains("unknown has no line"), "{error}");
    }

    #[test]
    fn mistakes_are_told() {
        let without = |word: &str| {
            let lines = EXAMPLE.lines().filter(|line| !line.starts_with(word));
            lines.collect::<Vec<_>>().join("\n")
        };
        let with = |line: &str| format!("{EXAMPLE}\n{line}\n");
        let cases = [
            (without("site"), "no site"),
            (without("tls"), "tls or no-tls"),
            (without("driver sample"), "sample has no line"),
            (with("no-tls"), "tls or no-tls"),
            (with("service agent x.service X"), "already"),
            (with("service x --now.service X"), "no unit"),
            (with("service x \"a b.service\" X"), "no unit"),
            (with("service x ssh.socket X"), "no unit"),
            (with("shell yes"), "no such setting"),
            (
                EXAMPLE.replace("processor fp1", "processor fp2"),
                "is of fp1",
            ),
        ];
        for (text, why) in cases {
            let error = read(&text).unwrap_err().to_string();
            assert!(error.contains(why), "{error}");
        }
    }
}
