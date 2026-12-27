use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShadowCounts {
    /// Steps repeated and compared, in the corridor that has the fewest. Of a corridor that is
    /// not the same at both, the steps taken beside the other node.
    pub compared: u64,
    /// Steps for which this node measured the same and set the same limits by itself, in the
    /// corridor that has the fewest of these and of quiet steps together. Each corridor has to show
    /// it by itself (spec 043, A5).
    pub agreed: u64,
    /// Steps for which neither of the two nodes had any measurement, in that same corridor (spec
    /// 014, A5).
    pub quiet: u64,
    /// Steps compared that set a limit. The others say less.
    pub with_limits: u64,
    /// Steps that gave another result when repeated.
    pub mismatched: u64,
    /// Steps that could not be compared, as the two nodes know different roads.
    pub skipped: u64,
    /// The corridors that are not the same at both, so that nobody could compare them (spec
    /// 011, A10). Whoever hands over must know of them.
    pub changed: BTreeSet<CorridorId>,
    /// Measurements that came too late, or from the future, whichever node was active.
    pub untimely: u64,
    /// In some corridor this node's own limits differ now, or it is the only one of the two
    /// without measurements. Control would not pass without a change on the road.
    pub apart: bool,
    /// The road has no detectors, so there is nothing to agree on.
    pub no_detectors: bool,
    /// In some corridor this node has no measurements, and the other one has.
    pub blind: bool,
    /// The corridors in which a step ever gave another result.
    pub differed: BTreeSet<CorridorId>,
}

impl ShadowCounts {
    /// Whether this node may take control from that release, if its own is newer: both have
    /// given the same results that many times, and never another. The only way around it is an
    /// override with a reason (ADR 0015). Going back to the older release does not ask (spec 006, A11).
    pub fn may_take_over(&self, steps: u64) -> bool {
        let agreed = self.no_detectors || self.agreed.saturating_add(self.quiet) >= steps;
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
    quiet: u64,
    apart: bool,
    /// This node has measured nothing, and the other one has.
    blind: bool,
    /// The last comparison failed.
    differs: bool,
    /// The corridor is another one at the other node.
    changed: bool,
    /// Rounds in a row in which the other node said nothing of this corridor, but of others.
    alone: u64,
}

impl Evidence {
    /// The other node does not have this corridor.
    fn new_here(&self) -> bool {
        self.alone > NEAR
    }
}

/// What comparing with one release has shown.
#[derive(Clone, Debug, Default)]
struct Evidences {
    corridors: BTreeMap<CorridorId, Evidence>,
    mismatched: u64,
    /// Where that was.
    differed: BTreeSet<CorridorId>,
    skipped: u64,
    with_limits: u64,
    /// The last round of which that release said something.
    heard: u64,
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

/// The number for these rules. It takes a millisecond, and a simulation starts nodes by the hundred
/// thousand, all with the same few rules.
fn behaviour_of(rules: &SpeedRules) -> u64 {
    static KNOWN: Mutex<Vec<(SpeedRules, u64)>> = Mutex::new(Vec::new());
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, number)) = known.iter().find(|(of, _)| of == rules) {
        return *number;
    }
    let number = behaviour(rules);
    if known.len() < 10 {
        known.push((rules.clone(), number));
    }
    number
}

impl Shadow {
    pub fn new(rules: SpeedRules, release: String) -> Self {
        Self {
            behaviour: behaviour_of(&rules),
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
        let beside = |c: &Evidence| if c.new_here() { c.alone } else { c.compared };
        let both = || {
            road.corridors
                .keys()
                .zip(&corridors)
                .filter(|(_, c)| !c.new_here())
        };
        // The corridor that has least to show counts, not all of them together.
        let same = |c: &Evidence| c.agreed.saturating_add(c.quiet);
        let weakest = both().map(|(_, c)| *c).min_by_key(same).unwrap_or_default();
        let changed = road.corridors.keys().zip(&corridors);
        let changed = changed.filter(|(_, c)| c.changed || c.new_here());
        ShadowCounts {
            compared: corridors.iter().map(beside).min().unwrap_or(0),
            changed: changed.map(|(id, _)| id.clone()).collect(),
            agreed: weakest.agreed,
            quiet: weakest.quiet,
            with_limits: known.map_or(0, |k| k.with_limits),
            mismatched: known.map_or(0, |k| k.mismatched),
            skipped: known.map_or(0, |k| k.skipped),
            untimely: self.untimely,
            apart: corridors.iter().any(|c| c.apart),
            blind: corridors.iter().any(|c| c.blind),
            differed: known.map(|k| k.differed.clone()).unwrap_or_default(),
            // Nobody measures a corridor that the other node does not have together with it.
            no_detectors: both().all(|(id, _)| road.corridors[id].stations.is_empty()),
        }
    }

    /// Another road: what was compared on corridors that have changed shows nothing any more. A
    /// mismatch still does.
    pub fn on_road(&mut self, old: &RoadModel, new: &RoadModel) {
        let same = |id: &CorridorId| old.corridors.get(id) == new.corridors.get(id);
        for evidence in self.evidence.values_mut() {
            evidence.corridors.retain(|id, _| same(id));
        }
        self.ours.retain(|(_, id), _| same(id));
        self.theirs.retain(|(_, id), _| same(id));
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
                    corridor_digest: corridor.digest(),
                };
                if self.steps.get(id).is_none_or(|s| s.limits != step.limits) {
                    info!(corridor = %id, round, limits = ?step.limits, "speed limits in shadow");
                }
                self.steps.insert(id.clone(), step.clone());
                self.ours.insert((round, id.clone()), step.clone());
                self.settle(round, id, !corridor.stations.is_empty());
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
        if evidence.heard != step.round {
            evidence.heard = step.round;
            for id in road.corridors.keys() {
                evidence.corridors.entry(id.clone()).or_default().alone += 1;
            }
        }
        let id = CorridorId::new(&step.corridor);
        let Some(corridor) = road.corridors.get(&id) else {
            evidence.skipped += 1;
            return false;
        };
        let here = evidence.corridors.entry(id.clone()).or_default();
        here.alone = 0;
        // Once each, unless the clocks were set far back.
        if here.compared > 0 && step.round <= here.round && here.round - step.round <= NEAR {
            return false;
        }
        here.round = step.round;
        let changed = match step.corridor_digest {
            0 => road.version != step.road_version,
            theirs => corridor.digest() != theirs,
        };
        if changed != std::mem::replace(&mut here.changed, changed) {
            // Steps on another corridor are no evidence for this one, nor the other way round.
            (here.compared, here.agreed, here.quiet) = (0, 0, 0);
        }
        if here.changed {
            evidence.skipped += 1;
        }
        let unknown = SpeedState::default();
        let before = step.before.as_ref().unwrap_or(&unknown);
        // On another corridor it may give another result, so there is only the behaviour.
        let (after, limits) = if here.changed {
            (step.after.clone(), step.limits.clone())
        } else {
            let (after, limits) = speed_step(
                &self.rules,
                corridor,
                before,
                step.round,
                &step.measurements,
            );
            evidence.with_limits += u64::from(!limits.is_empty());
            (Some(after), limits)
        };
        here.compared += 1;
        let differs =
            step.after != after || step.limits != limits || step.behaviour != self.behaviour;
        let news = differs && !here.differs;
        here.differs = differs;
        if differs {
            evidence.mismatched += 1;
            evidence.differed.insert(id.clone());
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
            self.settle(step.round, &id, !corridor.stations.is_empty());
        }
        news
    }

    /// Compares what this node worked out by itself, from what it was sent, once both steps
    /// are known. The measurements may differ for good reasons, so this is never a
    /// mismatch. But a node that measures nothing or has another state must not take over.
    /// `detectors` says whether this node's version of the corridor has any.
    fn settle(&mut self, round: u64, corridor: &CorridorId, detectors: bool) {
        let key = (round, corridor.clone());
        let Some((ours, theirs)) = self.ours.get(&key).zip(self.theirs.get(&key)) else {
            return;
        };
        let evidence = self.evidence.entry(theirs.release.clone()).or_default();
        let here = evidence.corridors.entry(corridor.clone()).or_default();
        let measured = !theirs.measurements.is_empty();
        let blind = measured && ours.measurements.is_empty();
        let quiet = !measured && ours.measurements.is_empty();
        if blind {
            // It was quiet because this node is deaf, for all anybody knows.
            here.quiet = 0;
        } else if quiet && (here.changed || ours.limits == theirs.limits) {
            here.quiet += 1;
        }
        if here.changed {
            // Different limits are to be expected, and it may have no detectors any more.
            here.apart = blind && detectors;
            here.blind = here.apart;
            here.agreed += u64::from(!ours.measurements.is_empty());
            return;
        }
        here.blind = blind;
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
            ..Telemetry::default()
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
        let mut newer = road.clone();
        newer.version += 1;
        standby.on_road(&road, &newer);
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

        // Neither measures anything, though the road has detectors. Nothing would change.
        let (mut active, mut standby) = (started(), started());
        for round in ROUND..ROUND + 9 {
            standby.on_tick(at(round + 1, 3_000), &road);
            for step in active.on_tick(at(round + 1, 3_000), &road) {
                standby.compare(&road, &step);
            }
        }
        let counts = standby.counts(&road, "r1");
        assert_eq!((counts.agreed, counts.quiet), (0, 9));
        assert!(counts.may_take_over(9) && !counts.may_take_over(10));
        // The detectors come back, and only the other node hears of them.
        for step in feed(&mut active, &road, ROUND + 9, &[98]) {
            standby.compare(&road, &step);
        }
        standby.on_tick(at(ROUND + 10, 3_000), &road);
        assert!(!standby.counts(&road, "r1").may_take_over(1));
        // One round in which nobody hears of them does not make up for that.
        for step in active.on_tick(at(ROUND + 11, 3_000), &road) {
            standby.compare(&road, &step);
        }
        standby.on_tick(at(ROUND + 11, 3_000), &road);
        let counts = standby.counts(&road, "r1");
        assert_eq!((counts.quiet, counts.apart), (1, false), "{counts:?}");
        assert!(!counts.may_take_over(2));
    }

    /// Spec 014, A5: a quiet round is one that agrees, so the limits must be the same.
    #[test]
    fn quiet_steps_count_only_if_the_limits_agree() {
        let road = fixture::road();
        let (mut active, mut standby) = (started(), started());
        // The queue began before the standby was there.
        feed(&mut active, &road, ROUND, &[30, 30]);
        for round in ROUND + 2..ROUND + 5 {
            standby.on_tick(at(round + 1, 3_000), &road);
            for step in active.on_tick(at(round + 1, 3_000), &road) {
                standby.compare(&road, &step);
            }
            let same = active.limits(&north()) == standby.limits(&north());
            let counts = standby.counts(&road, "r1");
            assert_eq!(counts.apart, !same);
            assert!(same || counts.quiet == 0, "{counts:?}");
        }
        assert!(standby.counts(&road, "r1").compared == 3);
    }

    /// One corridor in which nothing is measured says nothing of another.
    #[test]
    fn quiet_steps_count_only_if_the_whole_road_is_quiet() {
        let mut road = fixture::road();
        let mut south = road.corridors[&north()].clone();
        south.stations = [("d9".into(), 500)].into();
        road.corridors.insert("south".into(), south);
        let (mut active, mut standby) = (started(), started());
        for round in ROUND..ROUND + 9 {
            // Both measure something in the north, but never the same.
            for step in feed(&mut active, &road, round, &[98]) {
                standby.compare(&road, &step);
            }
            feed(&mut standby, &road, round, &[97]);
        }
        let counts = standby.counts(&road, "r1");
        assert_eq!((counts.agreed, counts.quiet), (0, 0), "{counts:?}");
        assert!(!counts.apart && !counts.may_take_over(1));
    }

    /// Each corridor has to show by itself that this node measures the same as the other (spec 043, A5).
    #[test]
    fn inv_30_a_corridor_that_agrees_does_not_stand_in_for_another() {
        let mut road = fixture::road();
        let mut south = road.corridors[&north()].clone();
        south.stations = [("x1".into(), 500)].into();
        road.corridors.insert("south".into(), south);
        let (mut active, mut standby) = (started(), started());
        for round in ROUND..ROUND + 9 {
            // Both measure the same in the north, and never the same in the south.
            active.on_telemetry(at(round + 1, 0), &road, &telemetry("x1", round, 98));
            standby.on_telemetry(at(round + 1, 0), &road, &telemetry("x1", round, 97));
            for step in feed(&mut active, &road, round, &[98]) {
                standby.compare(&road, &step);
            }
            feed(&mut standby, &road, round, &[98]);
        }
        let counts = standby.counts(&road, "r1");
        assert_eq!((counts.compared, counts.mismatched), (9, 0), "{counts:?}");
        assert!(!counts.apart && !counts.may_take_over(1), "{counts:?}");
        assert_eq!((counts.agreed, counts.quiet), (0, 0));
        // And with both, the number is that of one corridor, not of the two together.
        let (mut active, mut standby) = (started(), started());
        for round in ROUND..ROUND + 9 {
            active.on_telemetry(at(round + 1, 0), &road, &telemetry("x1", round, 98));
            standby.on_telemetry(at(round + 1, 0), &road, &telemetry("x1", round, 98));
            for step in feed(&mut active, &road, round, &[98]) {
                standby.compare(&road, &step);
            }
            feed(&mut standby, &road, round, &[98]);
        }
        let counts = standby.counts(&road, "r1");
        assert_eq!((counts.agreed, counts.quiet), (9, 0), "{counts:?}");
        assert!(counts.may_take_over(9) && !counts.may_take_over(10));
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

    /// The active node goes on with the road of the fixture, and the standby has another one.
    /// Returns what the standby knows after these speeds.
    fn on_another_road(newer: &RoadModel, active: SpeedRules, speeds: &[u32]) -> ShadowCounts {
        let road = fixture::road();
        let (mut active, mut standby) = (new(active), started());
        for round in ROUND..ROUND + 5 {
            for step in feed(&mut started(), &road, round, &[98]) {
                standby.compare(&road, &step);
            }
            feed(&mut standby, &road, round, &[98]);
        }
        standby.on_road(&road, newer);
        for (round, speed) in (ROUND + 5..).zip(speeds) {
            for step in feed(&mut active, &road, round, &[*speed]) {
                standby.compare(newer, &step);
            }
            feed(&mut standby, newer, round, &[*speed]);
        }
        standby.counts(newer, "r1")
    }

    /// Spec 011, A10: another number alone changes nothing.
    #[test]
    fn inv_30_a_corridor_that_is_the_same_is_compared_across_versions() {
        let mut newer = fixture::road();
        newer.version += 1;
        let counts = on_another_road(&newer, SpeedRules::default(), &[98, 98]);
        assert_eq!((counts.compared, counts.skipped), (7, 0), "{counts:?}");
        assert_eq!(counts.changed, BTreeSet::new());
        let counts = on_another_road(&newer, other_rules(), &[98, 98]);
        assert!(!counts.may_take_over(1));
        // A release that does not send the digest has only its version.
        let mut step = feed(&mut started(), &fixture::road(), ROUND, &[98]).remove(0);
        step.corridor_digest = 0;
        for (road, changed) in [(fixture::road(), 0), (newer, 1)] {
            let mut standby = started();
            standby.compare(&road, &step);
            assert_eq!(standby.counts(&road, "r1").changed.len(), changed);
        }
    }

    #[test]
    fn inv_30_a_corridor_that_has_changed_asks_for_new_evidence() {
        let mut newer = fixture::road();
        newer.version += 1;
        newer.corridors.get_mut(&north()).unwrap().normal_kmh = 80;
        // Another limit is no mismatch there.
        let counts = on_another_road(&newer, SpeedRules::default(), &[30, 30, 30]);
        assert_eq!((counts.skipped, counts.mismatched), (3, 0));
        assert_eq!(counts.changed, BTreeSet::from([north()]));
        assert!(
            counts.may_take_over(3) && !counts.may_take_over(4),
            "{counts:?}"
        );
        // Another algorithm is, even if nobody can tell from its answers.
        let counts = on_another_road(&newer, other_rules(), &[98, 98, 98]);
        assert!(counts.mismatched > 0 && !counts.may_take_over(3));
        // Nothing to measure, so nothing to agree on.
        newer.corridors.get_mut(&north()).unwrap().stations.clear();
        let counts = on_another_road(&newer, SpeedRules::default(), &[98, 98, 98]);
        assert!(counts.no_detectors && counts.may_take_over(3), "{counts:?}");
    }

    /// The other node cannot say anything of a corridor that it does not have.
    #[test]
    fn inv_30_a_new_corridor_opens_the_gate_as_well() {
        let mut newer = fixture::road();
        newer.version += 1;
        let mut south = newer.corridors[&north()].clone();
        south.stations.clear();
        newer.corridors.insert("south".into(), south.clone());
        let counts = on_another_road(&newer, SpeedRules::default(), &[98; 3]);
        assert!(!counts.may_take_over(1), "{counts:?}");
        let counts = on_another_road(&newer, SpeedRules::default(), &[98; 8]);
        assert_eq!(counts.changed, BTreeSet::from(["south".into()]));
        assert!(
            counts.may_take_over(8) && !counts.may_take_over(9),
            "{counts:?}"
        );
        // It is all new.
        newer.corridors.remove(&north());
        let counts = on_another_road(&newer, SpeedRules::default(), &[98; 8]);
        assert!(counts.may_take_over(8), "{counts:?}");
        // With detectors as well. Nobody at the other node measures them.
        let stations = fixture::road().corridors[&north()].stations.clone();
        newer.corridors.get_mut("south").unwrap().stations = stations;
        let counts = on_another_road(&newer, SpeedRules::default(), &[98; 8]);
        assert!(
            counts.may_take_over(8) && !counts.may_take_over(9),
            "{counts:?}"
        );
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
