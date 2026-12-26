//! Queue protection: a lower limit on the signs before slow traffic (spec 006).

use std::collections::BTreeMap;

use caudalis_proto::control::{SpeedLimit, SpeedState, StationState};
use caudalis_proto::field::Measurement;

use crate::Corridor;

/// The settings of queue protection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeedRules {
    /// Traffic at this speed or below is slow.
    pub slow_kmh: u32,
    /// Traffic at this speed or above is not. In between, things stay as they are.
    pub clear_kmh: u32,
    /// Vehicles that stand over a detector for this many thousandths of a round are slow,
    /// even if none got past it.
    pub standing_permille: u32,
    /// How many slow rounds in a row make a queue.
    pub rounds_to_set: u32,
    /// How many rounds in a row without slow traffic end it.
    pub rounds_to_clear: u32,
    /// How many rounds in a row without a measurement end it.
    pub rounds_to_forget: u32,
    /// The limit on the last sign before a queue.
    pub limit_kmh: u32,
}

/// PROVISIONAL. A traffic engineer has to choose these (spec 006, A2).
pub const PROVISIONAL_SPEED_RULES: SpeedRules = SpeedRules {
    slow_kmh: 50,
    clear_kmh: 70,
    standing_permille: 500,
    rounds_to_set: 2,
    rounds_to_clear: 3,
    rounds_to_forget: 12,
    limit_kmh: 60,
};

impl Default for SpeedRules {
    fn default() -> Self {
        PROVISIONAL_SPEED_RULES
    }
}

impl SpeedRules {
    /// Whether a measurement shows slow traffic. `None` if it does not settle the matter.
    fn slow(&self, measured: &Measurement) -> Option<bool> {
        let moving = measured.vehicles > 0;
        if measured.occupancy_permille >= self.standing_permille
            || moving && measured.speed_kmh <= self.slow_kmh
        {
            Some(true)
        } else if !moving || measured.speed_kmh >= self.clear_kmh {
            Some(false)
        } else {
            None
        }
    }

    /// Takes one more round into account. `skipped` rounds before it brought nothing.
    fn station(
        &self,
        mut state: StationState,
        measured: Option<&Measurement>,
        skipped: u32,
    ) -> StationState {
        state.missing = state.missing.saturating_add(skipped);
        let Some(measured) = measured else {
            state.missing = state.missing.saturating_add(1);
            if state.missing >= self.rounds_to_forget {
                state.queue = false;
                state.against = 0;
            }
            return state;
        };
        if state.missing >= self.rounds_to_forget {
            state.queue = false;
            state.against = 0;
        }
        state.missing = 0;
        if self.slow(measured).is_none_or(|slow| slow == state.queue) {
            state.against = 0;
            return state;
        }
        state.against = state.against.saturating_add(1);
        let needed = if state.queue {
            self.rounds_to_clear
        } else {
            self.rounds_to_set
        };
        if state.against >= needed {
            state.queue = !state.queue;
            state.against = 0;
        }
        state
    }
}

/// Takes in one round of measurements for one corridor, and returns the new state and the
/// limits that follow from it, both in order of ID.
///
/// Measurements of other rounds or stations are ignored, as is a second one of the same
/// station. A round that is not later than the last one changes nothing.
pub fn speed_step(
    rules: &SpeedRules,
    corridor: &Corridor,
    before: &SpeedState,
    round: u64,
    measurements: &[Measurement],
) -> (SpeedState, Vec<SpeedLimit>) {
    let known: BTreeMap<&str, &StationState> = before
        .stations
        .iter()
        .map(|s| (s.station_id.as_str(), s))
        .collect();
    let mut measured = BTreeMap::new();
    for one in measurements.iter().filter(|m| m.round == round) {
        measured.entry(one.station_id.as_str()).or_insert(one);
    }
    let skipped = match before.round {
        0 => 0,
        last => round.saturating_sub(last).saturating_sub(1),
    };
    let skipped = u32::try_from(skipped).unwrap_or(u32::MAX);
    let news = round > before.round;
    let stations = corridor.stations.keys().map(|id| {
        let state = known.get(id.as_str()).copied().cloned();
        let state = state.unwrap_or_else(|| StationState {
            station_id: id.as_str().to_owned(),
            ..StationState::default()
        });
        if news {
            rules.station(state, measured.get(id.as_str()).copied(), skipped)
        } else {
            state
        }
    });
    let after = SpeedState {
        round: round.max(before.round),
        stations: stations.collect(),
    };
    let limits = limits(rules, corridor, &after);
    (after, limits)
}

/// The last sign before each queue shows the limit of the rules, unless it is too far away.
/// Before it, limits rise by no more than the maximum step from place to place (INV-13), until they
/// are those of the place. Signs side by side show the same.
fn limits(rules: &SpeedRules, corridor: &Corridor, state: &SpeedState) -> Vec<SpeedLimit> {
    let queues = state.stations.iter().filter(|s| s.queue);
    let mut queues: Vec<u32> = queues
        .filter_map(|s| corridor.stations.get(s.station_id.as_str()).copied())
        .collect();
    queues.sort_unstable();
    let near = |metres| corridor.max_distance_m.is_none_or(|most| metres <= most);

    // Against the direction of travel. `None` while the next sign shows what is normal there.
    let mut limits = Vec::new();
    let mut allowed: Option<u32> = None;
    for (position, signs) in corridor.speed_signs().into_iter().rev() {
        while let Some(queue) = queues.pop_if(|queue| *queue >= position) {
            if near(queue - position) {
                allowed = Some(allowed.map_or(rules.limit_kmh, |kmh| kmh.min(rules.limit_kmh)));
            }
        }
        let normal = corridor.normal_at(position);
        allowed = allowed.filter(|kmh| *kmh < normal);
        if let Some(kmh) = &mut allowed {
            limits.extend(signs.into_iter().map(|sign| SpeedLimit {
                device_id: sign.as_str().to_owned(),
                kmh: *kmh,
            }));
            *kmh = kmh.saturating_add(corridor.max_step_kmh);
        }
    }
    limits.sort_unstable_by(|a, b| a.device_id.cmp(&b.device_id));
    limits
}
