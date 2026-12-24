use std::collections::BTreeMap;

use caudalis_control::{RoadModel, SpeedRules, speed_step};
use caudalis_proto::control::{SpeedLimit, SpeedState, SpeedStep};
use caudalis_proto::field::{Measurement, Telemetry};
use caudalis_proto::{CorridorId, DeviceId, ROUND_MS, Timestamp, round_of};
use tracing::{error, info, warn};

/// How long after its end a round is closed, in milliseconds (spec 006, A4).
const GRACE_MS: u64 = 3_000;

/// How a node's answers compare with those of the active node (ADR 0011).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowCounts {
    /// Steps repeated and compared.
    pub compared: u64,
    /// Those that gave another result.
    pub mismatched: u64,
    /// Steps that could not be compared, as the two nodes know different roads.
    pub skipped: u64,
    /// Measurements that came too late, or from the future.
    pub untimely: u64,
}

impl ShadowCounts {
    /// Whether this node's release may take control: it has compared that many steps, and
    /// never got another result since it started. There is no way around it.
    pub fn may_take_over(&self, steps: u64) -> bool {
        self.mismatched == 0 && self.compared >= steps
    }
}

/// The control algorithms as this node runs them, and the comparison with other nodes.
/// Nothing here reaches the road (spec 006, A1).
#[derive(Clone, Debug)]
pub(crate) struct Shadow {
    rules: SpeedRules,
    /// Measurements of rounds that are not closed.
    open: BTreeMap<u64, BTreeMap<DeviceId, Measurement>>,
    /// The last round that was closed.
    closed: Option<u64>,
    /// The last step of each corridor.
    steps: BTreeMap<CorridorId, SpeedStep>,
    counts: ShadowCounts,
    /// The last comparison failed.
    differs: bool,
}

impl Shadow {
    pub fn new(rules: SpeedRules) -> Self {
        Self {
            rules,
            open: BTreeMap::new(),
            closed: None,
            steps: BTreeMap::new(),
            counts: ShadowCounts::default(),
            differs: false,
        }
    }

    pub fn counts(&self) -> ShadowCounts {
        self.counts
    }

    pub fn limits(&self, corridor: &CorridorId) -> &[SpeedLimit] {
        self.steps
            .get(corridor)
            .map(|step| step.limits.as_slice())
            .unwrap_or_default()
    }

    /// The last round that is due to be closed.
    fn due(now: Timestamp) -> Option<u64> {
        let ended = now.as_millis().checked_sub(ROUND_MS + GRACE_MS)?;
        Some(round_of(Timestamp::from_millis(ended)))
    }

    /// Keeps the first measurement of each station and round.
    pub fn on_telemetry(&mut self, now: Timestamp, road: &RoadModel, telemetry: &Telemetry) {
        let known = |id: &str| road.corridors.values().any(|c| c.stations.contains_key(id));
        for measured in &telemetry.measurements {
            if !known(&measured.station_id) {
                warn!(device = measured.station_id, "unknown detector station");
                continue;
            }
            let round = measured.round;
            let closed = Self::due(now).max(self.closed);
            // The field processor's clock may be a little ahead.
            if closed.is_some_and(|closed| round <= closed) || round > round_of(now) {
                self.counts.untimely += 1;
                continue;
            }
            let station = DeviceId::new(&measured.station_id);
            let stations = self.open.entry(round).or_default();
            stations.entry(station).or_insert_with(|| measured.clone());
        }
    }

    /// Closes the rounds that are due. Returns the steps taken.
    pub fn on_tick(&mut self, now: Timestamp, road: &RoadModel) -> Vec<SpeedStep> {
        let Some(due) = Self::due(now) else {
            return Vec::new();
        };
        match self.closed {
            Some(closed) if closed == due => return Vec::new(),
            Some(closed) if closed > due => {
                // The clock was set back. The rounds since are not known by any number that
                // would come again, so start over.
                warn!(closed, due, "clock set back, measurements dropped");
                self.open.clear();
                self.steps.clear();
                self.closed = Some(due);
                return Vec::new();
            }
            _ => {}
        }
        self.closed = Some(due);
        let later = self.open.split_off(&due.saturating_add(1));
        let mut rounds = std::mem::replace(&mut self.open, later);
        // Others had nothing in them, which the algorithm works out by itself.
        rounds.entry(due).or_default();
        let mut taken = Vec::new();
        for (round, measured) in rounds {
            for (id, corridor) in &road.corridors {
                let here = measured.iter();
                let here = here.filter(|(id, _)| corridor.stations.contains_key(*id));
                let measurements: Vec<_> = here.map(|(_, m)| m.clone()).collect();
                let before = self.steps.get(id).and_then(|step| step.after.clone());
                let before = before.unwrap_or_default();
                let (after, limits) =
                    speed_step(&self.rules, corridor, &before, round, &measurements);
                let step = SpeedStep {
                    corridor: id.as_str().to_owned(),
                    road_version: road.version,
                    round,
                    before: Some(before),
                    measurements,
                    after: Some(after),
                    limits,
                };
                if self.steps.get(id).is_none_or(|s| s.limits != step.limits) {
                    info!(corridor = %id, round, limits = ?step.limits, "speed limits in shadow");
                }
                self.steps.insert(id.clone(), step.clone());
                taken.push(step);
            }
        }
        self.steps.retain(|id, _| road.corridors.contains_key(id));
        taken
    }

    /// Repeats a step of another node. Returns true if it gives another result here, and the
    /// comparison before did not.
    pub fn compare(&mut self, road: &RoadModel, step: &SpeedStep) -> bool {
        let corridor = road.corridors.get(step.corridor.as_str());
        let Some(corridor) = corridor.filter(|_| road.version == step.road_version) else {
            self.counts.skipped += 1;
            return false;
        };
        let unknown = SpeedState::default();
        let before = step.before.as_ref().unwrap_or(&unknown);
        let (after, limits) = speed_step(
            &self.rules,
            corridor,
            before,
            step.round,
            &step.measurements,
        );
        self.counts.compared += 1;
        let differs = step.after.as_ref() != Some(&after) || step.limits != limits;
        if differs {
            self.counts.mismatched += 1;
            error!(
                corridor = step.corridor,
                round = step.round,
                theirs = ?(&step.after, &step.limits),
                ours = ?(&after, &limits),
                "shadow mismatch"
            );
        }
        let news = differs && !self.differs;
        self.differs = differs;
        news
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_control::fixture;

    use super::*;

    const ROUND: u64 = 1_000;

    fn at(round: u64, ms: u64) -> Timestamp {
        Timestamp::from_millis(round * ROUND_MS + ms)
    }

    fn telemetry(station: &str, round: u64, speed_kmh: u32) -> Telemetry {
        let measurement = Measurement {
            station_id: station.into(),
            round,
            vehicles: 30,
            speed_kmh,
            occupancy_permille: 100,
        };
        Telemetry {
            field_processor_id: "fp1".into(),
            measurements: vec![measurement],
        }
    }

    fn started() -> Shadow {
        let mut shadow = Shadow::new(SpeedRules::default());
        shadow.on_tick(at(ROUND, 5_000), &fixture::road());
        shadow
    }

    #[test]
    fn a_round_closes_three_seconds_after_its_end() {
        let road = fixture::road();
        let mut shadow = started();
        let next = ROUND + 1;
        shadow.on_telemetry(at(next, 2_900), &road, &telemetry("d5", ROUND, 30));
        // The same again, garbled: the first counts.
        shadow.on_telemetry(at(next, 2_950), &road, &telemetry("d5", ROUND, 90));
        assert_eq!(shadow.on_tick(at(next, 2_999), &road), []);
        let steps = shadow.on_tick(at(next, 3_000), &road);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].round, ROUND);
        assert_eq!(steps[0].measurements[0].speed_kmh, 30);
        assert_eq!(shadow.on_tick(at(next, 3_020), &road), []);
        // Late, from the future, and of a station that does not exist.
        shadow.on_telemetry(at(next, 3_020), &road, &telemetry("d5", ROUND, 30));
        shadow.on_telemetry(at(next, 3_020), &road, &telemetry("d5", next + 1, 30));
        assert_eq!(shadow.counts().untimely, 2);
        shadow.on_telemetry(at(next, 3_020), &road, &telemetry("d99", next, 30));
        assert!(shadow.open.is_empty());
    }

    #[test]
    fn a_long_gap_and_a_clock_set_back_do_not_stop_it() {
        let road = fixture::road();
        let north = CorridorId::new(fixture::CORRIDOR);
        let mut shadow = started();
        let queue = |shadow: &mut Shadow, from: u64| {
            for round in from..from + 2 {
                let now = at(round + 1, 0);
                shadow.on_telemetry(now, &road, &telemetry("d5", round, 30));
                shadow.on_tick(now + std::time::Duration::from_secs(4), &road);
            }
            !shadow.limits(&north).is_empty()
        };
        assert!(queue(&mut shadow, ROUND));
        let steps = shadow.on_tick(at(ROUND + 100_000, 4_000), &fixture::road());
        assert_eq!((steps.len(), steps[0].limits.len()), (1, 0));
        shadow.on_tick(at(ROUND - 10, 4_000), &fixture::road());
        assert!(queue(&mut shadow, ROUND - 10));
    }

    /// ADR 0011: the gate closes at the first mismatch and stays closed.
    #[test]
    fn inv_30_another_result_closes_the_gate_for_good() {
        let road = fixture::road();
        let mut active = started();
        let mut steps = Vec::new();
        for round in ROUND..ROUND + 4 {
            let now = at(round + 1, 0);
            active.on_telemetry(now, &road, &telemetry("d5", round, 30));
            steps.extend(active.on_tick(at(round + 1, 3_000), &road));
        }
        let mut same = started();
        assert!(!steps.iter().any(|step| same.compare(&road, step)));
        assert!(same.counts().may_take_over(4) && !same.counts().may_take_over(5));

        let rules = SpeedRules {
            limit_kmh: 80,
            ..SpeedRules::default()
        };
        let mut other = Shadow::new(rules);
        let told: Vec<_> = steps.iter().map(|s| other.compare(&road, s)).collect();
        assert_eq!(told, [false, true, false, false]);
        assert_eq!(other.counts().mismatched, 3);
        for _ in 0..10 {
            other.compare(&road, &steps[0]);
        }
        assert!(!other.counts().may_take_over(1));

        // Another road is no mismatch.
        let mut newer = road.clone();
        newer.version += 1;
        assert!(!same.compare(&newer, &steps[1]));
        let counts = same.counts();
        assert_eq!((counts.skipped, counts.mismatched), (1, 0));
    }
}
