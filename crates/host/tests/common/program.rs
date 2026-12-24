//! Runs one of our programs the way systemd does, with a socket that hears what it says.

use std::collections::BTreeSet;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct Program {
    process: Child,
    exe: &'static str,
    systemd: UnixDatagram,
    health: SocketAddr,
    socket: PathBuf,
}

/// Writes the files to a new directory. `DIR` stands for it in all of them.
fn prepare(test: &str, config: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("program-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, text: &str| {
        let text = text.replace("DIR", dir.to_str().unwrap());
        std::fs::write(dir.join(name), text).unwrap();
    };
    write("conf", config);
    files.iter().for_each(|(name, text)| write(name, text));
    dir
}

/// The program, in the emulator that cargo uses for the tests of another machine (`just arm`).
fn command(exe: &str) -> Command {
    let emulator = std::env::var("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER");
    match emulator {
        Ok(emulator) if cfg!(target_arch = "aarch64") => {
            let mut command = Command::new(emulator);
            command.arg(exe);
            command
        }
        _ => Command::new(exe),
    }
}

impl Program {
    /// `HEALTH` stands for a free port in the configuration.
    pub fn start(exe: &'static str, test: &str, config: &str, files: &[(&str, &str)]) -> Self {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let health = free.local_addr().unwrap();
        drop(free);
        let config = config.replace("HEALTH", &health.port().to_string());
        let dir = prepare(test, &config, files);
        // The path of a socket must be short.
        let socket = std::env::temp_dir().join(format!("caudalis-{test}-{}", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let systemd = UnixDatagram::bind(&socket).unwrap();
        let patience = Some(Duration::from_secs(20));
        systemd.set_read_timeout(patience).unwrap();
        let process = command(exe)
            .arg(dir.join("conf"))
            .env("NOTIFY_SOCKET", &socket)
            .env("WATCHDOG_USEC", "300000")
            .stdout(Stdio::null())
            .spawn();
        let program = Self {
            process: process.unwrap(),
            exe,
            systemd,
            health,
            socket,
        };
        assert_eq!(program.hear(), "READY=1");
        program
    }

    /// What it says when it does not start.
    pub fn refused(exe: &'static str, test: &str, config: &str, files: &[(&str, &str)]) -> String {
        let dir = prepare(test, &config.replace("HEALTH", "0"), files);
        let mut command = command(exe);
        let command = command.arg(dir.join("conf")).stdout(Stdio::null());
        let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut said = String::new();
        let mut errors = process.stderr.take().unwrap();
        errors.read_to_string(&mut said).unwrap();
        assert!(!process.wait().unwrap().success());
        said
    }

    fn hear(&self) -> String {
        let mut said = [0; 64];
        match self.systemd.recv(&mut said) {
            Ok(length) => String::from_utf8(said[..length].to_vec()).unwrap(),
            Err(error) if error.kind() == ErrorKind::WouldBlock => "nothing".to_owned(),
            Err(error) => panic!("{error}"),
        }
    }

    /// Asks as a person or a script would.
    fn says_yes(&self, what: &str) -> bool {
        let health = self.health.to_string();
        let status = command(self.exe).args(["health", &health, what]).status();
        status.unwrap().success()
    }

    fn page(&self) -> String {
        let mut stream = TcpStream::connect(self.health).unwrap();
        stream.write_all(b"GET /metrics HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, page) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
        page.to_owned()
    }

    /// Has these lines on its metrics page.
    #[allow(dead_code, reason = "not every program has it")]
    pub fn tells(&self, wanted: &[&str]) {
        let page = self.tells_until(|_| true);
        for line in wanted {
            assert!(page.lines().any(|other| other == *line), "{line}\n{page}");
        }
    }

    /// Spec 016, AC1: the metrics page is valid. Returns it once it is as wanted.
    pub fn tells_until(&self, so: impl Fn(&str) -> bool) -> String {
        let mut page = String::new();
        for _ in 0..200 {
            page = self.page();
            if page.contains("caudalis_info") && so(&page) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(so(&page), "{page}");
        let (mut families, mut lines) = (BTreeSet::new(), BTreeSet::new());
        let (mut family, mut histogram) = ("", false);
        for line in page.lines() {
            if let Some(kind) = line.strip_prefix("# TYPE ") {
                let kind = kind.split_once(' ').unwrap();
                assert_eq!(kind.0, family);
                assert_eq!(kind.1 == "counter", family.ends_with("_total"), "{line}");
                histogram = kind.1 == "histogram";
            } else if let Some(help) = line.strip_prefix("# HELP ") {
                family = help.split_once(' ').unwrap().0;
                assert!(families.insert(family), "twice: {line}");
            } else {
                let (name, value) = line.rsplit_once(' ').unwrap();
                assert!(value.parse::<f64>().is_ok(), "{line}");
                assert!(lines.insert(name), "twice: {line}");
                let name = name.split('{').next().unwrap();
                let part = name.strip_prefix(family);
                let part = part.unwrap_or_else(|| panic!("{line} under {family}"));
                assert!(part.is_empty() || histogram, "{line}");
            }
        }
        drop((families, lines));
        page
    }

    /// The watchdog is fed, and only as long as the program runs.
    #[allow(dead_code, reason = "a probe is always ready")]
    pub fn lives_but_is_not_ready(&self) {
        for _ in 0..10 {
            assert_eq!(self.hear(), "WATCHDOG=1");
            assert!(self.says_yes("healthz"));
            assert!(!self.says_yes("readyz"));
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}
