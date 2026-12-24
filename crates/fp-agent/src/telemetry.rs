use std::collections::BTreeSet;

use caudalis_proto::field::{Measurement, Telemetry};
use caudalis_proto::{DeviceId, FieldProcessorId, Timestamp, round_of};

use crate::Detectors;

/// The detector stations of one cabinet. Turns what they count into one measurement per
/// station and round (spec 006, A3).
#[derive(Debug)]
pub struct Stations<D> {
    field: FieldProcessorId,
    stations: BTreeSet<DeviceId>,
    detectors: D,
    /// The present round.
    round: Option<u64>,
    /// It has been counted from its beginning.
    whole: bool,
}

impl<D: Detectors> Stations<D> {
    /// Starts counting at the next round. The present one has begun already.
    pub fn new(field: FieldProcessorId, stations: BTreeSet<DeviceId>, detectors: D) -> Self {
        Self {
            field,
            stations,
            detectors,
            round: None,
            whole: false,
        }
    }

    /// The measurements of the round that has just ended, if one has. A station that does
    /// not answer is left out.
    pub fn take(&mut self, now: Timestamp) -> Option<Telemetry> {
        let present = round_of(now);
        if self.round == Some(present) {
            return None;
        }
        // If the clock was set, nobody can say which round this was, nor when the present one
        // began.
        let ended = self.round.replace(present);
        let ended = ended.filter(|ended| ended.checked_add(1) == Some(present));
        let whole = std::mem::replace(&mut self.whole, ended.is_some());
        let mut measurements = Vec::new();
        for station in &self.stations {
            // Read in any case, so that the next reading starts here.
            let reading = self.detectors.read(station);
            if let Some((round, reading)) = ended.filter(|_| whole).zip(reading) {
                measurements.push(Measurement {
                    station_id: station.as_str().to_owned(),
                    round,
                    vehicles: reading.vehicles,
                    speed_kmh: reading.speed_kmh,
                    occupancy_permille: reading.occupancy_permille,
                });
            }
        }
        (!measurements.is_empty()).then(|| Telemetry {
            field_processor_id: self.field.as_str().to_owned(),
            measurements,
            ..Telemetry::default()
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use super::*;
    use crate::Reading;

    #[derive(Clone, Default)]
    struct Counters(Rc<RefCell<BTreeMap<DeviceId, u32>>>);

    impl Detectors for Counters {
        fn read(&mut self, station: &DeviceId) -> Option<Reading> {
            let vehicles = std::mem::take(self.0.borrow_mut().get_mut(station)?);
            Some(Reading {
                vehicles,
                ..Reading::default()
            })
        }
    }

    #[test]
    fn measures_whole_rounds_only() {
        let counters = Counters::default();
        let count = |n| {
            counters.0.borrow_mut().insert("d1".into(), n);
        };
        let ids = ["d1".into(), "broken".into()];
        let mut stations = Stations::new("fp1".into(), ids.into(), counters.clone());
        let mut take = |ms| {
            let telemetry = stations.take(Timestamp::from_millis(ms));
            let all = telemetry.into_iter().flat_map(|t| t.measurements);
            let all = all.map(|m| (m.station_id, m.round, m.vehicles));
            all.collect::<Vec<_>>()
        };
        count(3);
        assert_eq!(take(14_000), []);
        // It started in the middle of round 1.
        count(4);
        assert_eq!(take(20_000), []);
        count(5);
        assert_eq!(take(29_999), []);
        assert_eq!(take(30_000), [("d1".into(), 2, 5)]);
        assert_eq!(take(30_020), []);
        assert_eq!(take(40_000), [("d1".into(), 3, 0)]);
        // The clock is set, forward and then back.
        count(6);
        assert_eq!(take(100_000), []);
        count(7);
        assert_eq!(take(50_000), []);
        count(8);
        assert_eq!(take(60_000), []);
        count(9);
        assert_eq!(take(70_000), [("d1".into(), 6, 9)]);
    }
}
