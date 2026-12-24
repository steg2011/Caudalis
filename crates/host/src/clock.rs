use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use caudalis_proto::{Now, Timestamp, Uptime};
use tracing::error;

/// Where a program reads the time. Nothing else may.
pub trait Clock: Send + Sync {
    /// Both clocks of this machine. Once the uptime clock has failed it stands at
    /// [`END_OF_TIME`] for good.
    fn now(&self) -> Now;
}

/// What a clock shows that cannot be read. Every deadline has passed by then. A program that
/// sees it must stop: what it has worked out from such a time is worthless.
pub const END_OF_TIME: Uptime = Uptime::from_millis(u64::MAX);

/// The clocks of the machine.
#[derive(Debug)]
pub struct SystemClock {
    uptime: File,
    failed: AtomicBool,
}

impl SystemClock {
    /// Opens the uptime clock (spec 005, A3).
    pub fn new() -> io::Result<Self> {
        let clock = Self {
            uptime: File::open("/proc/uptime")?,
            failed: AtomicBool::new(false),
        };
        clock.uptime()?;
        Ok(clock)
    }

    /// Time since the machine started, suspended time included.
    fn uptime(&self) -> io::Result<Uptime> {
        let mut buffer = [0; 64];
        let length = self.uptime.read_at(&mut buffer, 0)?;
        let text = buffer.get(..length).unwrap_or_default();
        parse(text).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
    }
}

impl Clock for SystemClock {
    #[allow(clippy::disallowed_methods)] // This is the one place that reads the wall clock.
    fn now(&self) -> Now {
        let wall = SystemTime::now().duration_since(UNIX_EPOCH);
        let wall = wall.map_or(0, |since| since.as_millis() as u64);
        // If it worked again after a failure, every time taken in between would lie in the
        // future, and a lease renewed then would never end.
        let uptime = if self.failed.load(Ordering::Relaxed) {
            END_OF_TIME
        } else {
            self.uptime().unwrap_or_else(|error| {
                error!(%error, "cannot read the uptime clock");
                self.failed.store(true, Ordering::Relaxed);
                END_OF_TIME
            })
        };
        Now {
            wall: Timestamp::from_millis(wall),
            uptime,
        }
    }
}

/// Reads "12345.67 ...", in seconds.
fn parse(text: &[u8]) -> Option<Uptime> {
    let text = std::str::from_utf8(text).ok()?;
    let (seconds, hundredths) = text.split_whitespace().next()?.split_once('.')?;
    let hundredths = (hundredths.len() == 2).then(|| hundredths.parse::<u64>())?;
    let millis = seconds.parse::<u64>().ok()?.checked_mul(1_000)?;
    Some(Uptime::from_millis(millis + hundredths.ok()? * 10))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn reads_the_format_of_the_kernel() {
        let uptime = parse(b"350735.47 234388.90\n");
        assert_eq!(uptime, Some(Uptime::from_millis(350_735_470)));
        for bad in [&b""[..], b"12", b"12.3 4", b"x.00", b"1.xx"] {
            assert_eq!(parse(bad), None);
        }
    }

    #[test]
    fn inv_02_a_clock_that_failed_once_never_goes_back() {
        let name = format!("caudalis-clock-{}", crate::random());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, "12.00 1.00").unwrap();
        let clock = SystemClock {
            uptime: File::open(&path).unwrap(),
            failed: AtomicBool::new(false),
        };
        assert_eq!(clock.now().uptime, Uptime::from_millis(12_000));
        std::fs::write(&path, "").unwrap();
        assert_eq!(clock.now().uptime, END_OF_TIME);
        std::fs::write(&path, "13.00 1.00").unwrap();
        assert_eq!(clock.now().uptime, END_OF_TIME);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn both_clocks_run_at_the_same_rate() {
        let clock = SystemClock::new().unwrap();
        let start = clock.now();
        std::thread::sleep(Duration::from_millis(200));
        let end = clock.now();
        let wall = end.wall.since(start.wall).as_millis();
        let uptime = end.uptime.since(start.uptime).as_millis();
        assert!(
            wall >= 200 && wall.abs_diff(uptime) <= 20,
            "{wall} {uptime}"
        );
    }
}
