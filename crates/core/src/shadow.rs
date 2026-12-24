use std::collections::BTreeMap;

use caudalis_control::{RoadModel, SpeedRules, behaviour, speed_step};
use caudalis_proto::control::{SpeedLimit, SpeedState, SpeedStep};
use caudalis_proto::field::{Measurement, Telemetry};
use caudalis_proto::{CorridorId, DeviceId, ROUND_MS, Timestamp, round_of};
use tracing::{error, info, warn};

/// How long after its end a round is closed, in milliseconds (spec 006, A4).
const GRACE_MS: u64 = 3_000;
/// How many rounds to wait for the other node's step, or for one's own. A clock set back by
/// no more than this only makes the node wait.
const NEAR: u64 = 4;

/// How a node's answers compare with those of an active node of one release (ADR 0011).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowCounts {
    /// Steps repeated and compared, in the corridor that has the fewest.
    pub compared: u64,
    /// Steps for which this node measured the same and set the same limits by itself.
    pub agreed: u64,
    /// Steps compared that set a limit. The others say less.
    pub with_limits: u64,
    /// Steps that gave another result when repeated.
    pub mismatched: u64,
    /// Steps that could not be compared, as the two nodes know different roads.
    pub skipped: u64,
    /// Measurements that came too late, or from the future, whichever node was active.
    pub untimely: u64,
    /// In some corridor this node's own limits differ now, or it is the only one of the two
    /// without measurements. Control would not pass without a change on the road.
    pub apart: bool,
    /// The road has no detectors, so there is nothing to agree on.
    pub no_detectors: bool,
}

impl ShadowCounts {
    /// Whether this node may take control from that release, if its own is newer: both have
    /// given the same results that many times, and never another. There is no way around
    /// it. Going back to the older release does not ask (spec 006, A11).
    pub fn may_take_over(&self, steps: u64) -> bool {
        let agreed = self.no_detectors || self.agreed >= steps;
        self.mismatched == 0 && self.compared >= steps && agreed && !self.apart
    }
}

/// What comparing with one release has shown for one corridor.
#[derive(Clone, Copy, Debug, Default)]
struct Evidence {
    /// The last round compared.
    round: u64,
    compared: u64,
    agreed: u64,
    apart: bool,
    /// The last comparison failed.
    differs: bool,
}

/// What comparing with one release has shown.
#[derive(Clone, Debug, Default)]
struct Evidences {
    corridors: BTreeMap<CorridorId, Evidence>,
    mismatched: u64,
    skipped: u64,
    with_limits: u64,
}

/// The control algorithms as this node runs them, and the comparison with other nodes.
/// Nothing here reaches the road (spec 006, A1).
#[derive(Clone, Debug)]
pub(crate) struct Shadow {
    rules: SpeedRules,
    release: String,
    behaviour: u64,
    /// Measurements of rounds that are not closed.
    open: BTreeMap<u64, BTreeMap<DeviceId, Measurement>>,
    /// The last round that was closed.
    closed: Option<u64>,
    /// The last step of each corridor.
    steps: BTreeMap<CorridorId, SpeedStep>,
    /// The steps of the last rounds, this node's and the active node's.
    ours: BTreeMap<(u64, CorridorId), SpeedStep>,
    theirs: BTreeMap<(u64, CorridorId), SpeedStep>,
    /// By the release compared with.
    evidence: BTreeMap<String, Evidences>,
    untimely: u64,
}

impl Shadow {
    pub fn new(rules: SpeedRules, release: String) -> Self {
        Self {
            behaviour: behaviour(&rules),
            rules,
            release,
            open: BTreeMap::new(),
            closed: None,
            steps: BTreeMap::new(),
            ours: BTreeMap::new(),
            theirs: BTreeMap::new(),
            evidence: BTreeMap::new(),
            untimely: 0,
        }
    }

    /// The releases that this node has been compared with.
    pub fn releases(&self) -> impl Iterator<Item = &str> {
        self.evidence.keys().map(String::as_str)
    }

    pub fn counts(&self, road: &RoadModel, release: &str) -> ShadowCounts {
        let known = self.evidence.get(release);
        let of = |id| known.and_then(|k| k.corridors.get(id)).copied();
        let corridors = road.corridors.keys().map(|id| of(id).unwrap_or_default());
        let corridors: Vec<_> = corridors.collect();
        ShadowCounts {
            compared: corridors.iter().map(|c| c.compared).min().unwrap_or(0),
            agreed: corridors.iter().map(|c| c.agreed).sum(),
            with_limits: known.map_or(0, |k| k.with_limits),
            mismatched: known.map_or(0, |k| k.mismatched),
            skipped: known.map_or(0, |k| k.skipped),
            untimely: self.untimely,
            apart: corridors.iter().any(|c| c.apart),
            no_detectors: road.corridors.values().all(|c| c.stations.is_empty()),
        }
    }

    /// Another road: what was compared on the old one shows nothing any more. A mismatch
    /// still does.
    pub fn on_road(&mut self) {
        for evidence in self.evidence.values_mut() {
            evidence.corridors.clear();
        }
        self.ours.clear();
        self.theirs.clear();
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
        let mut unknown = 0_u64;
        for measured in &telemetry.measurements {
            if !known(&measured.station_id) {
                unknown += 1;
                continue;
            }
            let round = measured.round;
            let closed = Self::due(now).max(self.closed);
            // The field processor's clock may be a little ahead.
            if closed.is_some_and(|closed| round <= closed) || round > round_of(now) {
                self.untimely += 1;
                continue;
            }
            let station = DeviceId::new(&measured.station_id);
            let stations = self.open.entry(round).or_default();
            stations.entry(station).or_insert_with(|| measured.clone());
        }
        if unknown > 0 {
            let from = &telemetry.field_processor_id;
            warn!(field_processor = %from, unknown, "measurements of unknown stations");
        }
    }

    /// Closes the rounds that are due. Returns the steps taken.
    pub fn on_tick(&mut self, now: Timestamp, road: &RoadModel) -> Vec<SpeedStep> {
        let Some(due) = Self::due(now) else {
            return Vec::new();
        };
        match self.closed {
            Some(closed) if closed >= due && closed - due <= NEAR => return Vec::new(),
            Some(closed) if closed > due => {
                // The clock was set far back. The rounds since are not known by any number
                // that would come again, so start over.
                warn!(closed, due, "clock set back, measurements dropped");
                self.open.clear();
                self.steps.clear();
                self.ours.clear();
                self.theirs.clear();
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
                    behaviour: self.behaviour,
                    release: self.release.clone(),
                };
                if self.steps.get(id).is_none_or(|s| s.limits != step.limits) {
                    info!(corridor = %id, round, limits = ?step.limits, "speed limits in shadow");
                }
                self.steps.insert(id.clone(), step.clone());
                self.ours.insert((round, id.clone()), step.clone());
                self.settle(round, id);
                taken.push(step);
            }
        }
        self.steps.retain(|id, _| road.corridors.contains_key(id));
        let old = due.saturating_sub(NEAR);
        self.ours.retain(|(round, _), _| *round >= old);
        self.theirs.retain(|(round, _), _| *round >= old);
        taken
    }

    /// Repeats a step of another node. Returns true if it gives another result here, and the
    /// comparison before did not.
    pub fn compare(&mut self, road: &RoadModel, step: &SpeedStep) -> bool {
        let evidence = self.evidence.entry(step.release.clone()).or_default();
        let id = CorridorId::new(&step.corridor);
        let corridor = road.corridors.get(&id);
        let Some(corridor) = corridor.filter(|_| road.version == step.road_version) else {
            evidence.skipped += 1;
            return false;
        };
        let here = evidence.corridors.entry(id.clone()).or_default();
        // Once each, unless the clocks were set far back.
        if here.compared > 0 && step.round <= here.round && here.round - step.round <= NEAR {
            return false;
        }
        here.round = step.round;
        let unknown = SpeedState::default();
        let before = step.before.as_ref().unwrap_or(&unknown);
        let (after, limits) = speed_step(
            &self.rules,
            corridor,
            before,
            step.round,
            &step.measurements,
        );
        here.compared += 1;
        evidence.with_limits += u64::from(!limits.is_empty());
        let differs = step.after.as_ref() != Some(&after)
            || step.limits != limits
            || step.behaviour != self.behaviour;
        let news = differs && !here.differs;
        here.differs = differs;
        if differs {
            evidence.mismatched += 1;
            error!(
                corridor = step.corridor,
                round = step.round,
                release = step.release,
                theirs = ?(&step.after, &step.limits, step.behaviour),
                ours = ?(&after, &limits, self.behaviour),
                "shadow mismatch"
            );
        }
        if self.closed.is_some_and(|c| c.abs_diff(step.round) <= NEAR) {
            self.theirs.insert((step.round, id.clone()), step.clone());
            self.settle(step.round, &id);
        }
        news
    }

    /// Compares what this node worked out by itself, from what it was sent, once both steps
    /// are known. The measurements may differ for good reasons, so this is never a
    /// mismatch. But a node that measures nothing or has another state must not take over.
    fn settle(&mut self, round: u64, corridor: &CorridorId) {
        let key = (round, corridor.clone());
        let Some((ours, theirs)) = self.ours.get(&key).zip(self.theirs.get(&key)) else {
            return;
        };
        let evidence = self.evidence.entry(theirs.release.clone()).or_default();
        let here = evidence.corridors.entry(corridor.clone()).or_default();
        let measured = !theirs.measurements.is_empty();
        let blind = measured && ours.measurements.is_empty();
        here.apart = blind || ours.limits != theirs.limits;
        if measured && !here.apart && ours.measurements == theirs.measurements {
            here.agreed += 1;
        }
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

    fn new(rules: SpeedRules) -> Shadow {
        Shadow::new(rules, "r1".into())
    }

    fn started() -> Shadow {
        let mut shadow = new(SpeedRules::default());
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
        assert_eq!(shadow.untimely, 2);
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

    /// Feeds one speed per round at one station and returns the steps.
    fn feed(shadow: &mut Shadow, road: &RoadModel, from: u64, speeds: &[u32]) -> Vec<SpeedStep> {
        let mut steps = Vec::new();
        for (round, speed) in (from..).zip(speeds) {
            shadow.on_telemetry(at(round + 1, 0), road, &telemetry("d5", round, *speed));
            steps.extend(shadow.on_tick(at(round + 1, 3_000), road));
        }
        steps
    }

    /// The two nodes run side by side. The speeds are those that each of them measures.
    fn side_by_side(active: &mut Shadow, standby: &mut Shadow, from: u64, speeds: &[(u32, u32)]) {
        let road = fixture::road();
        for (round, (here, there)) in (from..).zip(speeds) {
            let steps = feed(active, &road, round, &[*here]);
            // The step arrives before or after the standby has closed the round.
            if round % 2 == 0 {
                steps
                    .iter()
                    .for_each(|step| _ = standby.compare(&road, step));
                feed(standby, &road, round, &[*there]);
            } else {
                feed(standby, &road, round, &[*there]);
                steps
                    .iter()
                    .for_each(|step| _ = standby.compare(&road, step));
            }
        }
    }

    fn north() -> CorridorId {
        CorridorId::new(fixture::CORRIDOR)
    }

    fn other_rules() -> SpeedRules {
        SpeedRules {
            limit_kmh: 80,
            ..SpeedRules::default()
        }
    }

    #[test]
    fn inv_30_the_gate_opens_after_enough_rounds() {
        let road = fixture::road();
        let (mut active, mut standby) = (started(), started());
        side_by_side(&mut active, &mut standby, ROUND, &[(30, 30); 4]);
        let counts = standby.counts(&road, "r1");
        assert!(
            counts.may_take_over(4) && !counts.may_take_over(5),
            "{counts:?}"
        );
        // Compared with one release says nothing about another.
        assert!(!standby.counts(&road, "r0").may_take_over(1));
        assert_eq!(standby.releases().collect::<Vec<_>>(), ["r1"]);
    }

    /// ADR 0011: the gate closes at the first mismatch and stays closed. It takes no queue
    /// to find it.
    #[test]
    fn inv_30_another_release_closes_the_gate_for_good() {
        let road = fixture::road();
        let mut active = started();
        let steps = feed(&mut active, &road, ROUND, &[98, 98, 98, 98]);
        let mut other = new(other_rules());
        let told: Vec<_> = steps.iter().map(|s| other.compare(&road, s)).collect();
        assert_eq!(told, [true, false, false, false]);
        assert_eq!(other.counts(&road, "r1").mismatched, 4);

        // One mismatch, then hundreds of matches.
        let mut standby = started();
        let mut garbled = steps[0].clone();
        garbled.after.as_mut().unwrap().stations[0].against = 1;
        assert!(standby.compare(&road, &garbled));
        side_by_side(&mut active, &mut standby, ROUND + 4, &[(98, 98); 300]);
        let counts = standby.counts(&road, "r1");
        assert!(
            counts.compared >= 300 && !counts.may_take_over(1),
            "{counts:?}"
        );
        standby.on_road();
        side_by_side(&mut active, &mut standby, ROUND + 304, &[(98, 98); 3]);
        assert!(!standby.counts(&road, "r1").may_take_over(1));
    }

    /// Each thing that two releases could do differently is a mismatch.
    #[test]
    fn every_kind_of_difference_is_a_mismatch() {
        let road = fixture::road();
        let steps = feed(&mut started(), &road, ROUND, &[30, 30]);
        let step = steps[1].clone();
        let mut limits = step.clone();
        limits.limits[0].kmh += 1;
        let mut after = step.clone();
        after.after.as_mut().unwrap().stations[0].missing += 1;
        let mut behaviour = step.clone();
        behaviour.behaviour += 1;
        for wrong in [limits, after, behaviour] {
            assert!(started().compare(&road, &wrong));
        }
        assert!(!started().compare(&road, &step));
    }

    /// Its answers are right, but by itself it would do something else.
    #[test]
    fn a_node_that_would_change_the_limits_may_not_take_over() {
        let road = fixture::road();
        // It measures nothing.
        let (mut active, mut blind) = (started(), started());
        for round in ROUND..ROUND + 9 {
            for step in feed(&mut active, &road, round, &[98]) {
                blind.compare(&road, &step);
            }
            blind.on_tick(at(round + 1, 3_000), &road);
        }
        let counts = blind.counts(&road, "r1");
        assert_eq!((counts.compared, counts.mismatched), (9, 0));
        assert!(!counts.may_take_over(1), "{counts:?}");

        // It came too late to see the queue begin.
        let (mut active, mut standby) = (started(), started());
        feed(&mut active, &road, ROUND, &[30, 30]);
        side_by_side(&mut active, &mut standby, ROUND + 2, &[(60, 60); 20]);
        assert_ne!(active.limits(&north()), standby.limits(&north()));
        assert!(!standby.counts(&road, "r1").may_take_over(1));
        side_by_side(&mut active, &mut standby, ROUND + 22, &[(98, 98); 5]);
        assert!(standby.counts(&road, "r1").may_take_over(3));

        // Neither measures anything, though the road has detectors.
        let (mut active, mut standby) = (started(), started());
        for round in ROUND..ROUND + 9 {
            standby.on_tick(at(round + 1, 3_000), &road);
            for step in active.on_tick(at(round + 1, 3_000), &road) {
                standby.compare(&road, &step);
            }
        }
        assert!(!standby.counts(&road, "r1").may_take_over(1));
    }

    /// A7: what a node works out is never taken from the active node.
    #[test]
    fn a_node_goes_by_its_own_measurements() {
        let road = fixture::road();
        let (mut active, mut standby) = (started(), started());
        side_by_side(&mut active, &mut standby, ROUND, &[(30, 98); 9]);
        assert!(!active.limits(&north()).is_empty());
        assert!(standby.limits(&north()).is_empty());
        assert_eq!(standby.counts(&road, "r1").mismatched, 0);
    }

    #[test]
    fn a_step_counts_once() {
        let road = fixture::road();
        let steps = feed(&mut started(), &road, ROUND, &[98, 98]);
        let mut standby = started();
        for step in [&steps[0], &steps[0], &steps[1], &steps[0], &steps[1]] {
            standby.compare(&road, step);
        }
        assert_eq!(standby.counts(&road, "r1").compared, 2);
        // The clocks were set far back.
        let mut early = steps[0].clone();
        early.round -= 100;
        standby.compare(&road, &early);
        assert_eq!(standby.counts(&road, "r1").compared, 3);
    }

    #[test]
    fn a_new_road_asks_for_new_evidence() {
        let road = fixture::road();
        let (mut active, mut standby) = (started(), started());
        side_by_side(&mut active, &mut standby, ROUND, &[(98, 98); 5]);
        assert!(standby.counts(&road, "r1").may_take_over(5));
        let mut newer = road.clone();
        newer.version += 1;
        standby.on_road();
        // Another road is no mismatch.
        let step = &feed(&mut active, &road, ROUND + 5, &[98])[0];
        assert!(!standby.compare(&newer, step));
        let counts = standby.counts(&newer, "r1");
        assert_eq!((counts.skipped, counts.mismatched), (1, 0));
        assert!(!counts.may_take_over(1));
        // Nothing to measure, so nothing to agree on.
        newer.corridors.get_mut(&north()).unwrap().stations.clear();
        assert!(standby.counts(&newer, "r1").no_detectors);
    }

    #[test]
    fn a_clock_set_back_a_little_loses_nothing() {
        let road = fixture::road();
        let mut shadow = started();
        feed(&mut shadow, &road, ROUND, &[30, 30, 30]);
        let limits = shadow.limits(&north()).to_vec();
        assert_ne!(limits, []);
        assert_eq!(shadow.on_tick(at(ROUND + 3, 2_995), &road), []);
        assert_eq!(shadow.on_tick(at(ROUND + 3, 3_015), &road), []);
        assert_eq!(shadow.limits(&north()), limits);
        assert_eq!(feed(&mut shadow, &road, ROUND + 3, &[30]).len(), 1);
    }

    #[test]
    fn corridors_are_judged_apart() {
        let mut road = fixture::road();
        let mut south = road.corridors[&north()].clone();
        south.stations = [("e5".into(), 2_750)].into();
        road.corridors.insert("south".into(), south);
        let mut active = started();
        let mut other = started();
        let mut told = Vec::new();
        for round in ROUND..ROUND + 10 {
            for mut step in feed(&mut active, &road, round, &[98]) {
                // Only this corridor differs, then both.
                if step.corridor == fixture::CORRIDOR || round >= ROUND + 5 {
                    step.behaviour += 1;
                }
                if other.compare(&road, &step) {
                    told.push((round, step.corridor));
                }
            }
        }
        let north = (ROUND, fixture::CORRIDOR.to_owned());
        assert_eq!(told, [north, (ROUND + 5, "south".to_owned())]);
    }

    #[test]
    fn hostile_steps_and_measurements_do_no_harm() {
        let road = fixture::road();
        let mut shadow = started();
        for round in [0, 1, ROUND - 1, ROUND, ROUND + 1, u64::MAX - 1, u64::MAX] {
            shadow.on_telemetry(at(ROUND, 6_000), &road, &telemetry("d5", round, u32::MAX));
            for before in [0, 1, u64::MAX] {
                let state = SpeedState {
                    round: before,
                    stations: Vec::new(),
                };
                let step = SpeedStep {
                    corridor: fixture::CORRIDOR.into(),
                    road_version: road.version,
                    round,
                    before: Some(state),
                    ..SpeedStep::default()
                };
                shadow.compare(&road, &step);
            }
        }
        assert!(shadow.open.len() <= 1 && shadow.theirs.len() <= 8);
        for ms in [u64::MAX, 0, ROUND * ROUND_MS] {
            shadow.on_tick(Timestamp::from_millis(ms), &road);
        }
    }
}
