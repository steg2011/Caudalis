use caudalis_db::Database;
use caudalis_host::Tls;

use crate::{Docker, Pki, free_dir};

/// The image with Postgres and TimescaleDB.
const DB_IMAGE: &str = "timescale/timescaledb:2.32.3-pg17";

/// A database as in the lab, with the certificates and rights of a real one.
pub struct DatabaseServer {
    pub docker: Docker,
    pki: Pki,
}

impl DatabaseServer {
    /// Starts it, and waits until it answers.
    pub fn new() -> Self {
        let dir = free_dir();
        let pki = Pki::new(dir.join("pki"), &["a"]);
        for (name, also) in [("db", &["localhost"][..]), ("admin", &[]), ("node-a1", &[])] {
            pki.issue("a", name, also);
        }
        let tls = pki.of("db");
        for (from, to) in [
            (&tls.authorities, "ca.pem"),
            (&tls.certificate, "certificate.pem"),
            (&tls.key, "key.pem"),
        ] {
            std::fs::create_dir_all(dir.join("tls")).unwrap();
            std::fs::copy(from, dir.join("tls").join(to)).unwrap();
        }
        let deploy = concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy");
        let docker = Docker::new();
        let volumes = [
            format!("{deploy}/lab/database:/lab/database:ro"),
            format!("{deploy}/config/database:/config:ro"),
            format!("{}:/tls:ro", dir.join("tls").display()),
        ];
        let mut options = vec!["--entrypoint", "/lab/database"];
        volumes
            .iter()
            .for_each(|volume| options.extend(["--volume", volume]));
        docker.run_with("db", &options, DB_IMAGE, &[]);
        let ready = "PostgreSQL init process complete";
        for _ in 0..300 {
            let said = docker.all_logs("db");
            let after = said.split(ready).nth(1);
            if after.is_some_and(|said| said.contains("ready to accept connections")) {
                return Self { docker, pki };
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("no database: {}", docker.all_logs("db"));
    }

    /// The database for somebody with this certificate.
    pub fn as_user(&self, user: &str, certificate: &str) -> Database {
        self.with(user, Some(self.pki.of(certificate)))
    }

    /// The same with any certificate or none.
    pub fn with(&self, user: &str, tls: Option<Tls>) -> Database {
        // The name in the certificate of the server, and where it is.
        let address = self.docker.address("db");
        let settings = format!("host=localhost hostaddr={address} dbname=caudalis user={user}");
        Database::new(&settings, tls).unwrap()
    }

    /// The same with another server, on this port of this machine, that comes first.
    pub fn beside(&self, user: &str, certificate: &str, port: u16) -> Database {
        let address = self.docker.address("db");
        let settings = format!(
            "host=localhost,localhost hostaddr=127.0.0.1,{address} port={port},5432 \
             dbname=caudalis user={user}"
        );
        Database::new(&settings, Some(self.pki.of(certificate))).unwrap()
    }

    /// The administrator's.
    pub fn admin(&self) -> Database {
        self.as_user("caudalis_admin", "admin")
    }

    /// A node's.
    pub fn node(&self) -> Database {
        self.as_user("caudalis_node", "node-a1")
    }

    /// The history on this server, for the administrator and for a node.
    pub fn history(&self) -> [Database; 2] {
        let address = self.docker.address("db");
        [("caudalis_admin", "admin"), ("caudalis_node", "node-a1")].map(|(user, certificate)| {
            let settings =
                format!("host=localhost hostaddr={address} dbname=caudalis_history user={user}");
            Database::new(&settings, Some(self.pki.of(certificate))).unwrap()
        })
    }

    /// Runs a command of the superuser and returns what it prints.
    pub fn sql(&self, command: &str) -> Result<String, String> {
        self.sql_in("caudalis", command)
    }

    /// The same in another database.
    pub fn sql_in(&self, database: &str, command: &str) -> Result<String, String> {
        let psql = ["psql", "-qAt", "-v", "ON_ERROR_STOP=1", database, "-c"];
        self.docker
            .exec("db", "postgres", &[&psql[..], &[command]].concat())
    }
}

impl Default for DatabaseServer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DatabaseServer {
    fn drop(&mut self) {
        if let Some(dir) = self.pki.dir().parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
