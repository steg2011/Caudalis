use caudalis_proto::Timestamp;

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

    /// The true time at which this clock will read `local`, to within a few milliseconds,
    /// never too early.
    pub fn truth(&self, start: Timestamp, local: Timestamp) -> Timestamp {
        let elapsed = i128::from(local.as_millis())
            - i128::from(start.as_millis())
            - i128::from(self.offset_ms);
        let rate = 1_000_000 + i128::from(self.drift_ppm);
        let truth = i128::from(start.as_millis()) + elapsed * 1_000_000 / rate + 1;
        Timestamp::from_millis(u64::try_from(truth).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
    fn truth_undoes_read() {
        let start = Timestamp::from_millis(1_000_000);
        for (offset_ms, drift_ppm) in [(0, 0), (-50, 1_000), (400, -900)] {
            let clock = NodeClock {
                offset_ms,
                drift_ppm,
            };
            for ms in [1_000_000, 1_034_567, 1_120_000] {
                let truth = Timestamp::from_millis(ms);
                let back = clock.truth(start, clock.read(start, truth));
                assert!(back >= truth && back.since(truth) <= Duration::from_millis(3));
            }
        }
    }
}
