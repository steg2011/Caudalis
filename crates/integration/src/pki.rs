use std::path::{Path, PathBuf};
use std::process::Command;

use caudalis_host::Tls;

/// The authorities and certificates of one installation, made by `scripts/dev-ca.sh`.
pub struct Pki(PathBuf);

impl Pki {
    /// `sites` get an authority each. The names of the files begin with that of the directory.
    pub fn new(dir: PathBuf, sites: &[&str]) -> Self {
        let pki = Self(dir);
        for site in sites {
            pki.run(&["authority"], &[site]);
        }
        pki
    }

    fn run(&self, before: &[&str], after: &[&str]) {
        self.run_with(before, after, "30");
    }

    fn run_with(&self, before: &[&str], after: &[&str], days: &str) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/dev-ca.sh");
        let output = Command::new(script)
            .args(before)
            .arg(&self.0)
            .args(after)
            .env("DAYS", days)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{before:?} {after:?}: {error}");
    }

    /// The certificate of `name`, made now. `also` is where others reach it.
    pub fn issue(&self, site: &str, name: &str, also: &[&str]) -> Tls {
        self.run(&["certificate"], &[&[site, name], also].concat());
        self.of(name)
    }

    /// One that has run out already.
    pub fn issue_expired(&self, site: &str, name: &str, also: &[&str]) -> Tls {
        self.run_with(&["certificate"], &[&[site, name], also].concat(), "0");
        // It is valid for this second.
        std::thread::sleep(std::time::Duration::from_millis(1_100));
        self.of(name)
    }

    /// The files of `name`.
    pub fn of(&self, name: &str) -> Tls {
        Tls {
            authorities: self.0.join("ca.pem"),
            certificate: self.0.join(format!("{name}.pem")),
            key: self.0.join(format!("{name}.key")),
        }
    }

    /// Where the files are.
    pub fn dir(&self) -> &Path {
        &self.0
    }
}

/// The configuration of a bus server that takes only these users (spec 010). Everything is in
/// `/pki` there.
pub fn bus_config(name: &str, users: &str) -> String {
    format!(
        r#"listen: "0.0.0.0:4222"
tls {{
  cert_file: "/pki/{name}.pem"
  key_file: "/pki/{name}.key"
  ca_file: "/pki/ca.pem"
  verify_and_map: true
  min_version: "1.3"
  timeout: 10
}}
{users}
authorization {{ users: $bus_users }}
"#
    )
}
