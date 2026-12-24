use std::time::Duration;

use caudalis_proto::{Now, Timestamp, Uptime};

/// One node's clock, as it differs from simulated true time.
#[derive(Clone, Copy, Debug, Default)]
pub struct NodeClock {
    /// Constant error in milliseconds. Positive means fast.
    pub offset_ms: i64,
    /// Rate error in parts per million. Positive means it runs fast.
    pub drift_ppm: i64,
}

impl NodeClock {
    /// What this clock reads at a true time, for a run that began at `start`.
    pub fn read(&self, start: Timestamp, truth: Timestamp) -> Timestamp {
        let elapsed = i128::from(truth.as_millis()) - i128::from(start.as_millis());
        let error = i128::from(self.offset_ms) + elapsed * i128::from(self.drift_ppm) / 1_000_000;
        let local = i128::from(truth.as_millis()) + error;
        Timestamp::from_millis(u64::try_from(local).unwrap_or(0))
    }

    /// What this machine's uptime clock reads. It has the same rate error, but nobody can
    /// set it, so the offset plays no part. It counts from well before the run began.
    pub fn uptime(&self, start: Timestamp, truth: Timestamp) -> Uptime {
        let elapsed = i128::from(truth.as_millis()) - i128::from(start.as_millis());
        let local = elapsed + elapsed * i128::from(self.drift_ppm) / 1_000_000;
        Uptime::from_millis(u64::try_from(local).unwrap_or(0)) + UP_BEFORE_START
    }

    /// Both clocks.
    pub fn now(&self, start: Timestamp, truth: Timestamp) -> Now {
        Now {
            wall: self.read(start, truth),
            uptime: self.uptime(start, truth),
        }
    }

    /// The true time at which the uptime clock will read `local`, to within a few
    /// milliseconds, never too early.
    pub fn truth(&self, start: Timestamp, local: Uptime) -> Timestamp {
        let elapsed = local.since(Uptime::default() + UP_BEFORE_START).as_millis();
        let rate = u128::try_from(1_000_000 + self.drift_ppm).unwrap_or(1);
        let truth = elapsed * 1_000_000 / rate + 1;
        start + Duration::from_millis(u64::try_from(truth).unwrap_or(u64::MAX))
    }
}

/// How long every machine had been up when the run began.
const UP_BEFORE_START: Duration = Duration::from_secs(5_000);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_and_drift_add_up() {
        let clock = NodeClock {
            offset_ms: -50,
            drift_ppm: 1_000,
        };
        let start = Timestamp::from_millis(1_000_000);
        assert_eq!(clock.read(start, start).as_millis(), 999_950);
        assert_eq!(
            clock
                .read(start, Timestamp::from_millis(1_010_000))
                .as_millis(),
            1_009_960
        );
    }

    #[test]
    fn truth_undoes_uptime() {
        let start = Timestamp::from_millis(1_000_000);
        for (offset_ms, drift_ppm) in [(0, 0), (-50, 1_000), (400, -900)] {
            let clock = NodeClock {
                offset_ms,
                drift_ppm,
            };
            for ms in [1_000_000, 1_034_567, 1_120_000] {
                let truth = Timestamp::from_millis(ms);
                let back = clock.truth(start, clock.uptime(start, truth));
                assert!(back >= truth && back.since(truth) <= Duration::from_millis(3));
            }
        }
    }
}
