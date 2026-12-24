use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tracing::{info, warn};

use crate::{Clock, Metrics};

/// How long a loop may stand still before the program counts as hanging.
pub const HANGS_AFTER: Duration = Duration::from_secs(5);
/// How long to wait for an answer.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long somebody may take to ask. Others wait meanwhile, and must still get an answer.
const ASK_WITHIN: Duration = Duration::from_millis(500);
/// The longest question. Nobody needs more.
const LONGEST: usize = 4_096;

type Text = dyn Fn() -> String + Send + Sync;

/// What a program says of itself. Its loop writes, others read.
#[derive(Clone)]
pub struct Health {
    clock: Arc<dyn Clock>,
    state: Arc<State>,
    pages: Vec<(&'static str, Arc<Text>)>,
}

#[derive(Default)]
struct State {
    turned_at: AtomicU64,
    ready: AtomicBool,
    metrics: Mutex<Metrics>,
}

impl Health {
    /// Of a program that is starting. It has [`HANGS_AFTER`] until its loop must turn.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let health = Self {
            clock,
            state: Arc::default(),
            pages: Vec::new(),
        };
        health.turned(false);
        health
    }

    /// Something else to read beside `/healthz`, for instance at `/availability`. `text` must
    /// not wait for anything: whoever asks whether the program is well waits meanwhile.
    pub fn with_page(
        mut self,
        path: &'static str,
        text: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        self.pages.push((path, Arc::new(text)));
        self
    }

    /// The loop has turned. `ready` says whether the program can do its work.
    pub fn turned(&self, ready: bool) {
        let now = self.clock.now().uptime.as_millis();
        self.state.turned_at.store(now, Ordering::Relaxed);
        self.state.ready.store(ready, Ordering::Relaxed);
    }

    /// The numbers that the program tells at `/metrics` from now on.
    pub fn publish(&self, metrics: Metrics) {
        let published = self.state.metrics.lock();
        *published.unwrap_or_else(PoisonError::into_inner) = metrics;
    }

    /// Those numbers, and what is true at this moment.
    fn metrics(&self) -> String {
        let mut now = Metrics::default();
        let healthy = "Whether the loop of the program turns. If not, the other numbers are old.";
        let mut numbers = now.gauge("caudalis_healthy", healthy);
        numbers.yes(&[], self.healthy());
        let mut numbers = now.gauge("caudalis_ready", "Whether it can do its work.");
        numbers.yes(&[], self.ready());
        let published = self.state.metrics.lock();
        let published = published.unwrap_or_else(PoisonError::into_inner);
        now.as_str().to_owned() + published.as_str()
    }

    /// Whether the loop turns.
    pub fn healthy(&self) -> bool {
        let turned_at = self.state.turned_at.load(Ordering::Relaxed);
        let now = self.clock.now().uptime.as_millis();
        u128::from(now.saturating_sub(turned_at)) < HANGS_AFTER.as_millis()
    }

    /// Whether the program can do its work.
    pub fn ready(&self) -> bool {
        self.healthy() && self.state.ready.load(Ordering::Relaxed)
    }

    /// Answers `GET /healthz`, `/readyz`, `/metrics` and the other pages for as long as the program
    /// runs, on a thread of its own, so that it can answer when everything else hangs. Returns the
    /// address.
    pub fn serve(&self, listen: SocketAddr) -> io::Result<SocketAddr> {
        let listener = TcpListener::bind(listen)?;
        let address = listener.local_addr()?;
        let health = self.clone();
        let thread = std::thread::Builder::new().name("health".to_owned());
        thread.spawn(move || {
            for stream in listener.incoming() {
                // Somebody who hung up, or is slow. The next one may do better.
                let _ = stream.and_then(|stream| health.answer(stream));
            }
        })?;
        info!(%address, "health endpoints started");
        Ok(address)
    }

    /// One request, one answer.
    fn answer(&self, mut stream: TcpStream) -> io::Result<()> {
        stream.set_write_timeout(Some(ASK_WITHIN))?;
        let began = self.clock.now().uptime;
        let mut asked = Vec::new();
        let mut part = [0; 512];
        while !asked.windows(4).any(|end| end == b"\r\n\r\n") {
            // For the whole question, not for each part of it. A timeout of zero is an error.
            let left = ASK_WITHIN.saturating_sub(self.clock.now().uptime.since(began));
            stream.set_read_timeout(Some(left))?;
            let read = stream.read(&mut part)?;
            if read == 0 || asked.len() + read > LONGEST {
                return Ok(());
            }
            asked.extend(part.iter().take(read));
        }
        let (status, body) = match asked_for(&asked) {
            Some("/healthz") => yes_or_no(self.healthy()),
            Some("/readyz") => yes_or_no(self.ready()),
            Some("/metrics") => ("200 OK", self.metrics()),
            path => match self.pages.iter().find(|(page, _)| Some(*page) == path) {
                Some((_, text)) => ("200 OK", text()),
                None => {
                    let pages = self.pages.iter().map(|(page, _)| format!(" {page}"));
                    let pages: String = pages.collect();
                    (
                        "404 Not Found",
                        format!("there is /healthz /readyz /metrics{pages}\n"),
                    )
                }
            },
        };
        let length = body.len();
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/plain; version=0.0.4; charset=utf-8\r\n\
             content-length: {length}\r\nconnection: close\r\n\r\n{body}"
        );
        stream.write_all(answer.as_bytes())
    }

    /// Tells systemd that the program has started, and then again and again that its loop
    /// turns, if systemd wants to know. Runs for as long as the program.
    pub fn watchdog(&self) -> io::Result<()> {
        let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
            return Ok(());
        };
        let every = std::env::var("WATCHDOG_USEC").ok();
        let every = every.and_then(|micros| micros.parse().ok());
        self.notify(socket, every.map(Duration::from_micros))
    }

    fn notify(&self, socket: std::ffi::OsString, watchdog: Option<Duration>) -> io::Result<()> {
        let sender = UnixDatagram::unbound()?;
        let address = notify_address(&socket)?;
        sender.send_to_addr(b"READY=1", &address)?;
        let Some(watchdog) = watchdog else {
            return Ok(());
        };
        let health = self.clone();
        let thread = std::thread::Builder::new().name("watchdog".to_owned());
        thread.spawn(move || {
            loop {
                if health.healthy() {
                    if let Err(error) = sender.send_to_addr(b"WATCHDOG=1", &address) {
                        warn!(%error, "systemd not told");
                    }
                } else {
                    warn!("the loop stands still");
                }
                std::thread::sleep(watchdog / 3);
            }
        })?;
        Ok(())
    }
}

/// systemd gives a path, or a name that starts with `@` and exists only in memory.
fn notify_address(name: &std::ffi::OsStr) -> io::Result<std::os::unix::net::SocketAddr> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::ffi::OsStrExt;
    match name.as_bytes().split_first() {
        Some((b'@', name)) => std::os::unix::net::SocketAddr::from_abstract_name(name),
        _ => std::os::unix::net::SocketAddr::from_pathname(name),
    }
}

/// The path of a request that only reads.
fn asked_for(request: &[u8]) -> Option<&str> {
    let line = request.split(|byte| *byte == b'\r').next()?;
    let path = str::from_utf8(line).ok()?.strip_prefix("GET ")?;
    let (path, version) = path.split_once(' ')?;
    matches!(version, "HTTP/1.0" | "HTTP/1.1").then_some(path)
}

fn yes_or_no(yes: bool) -> (&'static str, String) {
    let (status, body) = if yes {
        ("200 OK", "ok\n")
    } else {
        ("503 Service Unavailable", "no\n")
    };
    (status, body.to_owned())
}

/// Asks a program for `healthz` or `readyz`. True if it said yes.
pub fn probe(address: SocketAddr, what: &str) -> io::Result<bool> {
    let mut stream = TcpStream::connect_timeout(&address, PATIENCE)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    write!(stream, "GET /{what} HTTP/1.1\r\nhost: {address}\r\n\r\n")?;
    let mut answer = Vec::new();
    stream.take(LONGEST as u64).read_to_end(&mut answer)?;
    Ok(answer.starts_with(b"HTTP/1.1 200 "))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::{Now, Uptime};

    use super::*;

    #[derive(Default)]
    struct Hand(AtomicU64);

    impl Clock for Hand {
        fn now(&self) -> Now {
            Now {
                uptime: Uptime::from_millis(self.0.load(Ordering::Relaxed)),
                ..Now::default()
            }
        }
    }

    fn health() -> (Arc<Hand>, Health) {
        let clock = Arc::new(Hand::default());
        (clock.clone(), Health::new(clock))
    }

    /// AC2.
    #[test]
    fn the_endpoints_tell_the_truth() {
        let (clock, health) = health();
        let address = health.serve(([127, 0, 0, 1], 0).into()).unwrap();
        let ask = |what| probe(address, what).unwrap();
        // Starting.
        assert!(ask("healthz") && !ask("readyz"));
        health.turned(true);
        assert!(ask("healthz") && ask("readyz"));
        clock.0.store(4_999, Ordering::Relaxed);
        assert!(ask("readyz"));
        clock.0.store(5_000, Ordering::Relaxed);
        assert!(!ask("healthz") && !ask("readyz"));
        health.turned(false);
        assert!(ask("healthz") && !ask("readyz"));
        assert!(!ask("other"));
        let mut endless = TcpStream::connect(address).unwrap();
        let _ = endless.write_all(&[b'x'; 2 * LONGEST]);
        assert!(ask("healthz"));
    }

    #[test]
    fn a_program_can_have_more_to_read() {
        let (_, health) = health();
        let text = "\u{e9} is long\n".repeat(10_000);
        let page = text.clone();
        let health = health.with_page("/more", move || page.clone());
        let address = health.serve(([127, 0, 0, 1], 0).into()).unwrap();
        let ask = |request: &str| {
            let mut stream = TcpStream::connect(address).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let answer = ask("GET /more HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"));
        assert_eq!(answer.split_once("\r\n\r\n").unwrap().1, text);
        for wrong in ["GET /less HTTP/1.1", "POST /more HTTP/1.1", "GET /more"] {
            let answer = ask(&format!("{wrong}\r\n\r\n"));
            assert!(answer.starts_with("HTTP/1.1 404 "), "{wrong}");
            assert!(answer.ends_with("there is /healthz /readyz /metrics /more\n"));
        }
    }

    /// Spec 016, AC1.
    #[test]
    fn a_page_that_is_old_says_so() {
        let (clock, health) = health();
        let mut metrics = Metrics::default();
        metrics.gauge("caudalis_x", "X.").add(&[], 7);
        health.publish(metrics);
        health.turned(true);
        let has = |line: &str| health.metrics().lines().any(|other| other == line);
        assert!(has("caudalis_healthy 1") && has("caudalis_ready 1") && has("caudalis_x 7"));
        clock.0.store(5_000, Ordering::Relaxed);
        assert!(has("caudalis_healthy 0") && has("caudalis_ready 0") && has("caudalis_x 7"));
    }

    /// Somebody who says nothing, or too little at a time, does not keep others from an answer.
    #[test]
    fn slow_people_do_not_hold_up_others() {
        let clock = Arc::new(crate::SystemClock::new().unwrap());
        let address = Health::new(clock).serve(([127, 0, 0, 1], 0).into());
        let address = address.unwrap();
        let _quiet = TcpStream::connect(address).unwrap();
        assert!(probe(address, "healthz").unwrap());
        let mut slow = TcpStream::connect(address).unwrap();
        slow.write_all(b"GET").unwrap();
        std::thread::spawn(move || {
            while slow.write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        for _ in 0..3 {
            assert!(probe(address, "healthz").unwrap());
        }
    }

    /// AC3.
    #[test]
    fn the_watchdog_is_fed_while_the_loop_turns() {
        let (clock, health) = health();
        let path = std::env::temp_dir().join(format!("caudalis-notify-{:x}", crate::random()));
        let systemd = UnixDatagram::bind(&path).unwrap();
        systemd
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let hear = || {
            let mut said = [0; 32];
            let length = systemd.recv(&mut said).ok()?;
            Some(String::from_utf8(said[..length].to_vec()).unwrap())
        };
        let watchdog = Duration::from_millis(60);
        health.notify(path.clone().into(), Some(watchdog)).unwrap();
        assert_eq!(hear().as_deref(), Some("READY=1"));
        for _ in 0..3 {
            assert_eq!(hear().as_deref(), Some("WATCHDOG=1"));
        }
        clock.0.store(5_000, Ordering::Relaxed);
        // One may have been on its way.
        let _ = hear();
        assert_eq!(hear(), None);
        health.turned(true);
        assert_eq!(hear().as_deref(), Some("WATCHDOG=1"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_socket_without_a_file_is_an_address() {
        let address = notify_address("@caudalis/test".as_ref()).unwrap();
        assert!(address.as_pathname().is_none());
        assert!(
            notify_address("/run/systemd/notify".as_ref())
                .unwrap()
                .as_pathname()
                .is_some()
        );
    }
}
