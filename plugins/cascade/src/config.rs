use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use caudalis_host::{BadSettings, Once, read_settings, token};
use caudalis_proto::plugin::Incident;

/// Where the name of the camera goes in the name of a node.
const CAMERA: &str = "{camera}";
/// The most cameras that a node takes from one integration.
const CAMERAS: usize = 1_000;

/// How to talk to the camera server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Security {
    /// In clear text, and anybody may say that he is the server. For tests only.
    None,
    /// Signed and encrypted, with Basic256Sha256. The certificates are in this directory: our own, and in `trusted` that of
    /// the server.
    Encrypted(PathBuf),
}

/// One camera.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraPlace {
    /// Its name here.
    pub id: String,
    /// The corridor that it looks at.
    pub corridor: String,
    /// Where on it.
    pub position_m: u32,
    /// What the camera server calls it.
    pub name: String,
}

/// The camera server, its cameras, and how its nodes are called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// As `opc.tcp://host:port/`.
    pub server: String,
    /// How to talk to it.
    pub security: Security,
    /// The URI of the namespace that has the nodes.
    pub namespace: String,
    /// The node that says whether a camera has a picture.
    pub connected: String,
    /// The node of each kind of incident.
    pub incidents: BTreeMap<Incident, String>,
    /// The cameras.
    pub cameras: Vec<CameraPlace>,
}

impl Config {
    /// The name of a node for one camera.
    pub(crate) fn node(pattern: &str, camera: &CameraPlace) -> String {
        pattern.replace(CAMERA, &camera.name)
    }
}

/// What a kind of incident is called in the configuration.
fn incident(name: &str) -> Option<Incident> {
    Some(match name {
        "collision" => Incident::Collision,
        "stopped-vehicle" => Incident::StoppedVehicle,
        "wrong-way" => Incident::WrongWay,
        "pedestrian" => Incident::Pedestrian,
        "fallen-object" => Incident::FallenObject,
        "fire" => Incident::Fire,
        "congestion" => Incident::Congestion,
        "slow-traffic" => Incident::SlowTraffic,
        _ => return None,
    })
}

/// Reads the file that names the camera server and its cameras. `deploy/config/cascade.conf` explains it.
pub fn read_config(text: &str) -> Result<Config, BadSettings> {
    let mut config = Config {
        server: String::new(),
        security: Security::None,
        namespace: String::new(),
        connected: String::new(),
        incidents: BTreeMap::new(),
        cameras: Vec::new(),
    };
    let mut once = Once::default();
    let (mut ids, mut names) = (BTreeSet::new(), BTreeSet::new());
    let pattern = |line: &caudalis_host::Line, text: &str| match text.contains(CAMERA) {
        true => Ok(text.to_owned()),
        false => Err(line.wrong(format!("{CAMERA} is missing in the name of the node"))),
    };
    for line in read_settings(text)? {
        if !matches!(line.key(), "incident" | "camera") {
            once.check(&line)?;
        }
        match line.key() {
            "server" => {
                let [server] = line.exactly()?;
                if !server.starts_with("opc.tcp://") {
                    return Err(line.wrong("the server is opc.tcp://host:port/"));
                }
                config.server = server.to_owned();
            }
            "security" => config.security = Security::Encrypted(line.path()?),
            "no-security" => {
                let [] = line.exactly()?;
            }
            "namespace" => config.namespace = line.only()?,
            "connected" => config.connected = pattern(&line, line.exactly::<1>()?[0])?,
            "incident" => {
                let [name, node] = line.exactly()?;
                let kind = incident(name).ok_or_else(|| line.wrong("no such kind of incident"))?;
                if config
                    .incidents
                    .insert(kind, pattern(&line, node)?)
                    .is_some()
                {
                    return Err(line.wrong("this kind of incident is there already"));
                }
            }
            "camera" => {
                let ([id, corridor, position], name) = line.first()?;
                let id = token(id).map_err(|error| line.wrong(error))?;
                let name = match name {
                    [] => id,
                    [name] => name,
                    _ => return Err(line.wrong("a camera has one name in the camera server")),
                };
                if !ids.insert(id.to_owned()) || !names.insert(name.to_owned()) {
                    return Err(line.wrong("this camera is there already"));
                }
                if config.cameras.len() == CAMERAS {
                    return Err(line.wrong(format!("more than {CAMERAS} cameras")));
                }
                config.cameras.push(CameraPlace {
                    id: id.to_owned(),
                    corridor: corridor.to_owned(),
                    position_m: line.parse(position)?,
                    name: name.to_owned(),
                });
            }
            _ => return Err(line.wrong("no such setting")),
        }
    }
    once.need(&["server", "namespace", "connected"])?;
    let missing = |problem: &str| BadSettings {
        line: 0,
        problem: problem.to_owned(),
    };
    if once.has("security") == once.has("no-security") {
        return Err(missing("either `security` or `no-security` is needed"));
    }
    if config.cameras.is_empty() || config.incidents.is_empty() {
        return Err(missing("a camera and a kind of incident are needed"));
    }
    Ok(config)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const GOOD: &str = "server opc.tcp://192.0.2.1:4840/\nno-security\nnamespace urn:x\n\
        connected {camera}.Connected\nincident fire {camera}.Fire\ncamera c1 north 500\ncamera c2 north 900 Cam_2\n";

    #[test]
    fn reads_cameras_and_their_names() {
        let config = read_config(GOOD).unwrap();
        assert_eq!(config.cameras[0].name, "c1");
        assert_eq!(config.cameras[1].position_m, 900);
        let node = Config::node(&config.incidents[&Incident::Fire], &config.cameras[1]);
        assert_eq!(node, "Cam_2.Fire");
        assert_eq!(config.security, Security::None);
        let safe = GOOD.replace("no-security", "security /etc/pki");
        let expected = Security::Encrypted("/etc/pki".into());
        assert_eq!(read_config(&safe).unwrap().security, expected);
    }

    #[test]
    fn reads_the_example() {
        let example = include_str!("../../../deploy/config/cascade.conf");
        let config = read_config(example).unwrap();
        assert_eq!((config.incidents.len(), config.cameras.len()), (8, 2));
        assert_eq!(config.cameras[1].name, "Tunnel entry");
    }

    #[test]
    fn says_what_is_wrong() {
        for (from, to, problem) in [
            ("no-security\n", "", "either `security`"),
            (
                "no-security",
                "no-security\nsecurity /x",
                "either `security`",
            ),
            ("opc.tcp", "http", "opc.tcp://"),
            ("{camera}.Fire", "Fire", "is missing"),
            ("incident fire", "incident rain", "no such kind"),
            ("camera c2", "camera c1", "there already"),
            ("Cam_2", "c1", "there already"),
            ("namespace urn:x\n", "", "namespace"),
            (
                "camera c1 north 500\ncamera c2 north 900 Cam_2\n",
                "",
                "a camera and",
            ),
            ("no-security", "no-security\nspeed 5", "no such setting"),
        ] {
            let error = read_config(&GOOD.replacen(from, to, 1)).unwrap_err();
            assert!(error.to_string().contains(problem), "{to}: {error}");
        }
    }
}
