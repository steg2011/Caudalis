//! A core with a lease store, an event log on a disk, and a road that obeys.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use caudalis_control::{Incident, IncidentKind, PlanState, Proposal, RoadModel, fixture};
use caudalis_core::{
    Commander, ConfirmError, DEFAULT_VALIDITY, Dispatch, LogStore, LogStoreError, ProposalId,
    Replica, ReplicaConfig, SiteConfig, SiteCore, StoredLog,
};
use caudalis_lease::{LeaseConfig, LeaseManager, MemoryStore, Scope, StoreReply};
use caudalis_proto::field::{
    AckResult, CommandAction, DeviceReport, OutputValue, PlanClaim, PlanValue, Refusal, Slots,
    SourceClass, StateReport,
};
use caudalis_proto::log::LogRecord;
use caudalis_proto::{DeviceId, EventId, NodeId, Now, PlanId, SiteId, Timestamp, Uptime};

/// A disk that outlives the node. Clones are the same disk.
#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub stored: Rc<RefCell<StoredLog>>,
    pub full: Rc<RefCell<bool>>,
}

impl Disk {
    fn write(&self, change: impl FnOnce(&mut StoredLog)) -> Result<(), LogStoreError> {
        if *self.full.borrow() {
            return Err(LogStoreError("disk full".into()));
        }
        change(&mut self.stored.borrow_mut());
        Ok(())
    }
}

impl LogStore for Disk {
    fn load(&self) -> Result<StoredLog, LogStoreError> {
        Ok(self.stored.borrow().clone())
    }

    fn append(&self, records: &[LogRecord]) -> Result<(), LogStoreError> {
        self.write(|stored| stored.records.extend_from_slice(records))
    }

    fn trying(&self, event: EventId, attempt: u32) -> Result<(), LogStoreError> {
        self.write(|stored| {
            stored.tries.insert(event, attempt);
        })
    }

    fn processed(&self, event: EventId) -> Result<(), LogStoreError> {
        self.write(|stored| {
            stored.tries.remove(&event);
        })
    }
}

pub const PLAN_TIMEOUT: u64 = 3_000;

pub fn up(millis: u64) -> Uptime {
    Uptime::from_millis(millis)
}

pub fn at(millis: u64) -> Now {
    Now {
        wall: Timestamp::from_millis(1_000_000 + millis),
        uptime: up(millis),
    }
}

pub fn road_devices(road: &RoadModel) -> BTreeSet<DeviceId> {
    road.corridors[fixture::CORRIDOR]
        .gantries
        .iter()
        .flat_map(|g| g.speed.iter().chain(g.lanes.values()).chain(&g.message))
        .cloned()
        .collect()
}

/// Every device of the fixture road, on one obedient field processor.
pub struct Road {
    revision: u64,
    pub overrides: BTreeMap<DeviceId, OutputValue>,
    pub claims: BTreeMap<DeviceId, BTreeMap<String, PlanValue>>,
    pub faulty: BTreeSet<DeviceId>,
    pub refusals: BTreeMap<DeviceId, Refusal>,
    /// Devices that are blank until a site says that nothing is missing.
    pub unknown: BTreeSet<DeviceId>,
}

impl Road {
    pub fn new() -> Self {
        let devices = road_devices(&fixture::road());
        Self {
            revision: 0,
            overrides: BTreeMap::new(),
            claims: devices.into_iter().map(|d| (d, BTreeMap::new())).collect(),
            faulty: BTreeSet::new(),
            refusals: BTreeMap::new(),
            unknown: BTreeSet::new(),
        }
    }

    pub fn apply(&mut self, dispatch: &Dispatch) {
        let command = &dispatch.command;
        self.revision += 1;
        if command.source_class() == SourceClass::Operator {
            let device = DeviceId::new(&command.device_id);
            match &command.value {
                Some(value) => self.overrides.insert(device, value.clone()),
                None => self.overrides.remove(&device),
            };
            return;
        }
        if command.action() == CommandAction::ShowDefault {
            self.unknown.remove(command.device_id.as_str());
            return;
        }
        let claims = self.claims.get_mut(command.device_id.as_str()).unwrap();
        let plan: PlanClaim = command.plan.clone().unwrap();
        if command.action() == CommandAction::Release {
            claims.remove(&plan.plan_id);
        } else {
            let value = PlanValue {
                claim: Some(plan.clone()),
                value: command.value.clone(),
            };
            claims.insert(plan.plan_id, value);
        }
    }

    pub fn report(&self) -> StateReport {
        let devices = self.claims.iter().map(|(device, claims)| DeviceReport {
            device_id: device.as_str().into(),
            output: None,
            slots: Some(Slots {
                operator: self.overrides.get(device).cloned(),
                plans: claims.values().cloned().collect(),
                unknown: self.unknown.contains(device),
                ..Slots::default()
            }),
            faulty: self.faulty.contains(device),
            refusal: self.refusals.get(device).cloned(),
        });
        StateReport {
            field_processor_id: "fp1".into(),
            revision: self.revision,
            snapshot: true,
            devices: devices.collect(),
            ..StateReport::default()
        }
    }
}

pub struct Bench {
    pub now: u64,
    pub store: MemoryStore,
    pub disk: Disk,
    pub core: SiteCore<Disk>,
    pub road: Road,
}

impl Bench {
    /// A node in control that has heard from every device.
    pub fn new() -> Self {
        let disk = Disk::default();
        let mut bench = Self {
            now: 0,
            store: MemoryStore::default(),
            core: core("a1", 100, disk.clone()),
            disk,
            road: Road::new(),
        };
        bench.wait(5);
        bench.core.on_report(up(bench.now), &bench.road.report());
        bench
    }

    /// Lets time pass with a tick every millisecond.
    pub fn wait(&mut self, millis: u64) {
        for _ in 0..millis {
            self.now += 1;
            self.tick();
        }
    }

    pub fn tick(&mut self) {
        let now = at(self.now);
        if let Some(request) = self.core.on_tick(now) {
            let outcome = self.store.apply(now.uptime, &request.scope, &request.op);
            let id = request.id;
            self.core
                .on_store_reply(now.uptime, &StoreReply { id, outcome });
        }
        // It hears itself.
        for (_, message) in self.core.take_messages() {
            self.core.on_peer(now.uptime, &message);
        }
    }

    pub fn propose(&mut self, incident: Incident) -> (ProposalId, Proposal) {
        let (id, proposal) = self.core.propose(at(self.now), incident).unwrap();
        (id, proposal.clone())
    }

    pub fn confirm(&mut self, id: ProposalId) -> Result<(PlanId, Vec<Dispatch>), ConfirmError> {
        self.core.confirm(at(self.now), id, false)
    }

    /// The signs do as they are told, answer, and report.
    pub fn obey(&mut self, dispatches: &[Dispatch]) {
        for dispatch in dispatches {
            self.road.apply(dispatch);
            let ack = dispatch.command.ack(AckResult::Applied, "");
            self.core.on_ack(up(self.now), &ack);
        }
        self.report();
    }

    pub fn report(&mut self) {
        self.road.revision += 1;
        self.core.on_report(up(self.now), &self.road.report());
    }
}

pub fn core(node: &str, boot: u64, disk: Disk) -> SiteCore<Disk> {
    core_among(node, boot, disk, BTreeMap::new())
}

/// The same with another node, from which it has to catch up first.
pub fn core_with_peer(node: &str, boot: u64, disk: Disk) -> SiteCore<Disk> {
    core_among(node, boot, disk, [("b1".into(), "b".into())].into())
}

fn core_among(
    node: &str,
    boot: u64,
    disk: Disk,
    peers: BTreeMap<NodeId, SiteId>,
) -> SiteCore<Disk> {
    let config = LeaseConfig::new(Scope("all".into()), node.into(), "a".into(), 3);
    let lease = LeaseManager::new(config, boot, up(0));
    let commander = Commander::new(lease, vec!["a1".into(), "b1".into()], DEFAULT_VALIDITY);
    let planner = PlanState {
        road: fixture::road(),
        ..PlanState::default()
    };
    let config = SiteConfig {
        plan_timeout: Duration::from_millis(PLAN_TIMEOUT),
        ..SiteConfig::default()
    };
    // If it is alone in the world, it is ready at once.
    let replica = ReplicaConfig::new(node.into(), peers);
    let replica = Replica::start(replica, disk, boot, up(0)).unwrap();
    SiteCore::new(config, commander, replica, planner)
}

pub fn incident(id: &str, position_m: u32, lane: u8) -> Incident {
    Incident {
        id: id.into(),
        kind: IncidentKind::Collision,
        corridor: fixture::CORRIDOR.into(),
        position_m,
        blocked_lanes: [lane].into(),
    }
}

/// Lets time pass as if the field processor reported every second.
impl Bench {
    pub fn wait_and_report(&mut self, seconds: u64) {
        for _ in 0..seconds {
            self.report();
            self.wait(1_000);
        }
    }

    /// The node dies. Another one starts, with this disk, and takes control.
    pub fn replace(&mut self, node: &str, disk: Disk) {
        self.disk = disk.clone();
        self.core = core(node, 200 + self.now, disk);
        self.now += 10_000;
        self.wait(5);
        assert!(self.core.commander().authority(up(self.now)).is_some());
    }
}
