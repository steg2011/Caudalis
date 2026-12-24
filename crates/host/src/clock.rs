use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::time::{SystemTime, UNIX_EPOCH};

use caudalis_proto::{Now, Timestamp, Uptime};
use tracing::error;

/// Where a program reads the time. Nothing else may.
pub trait Clock: Send + Sync {
    /// Both clocks of this machine.
    fn now(&self) -> Now;
}

/// The clocks of the machine.
#[derive(Debug)]
pub struct SystemClock {
    uptime: File,
}

impl SystemClock {
    /// Opens the uptime clock (spec 005, A3).
    pub fn new() -> io::Result<Self> {
        let clock = Self {
            uptime: File::open("/proc/uptime")?,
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
        let uptime = self.uptime().unwrap_or_else(|error| {
            // A clock that stood still would keep the lease for ever. At the end of time
            // every deadline has passed.
            error!(%error, "cannot read the uptime clock");
            Uptime::from_millis(u64::MAX)
        });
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
