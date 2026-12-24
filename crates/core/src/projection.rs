use std::collections::{BTreeMap, BTreeSet};

use caudalis_proto::log::event::Change;
use caudalis_proto::log::{Event, Incident, LogRecord, Override, Plan};
use caudalis_proto::{BadEvent, DeviceId, EventId, IncidentId, PlanId};

/// One thing that operators deal with, as its deciding event left it.
#[derive(Clone, Debug, PartialEq)]
struct Entity {
    /// As received, so that a release that cannot read all of it keeps and compares it all.
    record: LogRecord,
    event: Event,
}

impl Entity {
    fn deleted(&self) -> bool {
        matches!(self.event.change, Some(Change::Deletion(_)))
    }

    /// Of two events for one entity, the greater decides. A deletion beats all others
    /// (INV-22). What a new holder made up from the road gives way to all others.
    fn rank(&self) -> (bool, bool, EventId) {
        let recovered = matches!(&self.event.change, Some(Change::Plan(plan)) if plan.recovered);
        (self.deleted(), !recovered, self.record.event_id())
    }
}

/// What the event log amounts to: the incidents, plans and overrides that exist now
/// (ADR 0008).
///
/// It is the same whatever order the events came in and however often each came (INV-23).
#[derive(Clone, Debug, Default)]
pub struct Projection {
    entities: BTreeMap<String, Entity>,
}

/// The entity ID of an incident.
pub(crate) fn incident_entity(id: &IncidentId) -> String {
    format!("incident/{id}")
}

/// The entity ID of a plan.
pub(crate) fn plan_entity(id: &PlanId) -> String {
    format!("plan/{id}")
}

/// The entity ID of an override that a new event creates. Each has its own, because an ID
/// cannot be used again after a deletion.
pub(crate) fn override_entity(device: &DeviceId, event: EventId) -> String {
    format!("override/{device}/{event}")
}

impl Projection {
    /// Takes one event into account.
    pub fn apply(&mut self, record: &LogRecord) -> Result<(), BadEvent> {
        let event = record.read()?;
        let entity = Entity {
            record: record.clone(),
            event,
        };
        let old = self.entities.get(&entity.event.entity_id);
        if old.is_none_or(|old| old.rank() < entity.rank()) {
            let id = entity.event.entity_id.clone();
            self.entities.insert(id, entity);
        }
        Ok(())
    }

    /// The names of the entities that exist, and those that were deleted.
    pub fn entities(&self) -> (BTreeSet<&str>, BTreeSet<&str>) {
        let names = |deleted| {
            let entities = self.entities.iter();
            entities
                .filter(|(_, e)| e.deleted() == deleted)
                .map(|(id, _)| id.as_str())
                .collect()
        };
        (names(false), names(true))
    }

    fn changes(&self) -> impl Iterator<Item = (&str, &Change)> {
        let entities = self.entities.iter();
        entities.filter_map(|(id, e)| Some((id.as_str(), e.event.change.as_ref()?)))
    }

    /// The plans that were confirmed and not cleared.
    pub fn plans(&self) -> BTreeMap<PlanId, &Plan> {
        let plans = self.changes().filter_map(|(_, change)| match change {
            Change::Plan(plan) => Some((PlanId::new(&plan.plan_id), plan)),
            _ => None,
        });
        plans.collect()
    }

    /// The overrides that exist, by device, newest first.
    pub fn overrides(&self) -> BTreeMap<DeviceId, Vec<(&str, &Override)>> {
        let mut found: BTreeMap<DeviceId, Vec<(EventId, &str, &Override)>> = BTreeMap::new();
        for (id, entity) in &self.entities {
            if let Some(Change::Override(set)) = &entity.event.change {
                let device = found.entry(DeviceId::new(&set.device_id)).or_default();
                device.push((entity.record.event_id(), id, set));
            }
        }
        let sorted = found.into_iter().map(|(device, mut sets)| {
            sets.sort_by_key(|(event, ..)| std::cmp::Reverse(*event));
            let sets = sets.into_iter().map(|(_, id, set)| (id, set));
            (device, sets.collect())
        });
        sorted.collect()
    }

    /// An incident that is open.
    pub fn incident(&self, id: &IncidentId) -> Option<&Incident> {
        match &self.entities.get(&incident_entity(id))?.event.change {
            Some(Change::Incident(incident)) => Some(incident),
            _ => None,
        }
    }

    pub(crate) fn corridor_of(&self, entity: &str) -> Option<&str> {
        let entity = self.entities.get(entity)?;
        Some(&entity.event.corridor)
    }

    pub(crate) fn is_deleted(&self, entity: &str) -> bool {
        self.entities.get(entity).is_some_and(Entity::deleted)
    }

    /// One hash per corridor, over everything there including what was deleted (INV-23).
    pub fn hashes(&self) -> BTreeMap<String, u64> {
        let mut hashes = BTreeMap::new();
        for (id, entity) in &self.entities {
            let hash = hashes
                .entry(entity.event.corridor.clone())
                .or_insert(FNV_OFFSET);
            let name = entity.record.event_id();
            for part in [
                &(id.len() as u64).to_be_bytes()[..],
                id.as_bytes(),
                &name.epoch.to_be_bytes(),
                &name.index.to_be_bytes(),
                &(entity.record.event.len() as u64).to_be_bytes(),
                &entity.record.event,
            ] {
                *hash = fnv(*hash, part);
            }
        }
        hashes
    }

    /// The events that decide the entities of one corridor.
    pub(crate) fn corridor(&self, corridor: &str) -> Vec<LogRecord> {
        let entities = self.entities.values();
        entities
            .filter(|e| e.event.corridor == corridor)
            .map(|e| e.record.clone())
            .collect()
    }

    /// Replaces one corridor. Returns true if that changed anything.
    pub(crate) fn replace_corridor(&mut self, corridor: &str, records: &[LogRecord]) -> bool {
        let before = self.hashes();
        self.entities.retain(|_, e| e.event.corridor != corridor);
        for record in records {
            // The sender could read it. If this release cannot, the hashes stay different
            // and the alarm comes back.
            let _ = self.apply(record);
        }
        self.hashes() != before
    }

    /// Loses an entity, as a damaged database might. For tests of the repair.
    pub fn damage(&mut self, entity: &str) -> bool {
        self.entities.remove(entity).is_some()
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a. It must give the same result in every release, which the standard library's
/// hashers do not promise.
fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    let step = |hash: u64, byte: &u8| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
    bytes.iter().fold(hash, step)
}

/// The FNV-1a hash of some bytes. It finds accidents, not attacks.
pub fn checksum(bytes: &[u8]) -> u64 {
    fnv(FNV_OFFSET, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_fnv_1a() {
        // From the authors' published test vectors.
        assert_eq!(fnv(FNV_OFFSET, b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(FNV_OFFSET, b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv(FNV_OFFSET, b"foobar"), 0x8594_4171_f739_67e8);
    }
}
