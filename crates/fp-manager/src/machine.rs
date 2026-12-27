use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use caudalis_host::{Clock, write_atomically};
use caudalis_proto::Uptime;
use caudalis_proto::manage::ServiceState;
use tracing::{debug, warn};

use crate::{Facts, Machine, State};

/// How long a program of the system may take, in seconds.
const PATIENCE: &str = "10";
/// How often to look for what seldom changes.
const SELDOM: Duration = Duration::from_secs(30);
/// The kernel counts the time of processors in hundredths of a second (proc(5), USER_HZ).
const TICK_MS: u64 = 10;
/// When the machine restarts after somebody has asked for it.
const RESTART_IN: Duration = Duration::from_secs(2);

/// A Linux machine on which systemd runs the services.
pub struct Linux {
    clock: Arc<dyn Clock>,
    state: PathBuf,
    /// The unit of each service.
    units: BTreeMap<String, String>,
    seldom_at: Uptime,
    addresses: Vec<(String, String)>,
    storage: Option<(u64, u64)>,
    /// Somebody wants this program itself to start again.
    ends: bool,
}

impl Linux {
    /// With the unit of each service, and a directory in which to keep which features are off.
    pub fn new(clock: Arc<dyn Clock>, state: PathBuf, units: BTreeMap<String, String>) -> Self {
        Self {
            clock,
            state,
            units,
            seldom_at: Uptime::default(),
            addresses: Vec::new(),
            storage: None,
            ends: false,
        }
    }

    /// Whether this program should end, so that systemd starts it again.
    pub fn ends(&self) -> bool {
        self.ends
    }

    fn unit(&self, service: &str) -> Result<&str, String> {
        let unit = self.units.get(service).map(String::as_str);
        unit.ok_or_else(|| format!("there is no unit for {service}"))
    }

    fn mark(&self, feature: &str, on: bool) -> PathBuf {
        self.state
            .join(format!("{feature}.{}", if on { "on" } else { "off" }))
    }

    fn services(&self, up: Option<Duration>) -> BTreeMap<String, State> {
        let mut arguments = vec![
            "show",
            "--property=ActiveState,StateChangeTimestampMonotonic,NRestarts,MemoryCurrent,CPUUsageNSec",
        ];
        arguments.extend(self.units.values().map(String::as_str));
        let told = run("systemctl", &arguments);
        let told = told.inspect_err(|error| warn!(error, "the services are not known"));
        let names = self.units.keys().cloned();
        let states = service_states(&told.unwrap_or_default(), up);
        names.zip(states).collect()
    }
}

/// Runs a program of the system and returns what it writes, or what is wrong.
fn run(program: &str, arguments: &[&str]) -> Result<String, String> {
    // One that hangs would stop this one too.
    let output = Command::new("timeout")
        .args([PATIENCE, program])
        .args(arguments)
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let said = said.lines().next().unwrap_or("it failed or took too long");
    Err(format!("{program}: {said}"))
}

/// What `systemctl show` says, one block for each unit.
fn service_states(text: &str, up: Option<Duration>) -> Vec<State> {
    let state = |block: &str| {
        let lines = block.lines().filter_map(|line| line.split_once('='));
        let of: BTreeMap<_, _> = lines.collect();
        // Without a value it says "[not set]", or the largest number there is.
        let number = |name| {
            let number: Option<u64> = of.get(name)?.parse().ok();
            number.filter(|number| *number != u64::MAX)
        };
        let changed = number("StateChangeTimestampMonotonic").filter(|at| *at > 0);
        let changed = changed.map(Duration::from_micros);
        let since = up.zip(changed).map(|(up, at)| up.saturating_sub(at));
        State {
            state: match of.get("ActiveState").copied() {
                Some("active" | "reloading") => ServiceState::Running,
                Some("inactive") => ServiceState::Stopped,
                Some("activating" | "deactivating") => ServiceState::Changing,
                Some("failed") => ServiceState::Failed,
                _ => ServiceState::Unspecified,
            },
            since_ms: since.map(|since| since.as_millis() as u64),
            restarts: number("NRestarts")
                .and_then(|n| n.try_into().ok())
                .unwrap_or_default(),
            memory_bytes: number("MemoryCurrent"),
            busy: number("CPUUsageNSec").map(Duration::from_nanos),
        }
    };
    let blocks = text.split("\n\n").filter(|block| !block.trim().is_empty());
    blocks.map(state).collect()
}

/// How many processors there are, and how busy they have been, from `/proc/stat`.
fn processors(text: &str) -> (u32, Option<(Duration, Duration)>) {
    let name = |line: &str| line.split_whitespace().next().unwrap_or("").to_owned();
    let one = |line: &&str| {
        name(line)
            .strip_prefix("cpu")
            .is_some_and(|n| !n.is_empty())
    };
    let count = text.lines().filter(one).count() as u32;
    let all = text.lines().find(|line| name(line) == "cpu");
    // user nice system idle iowait irq softirq steal. What follows is in the first two already.
    let times = all.map(|line| line.split_whitespace().skip(1).take(8));
    // The kernel counts in 64 bits. On four processors the idle time alone passes 32 bits after 124 days.
    let times: Option<Vec<u64>> = times.and_then(|times| times.map(|t| t.parse().ok()).collect());
    let ticks = |times: &[u64]| {
        let sum = times.iter().fold(0_u64, |sum, &n| sum.saturating_add(n));
        Duration::from_millis(sum.saturating_mul(TICK_MS))
    };
    let busy = times.filter(|times| times.len() == 8).map(|times| {
        let all = ticks(&times);
        (all.saturating_sub(ticks(&times[3..5])), all)
    });
    (count, busy)
}

/// Memory in all and available, from `/proc/meminfo`.
fn memory(text: &str) -> Option<(u64, u64)> {
    let of = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        let kib: u64 = line.trim().strip_suffix(" kB")?.trim().parse().ok()?;
        kib.checked_mul(1_024)
    };
    Some((of("MemTotal:")?, of("MemAvailable:")?))
}

/// Size and free space from `df`, which writes a heading first.
fn storage(text: &str) -> Option<(u64, u64)> {
    let mut words = text.lines().nth(1)?.split_whitespace();
    Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
}

/// The addresses from `ip -json address` that others could use.
fn addresses(text: &str) -> Vec<(String, String)> {
    let links: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let mut found = Vec::new();
    for link in links.as_array().into_iter().flatten() {
        let name = link["ifname"].as_str().unwrap_or("");
        for address in link["addr_info"].as_array().into_iter().flatten() {
            if let (Some(local), Some(length)) =
                (address["local"].as_str(), address["prefixlen"].as_u64())
                && address["scope"].as_str() == Some("global")
            {
                found.push((name.to_owned(), format!("{local}/{length}")));
            }
        }
    }
    found
}

fn read(path: impl AsRef<Path>) -> String {
    let text = fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    // What comes from the firmware ends in a zero.
    text.trim_matches(['\0', '\n', ' ']).to_owned()
}

fn model() -> String {
    match read("/proc/device-tree/model") {
        // Not an ARM machine.
        model if model.is_empty() => {
            let of = |name| read(Path::new("/sys/class/dmi/id").join(name));
            format!("{} {}", of("sys_vendor"), of("product_name"))
                .trim()
                .to_owned()
        }
        model => model,
    }
}

fn system() -> String {
    let release = read("/etc/os-release");
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="));
    name.unwrap_or("").trim_matches('"').to_owned()
}

fn temperature() -> Option<i32> {
    let zones = fs::read_dir("/sys/class/thermal").ok()?;
    let read = |zone: io::Result<fs::DirEntry>| {
        let milli: i32 = read(zone.ok()?.path().join("temp")).parse().ok()?;
        // A sensor that is not there says zero, or something absurd.
        Some(milli / 1_000).filter(|c| (1..=150).contains(c) || *c < 0 && *c > -60)
    };
    zones.filter_map(read).max()
}

impl Machine for Linux {
    fn look(&mut self) -> Facts {
        let now = self.clock.now().uptime;
        if now >= self.seldom_at {
            self.seldom_at = now + SELDOM;
            let told = |told: Result<String, String>| {
                told.inspect_err(|error| debug!(error, "not known"))
                    .unwrap_or_default()
            };
            self.addresses = addresses(&told(run("ip", &["-json", "address"])));
            let directory = self.state.to_string_lossy();
            let asked = ["--block-size=1", "--output=size,avail", &directory];
            self.storage = storage(&told(run("df", &asked)));
        }
        let up = read("/proc/uptime");
        let up: Option<f64> = up.split_whitespace().next().and_then(|s| s.parse().ok());
        let up = up.and_then(|s| Duration::try_from_secs_f64(s).ok());
        let (processors, busy) = processors(&read("/proc/stat"));
        Facts {
            model: model(),
            system: system(),
            kernel: read("/proc/sys/kernel/osrelease"),
            architecture: std::env::consts::ARCH.to_owned(),
            processors,
            busy,
            memory: memory(&read("/proc/meminfo")),
            storage: self.storage,
            temperature_c: temperature(),
            up_ms: up.map(|up| up.as_millis() as u64),
            addresses: self.addresses.clone(),
            services: self.services(up),
            simulated: false,
        }
    }

    fn restart(&mut self, service: &str) -> Result<(), String> {
        let unit = self.unit(service)?;
        if read("/proc/self/cgroup").contains(&format!("/{unit}")) {
            // systemd would stop it before the answer has left.
            self.ends = true;
            return Ok(());
        }
        run(
            "systemctl",
            &["--no-ask-password", "--no-block", "restart", unit],
        )
        .map(|_| ())
    }

    fn switch(&mut self, feature: &str, on: bool) -> Result<(), String> {
        let unit = self.unit(feature)?.to_owned();
        let wrong = |error: io::Error| format!("cannot save that: {error}");
        // The new mark first, so that there is never none. With both, it is off: that is what `switched`
        // says and what the unit asks (`ConditionPathExists=!NAME.off`).
        write_atomically(&self.mark(feature, on), b"").map_err(wrong)?;
        match fs::remove_file(self.mark(feature, !on)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(wrong(error)),
            _ => {}
        }
        // The old mark is gone only when the directory is on disk. Or a feature that was switched on,
        // and answered so, would be off again after the power fails.
        let saved = fs::File::open(&self.state).and_then(|directory| directory.sync_all());
        saved.map_err(wrong)?;
        let what = if on { "start" } else { "stop" };
        run(
            "systemctl",
            &["--no-ask-password", "--no-block", what, &unit],
        )
        .map(|_| ())
    }

    fn switched(&self, feature: &str) -> Option<bool> {
        let marked = |on| self.mark(feature, on).exists();
        match (marked(true), marked(false)) {
            (_, true) => Some(false),
            (true, false) => Some(true),
            (false, false) => None,
        }
    }

    fn restart_all(&mut self) -> Result<(), String> {
        let at = self.clock.now().wall + RESTART_IN;
        let at = (at.as_millis() * 1_000).to_string();
        let login = "org.freedesktop.login1";
        let (path, manager) = ("/org/freedesktop/login1", "org.freedesktop.login1.Manager");
        let schedule = ["ScheduleShutdown", "st", "reboot", &at];
        let mut arguments = vec!["--allow-interactive-authorization=no", "call"];
        arguments.extend([login, path, manager]);
        arguments.extend(schedule);
        run("busctl", &arguments).map(|_| ())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_kernel_says() {
        let stat = "cpu  100 0 50 800 50 0 0 0 7 0\ncpu0 1 2 3\ncpu1 1 2 3\nintr 5 cpu\n";
        let seconds = Duration::from_secs_f64;
        assert_eq!(processors(stat), (2, Some((seconds(1.5), seconds(10.0)))));
        assert_eq!(processors(""), (0, None));
        // After months without a restart the numbers no longer fit in 32 bits.
        let long = "cpu  3000000000 0 1000000000 5000000000 1000000000 0 0 0 0 0\ncpu0 1 2 3\n";
        let (count, busy) = processors(long);
        assert_eq!((count, busy), (1, Some((seconds(4e7), seconds(1e8)))));
        let info = "MemTotal:        2048 kB\nMemFree: 1 kB\nMemAvailable:     512 kB\n";
        assert_eq!(memory(info), Some((2_097_152, 524_288)));
        assert_eq!(memory("MemTotal: 1 kB"), None);
        let df = "  1B-blocks      Avail\n1000 400\n";
        assert_eq!(storage(df), Some((1_000, 400)));
    }

    #[test]
    fn only_addresses_that_others_can_use() {
        let ip = r#"[{"ifname":"lo","addr_info":[{"local":"127.0.0.1","prefixlen":8,"scope":"host"}]},
            {"ifname":"eth0","addr_info":[{"local":"10.1.2.3","prefixlen":24,"scope":"global"},
            {"local":"fe80::1","prefixlen":64,"scope":"link"}]},{"ifname":"wwan0"}]"#;
        let found = [("eth0".to_owned(), "10.1.2.3/24".to_owned())];
        assert_eq!(addresses(ip), found);
        assert!(addresses("no json").is_empty());
    }

    #[test]
    fn reads_what_systemd_says() {
        let text = "ActiveState=active\nStateChangeTimestampMonotonic=5000000\nNRestarts=3\n\
                    MemoryCurrent=4096\nCPUUsageNSec=2000000000\n\nActiveState=inactive\n\
                    StateChangeTimestampMonotonic=0\nNRestarts=0\nMemoryCurrent=[not set]\n\
                    CPUUsageNSec=18446744073709551615\n";
        let states = service_states(text, Some(Duration::from_secs(65)));
        let runs = State {
            state: ServiceState::Running,
            since_ms: Some(60_000),
            restarts: 3,
            memory_bytes: Some(4_096),
            busy: Some(Duration::from_secs(2)),
        };
        let stopped = State {
            state: ServiceState::Stopped,
            ..State::default()
        };
        assert_eq!(states, [runs, stopped]);
    }
}
