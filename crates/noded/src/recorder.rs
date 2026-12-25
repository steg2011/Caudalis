use std::collections::{BTreeMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use caudalis_api::alarm;
use caudalis_db::{Database, DbError, Display, History, Station, extent_of};
use caudalis_host::{Clock, random};
use caudalis_node::{NodeEvent, NodeHandle};
use caudalis_proto::api::HistoryStatus;
use caudalis_proto::field::Telemetry;
use caudalis_proto::log::audit_entry::What;
use caudalis_proto::log::{AlarmRaised, AuditEntry, HandoverAsked, LogRecord, RoadTaken, Started};
use caudalis_proto::{NodeId, Now, Timestamp, Uptime};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, watch};
use tracing::{error, info, warn};

use crate::AuditFile;

/// How often to write what there is.
const EVERY: Duration = Duration::from_secs(2);
/// How many measurements may wait (spec 012, A6).
const MEASUREMENTS: usize = 400_000;
/// How many changes of signs may wait.
const DISPLAYS: usize = 100_000;
/// How much goes to the database at once.
const BATCH: usize = 5_000;
/// The same for operator events and audit entries, which are larger.
const EVENTS: usize = 500;
/// How long after the end of control its renewal may still be on its way to here.
const RENEWED_BY: Duration = Duration::from_secs(1);
/// Of how many entries to remember that they have come. Each comes through both nodes of a site.
const RECENT: usize = 50_000;

/// Writes the history of a node to the database of its site (spec 012).
pub struct Recorder {
    /// The node.
    pub handle: NodeHandle,
    /// Its name.
    pub node: NodeId,
    /// What to say of its start.
    pub started: Started,
    /// The history of its site.
    pub database: Database,
    /// What the database does not have yet of the audit log.
    pub audit: AuditFile,
    /// The clock of the node.
    pub clock: Arc<dyn Clock>,
    /// How it goes, for the operator API.
    pub status: watch::Sender<HistoryStatus>,
}

impl Recorder {
    /// How it goes before the database has been asked for the first time, which can take seconds if
    /// it does not answer. Until then nobody knows that all is well.
    pub fn not_tried() -> HistoryStatus {
        HistoryStatus {
            problem: "the database has not been asked yet".to_owned(),
            ..HistoryStatus::default()
        }
    }

    /// Records everything from now on, on a thread of its own, because nothing here may delay
    /// control (INV-26). It stops with the node.
    pub fn start(self) -> Result<(), Box<dyn std::error::Error>> {
        // Here, so that nothing is missed from now on.
        let (events, telemetry) = (self.handle.events()?, self.handle.telemetry()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut waiting = Waiting::new(self.node, random() >> 1, self.audit);
        let now = self.clock.now().wall;
        waiting.note(now, What::Started(self.started));
        let writer = Writer {
            handle: self.handle,
            database: self.database,
            waiting: Mutex::new(waiting),
            status: self.status,
        };
        let clock = self.clock;
        std::thread::Builder::new()
            .name("history".to_owned())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        () = writer.collect(&*clock, events, telemetry) => {}
                        () = writer.write() => {}
                    }
                });
            })?;
        Ok(())
    }
}

/// Everything that the database does not have yet, except operator events.
struct Waiting {
    node: NodeId,
    start: u64,
    /// Counts the audit entries since the start.
    index: u64,
    audit: AuditFile,
    /// The epoch in which this node is in control, and until when it may be.
    control: Option<(u64, Uptime)>,
    displays: VecDeque<Display>,
    measurements: VecDeque<Station>,
    seen_displays: Recent<(String, u64, u64)>,
    seen_measurements: Recent<(String, u64)>,
    lost: u64,
}

impl Waiting {
    fn new(node: NodeId, start: u64, audit: AuditFile) -> Self {
        Self {
            node,
            start,
            index: 0,
            audit,
            control: None,
            displays: VecDeque::new(),
            measurements: VecDeque::new(),
            seen_displays: Recent::default(),
            seen_measurements: Recent::default(),
            lost: 0,
        }
    }

    /// Adds an entry to the audit log.
    fn note(&mut self, now: Timestamp, what: What) {
        self.index += 1;
        let entry = AuditEntry {
            node: self.node.as_str().to_owned(),
            start: self.start,
            index: self.index,
            at_ms: now.as_millis(),
            what: Some(what),
        };
        if !self.audit.add(entry.clone()) {
            error!(?entry, "no room for an audit entry");
            self.lost += 1;
        }
    }

    /// Notes the end of control when it was not renewed in time. A node that cannot reach etcd
    /// stops commanding then, and learns only much later that it has lost the lease.
    fn on_tick(&mut self, now: Now) {
        if let Some((epoch, until)) = self.control
            && now.uptime >= until + RENEWED_BY
        {
            self.control = None;
            let ended = now.wall - now.uptime.since(until);
            self.note(ended, What::ControlEnded(epoch));
        }
    }

    fn on_event(&mut self, clocks: Now, event: NodeEvent) {
        // What has ended before this comes first.
        if !matches!(event, NodeEvent::Authority { .. }) {
            self.on_tick(clocks);
        }
        let now = clocks.wall;
        match event {
            NodeEvent::Authority { epoch, until } => {
                let before = self.control.replace((epoch, until));
                if before.is_none_or(|(before, _)| before != epoch) {
                    self.note(now, What::ControlTaken(epoch));
                }
            }
            NodeEvent::Ended { epoch } => {
                // Or it is noted already.
                if self.control.take_if(|(now, _)| *now == epoch).is_some() {
                    self.note(now, What::ControlEnded(epoch));
                }
            }
            NodeEvent::Alarm(raised) => {
                let alarm = alarm(0, now.as_millis(), &raised);
                let raised = AlarmRaised {
                    kind: alarm.kind,
                    detail: alarm.detail,
                    plan_id: alarm.plan_id,
                    devices: alarm.devices,
                };
                self.note(now, What::Alarm(raised));
            }
            NodeEvent::HandoverAsked {
                operator,
                to,
                refused,
                overridden,
            } => {
                let asked = HandoverAsked {
                    operator,
                    to_site: to.as_str().to_owned(),
                    refused: refused.unwrap_or_default(),
                    overridden,
                };
                self.note(now, What::HandoverAsked(asked));
            }
            NodeEvent::RoadTaken {
                version,
                assignment,
            } => {
                let taken = RoadTaken {
                    version,
                    assignment,
                };
                self.note(now, What::RoadTaken(taken));
            }
        }
    }

    fn on_telemetry(&mut self, now: Timestamp, telemetry: &Telemetry) {
        let field = &telemetry.field_processor_id;
        for shown in &telemetry.shown {
            let id = (field.clone(), telemetry.boot, shown.index);
            if self.seen_displays.is_new(id) {
                let display = Display::new(telemetry, shown, now);
                self.displays.push_back(display);
            }
        }
        for measured in &telemetry.measurements {
            let id = (measured.station_id.clone(), measured.round);
            if self.seen_measurements.is_new(id) {
                match Station::new(measured, now) {
                    Some(station) => self.measurements.push_back(station),
                    None => self.lost += 1,
                }
            }
        }
        self.limit(DISPLAYS, MEASUREMENTS);
    }

    /// The oldest go first.
    fn limit(&mut self, displays: usize, measurements: usize) {
        let many = self.displays.len().saturating_sub(displays);
        self.displays.drain(..many);
        let more = self.measurements.len().saturating_sub(measurements);
        self.measurements.drain(..more);
        self.lost += (many + more) as u64;
    }

    fn len(&self) -> usize {
        self.audit.count() + self.displays.len() + self.measurements.len()
    }
}

/// Knows for a while what has come.
#[derive(Debug)]
struct Recent<T> {
    now: HashSet<T>,
    before: HashSet<T>,
}

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self {
            now: HashSet::new(),
            before: HashSet::new(),
        }
    }
}

impl<T: Eq + Hash> Recent<T> {
    fn is_new(&mut self, id: T) -> bool {
        if self.before.contains(&id) || !self.now.insert(id) {
            return false;
        }
        if self.now.len() >= RECENT {
            self.before = std::mem::take(&mut self.now);
        }
        true
    }
}

struct Writer {
    handle: NodeHandle,
    database: Database,
    waiting: Mutex<Waiting>,
    status: watch::Sender<HistoryStatus>,
}

/// A connection, and how far the operator events in the database go.
type Open = (History, BTreeMap<u64, u64>);

impl Writer {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        // Nothing that is done under the lock can leave it half done.
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn collect(
        &self,
        clock: &dyn Clock,
        mut events: broadcast::Receiver<NodeEvent>,
        mut telemetry: broadcast::Receiver<Telemetry>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            let lagged = tokio::select! {
                _ = tick.tick() => {
                    self.waiting().on_tick(clock.now());
                    continue;
                }
                event = events.recv() => match event {
                    Ok(event) => {
                        self.waiting().on_event(clock.now(), event);
                        continue;
                    }
                    Err(lagged) => lagged,
                },
                said = telemetry.recv() => match said {
                    Ok(said) => {
                        self.waiting().on_telemetry(clock.now().wall, &said);
                        continue;
                    }
                    Err(lagged) => lagged,
                },
            };
            match lagged {
                RecvError::Lagged(lost) => {
                    warn!(lost, "the history could not keep up");
                    self.waiting().lost += lost;
                }
                RecvError::Closed => return info!("the node has stopped, and its history with it"),
            }
        }
    }

    async fn write(&self) {
        let mut open = None;
        let mut problem = String::new();
        loop {
            tokio::time::sleep(EVERY).await;
            let now = match self.round(&mut open).await {
                Ok(()) => String::new(),
                Err(error) => {
                    // The next round connects again.
                    open = None;
                    error.to_string()
                }
            };
            if now != problem {
                match now.is_empty() {
                    true => info!("the history is written again"),
                    false => warn!(problem = now, "the history is not written"),
                }
                problem = now;
            }
            let waiting = self.waiting();
            let mut status = HistoryStatus {
                problem: problem.clone(),
                waiting: 0,
                lost: waiting.lost,
            };
            // What has come since does not wait: it is on its way.
            if !problem.is_empty() {
                status.waiting = waiting.len() as u64;
            }
            if !waiting.audit.saved() {
                let unsaved = "audit entries cannot be saved on this node";
                let first = Some(status.problem).filter(|problem| !problem.is_empty());
                status.problem = first.map_or(unsaved.into(), |p| format!("{p}; {unsaved}"));
            }
            drop(waiting);
            self.status.send_replace(status);
        }
    }

    /// Writes everything that there is.
    async fn round(&self, open: &mut Option<Open>) -> Result<(), DbError> {
        let (history, known) = match open {
            Some(open) => open,
            None => {
                let history = self.database.history().await?;
                let known = history.extent().await?;
                open.insert((history, known))
            }
        };
        // There may be nothing to write for a long time, and people should know all the same.
        history.answers().await?;
        // First what nobody else might have.
        loop {
            let entries = self.waiting().audit.first(EVENTS);
            if entries.is_empty() {
                break;
            }
            self.put(&entries, async |entries: &[_]| {
                history.add_audit(entries).await
            })
            .await?;
            self.waiting().audit.written(entries.len());
        }
        loop {
            let from = known.clone();
            let asked = self
                .handle
                .ask(move |core, _| core.replica().events_after(&from, EVENTS));
            // The node has stopped, and this will soon.
            let records: Vec<LogRecord> = asked.await.unwrap_or_default();
            if records.is_empty() {
                break;
            }
            self.put(&records, async |records: &[_]| {
                history.add_events(records).await
            })
            .await?;
            known.extend(extent_of(&records));
        }
        loop {
            let displays = front(&self.waiting().displays);
            if displays.is_empty() {
                break;
            }
            self.put(&displays, async |displays: &[_]| {
                history.add_displays(displays).await
            })
            .await?;
            remove(&mut self.waiting().displays, displays.last());
        }
        loop {
            let measured = front(&self.waiting().measurements);
            if measured.is_empty() {
                return Ok(());
            }
            self.put(&measured, async |measured: &[_]| {
                history.add_measurements(measured).await
            })
            .await?;
            remove(&mut self.waiting().measurements, measured.last());
        }
    }

    /// Adds entries to the database. If it cannot store one of them, it goes without that one
    /// (AC8).
    async fn put<T: std::fmt::Debug>(
        &self,
        entries: &[T],
        add: impl AsyncFn(&[T]) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let (mut rest, mut size) = (entries, entries.len());
        while !rest.is_empty() {
            let (now, later) = rest.split_at(size.clamp(1, rest.len()));
            match add(now).await {
                Ok(()) => {
                    rest = later;
                    size = now.len() * 2;
                }
                Err(error) if !error.is_about_content() => return Err(error),
                Err(_) if now.len() > 1 => size = now.len() / 2,
                Err(error) => {
                    error!(%error, entry = ?now, "the database cannot store this");
                    self.waiting().lost += 1;
                    rest = later;
                }
            }
        }
        Ok(())
    }
}

fn front<T: Clone>(waiting: &VecDeque<T>) -> Vec<T> {
    waiting.iter().take(BATCH).cloned().collect()
}

/// Takes away everything up to this one. Some may have gone in the meantime, because there was
/// no room, and this one too.
fn remove<T: PartialEq>(waiting: &mut VecDeque<T>, last: Option<&T>) {
    let found = waiting.iter().take(BATCH).position(|w| Some(w) == last);
    if let Some(found) = found {
        waiting.drain(..=found);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_core::Alarm;
    use caudalis_proto::field::{Measurement, Shown};
    use caudalis_proto::log::Overridden;

    use super::*;

    const NOW: Timestamp = Timestamp::from_millis(1_800_000_000_000);

    /// So many seconds after the machine started.
    fn at(uptime: u64) -> Now {
        Now {
            uptime: Uptime::from_millis(uptime * 1_000),
            wall: NOW + Duration::from_secs(uptime),
        }
    }

    fn waiting(test: impl FnOnce(&mut Waiting)) {
        let path = std::env::temp_dir().join(format!("caudalis-recorder-{}", random()));
        let audit = AuditFile::open(&path).unwrap();
        test(&mut Waiting::new("a1".into(), 7, audit));
        std::fs::remove_file(path).unwrap();
    }

    fn telemetry(index: u64) -> Telemetry {
        Telemetry {
            field_processor_id: "fp1".into(),
            boot: 5,
            sent_at_ms: NOW.as_millis(),
            shown: vec![Shown {
                index,
                device_id: "s1".into(),
                at_ms: NOW.as_millis(),
                ..Shown::default()
            }],
            measurements: vec![Measurement {
                station_id: "d1".into(),
                round: NOW.as_millis() / caudalis_proto::ROUND_MS + index,
                ..Measurement::default()
            }],
        }
    }

    /// AC2.
    #[test]
    fn what_happens_to_a_node_is_noted_once() {
        waiting(|waiting| {
            let overridden = Overridden {
                reason: "new rules".into(),
                corridors: vec!["north".into()],
                ..Overridden::default()
            };
            let until = at(3).uptime;
            let events = [
                NodeEvent::Authority { epoch: 4, until },
                NodeEvent::Authority { epoch: 4, until },
                NodeEvent::HandoverAsked {
                    operator: "kim".into(),
                    to: "b".into(),
                    refused: Some("no".into()),
                    overridden: Some(overridden.clone()),
                },
                NodeEvent::Ended { epoch: 4 },
                NodeEvent::Alarm(Alarm::BusLost),
                NodeEvent::RoadTaken {
                    version: 2,
                    assignment: 9,
                },
                NodeEvent::Authority { epoch: 6, until },
            ];
            for event in events {
                waiting.on_event(at(1), event);
            }
            let entries = waiting.audit.first(10);
            let indices: Vec<_> = entries.iter().map(|e| (e.start, e.index)).collect();
            assert_eq!(indices, [(7, 1), (7, 2), (7, 3), (7, 4), (7, 5), (7, 6)]);
            let what: Vec<_> = entries.into_iter().filter_map(|e| e.what).collect();
            assert_eq!(what[0], What::ControlTaken(4));
            let asked = HandoverAsked {
                operator: "kim".into(),
                to_site: "b".into(),
                refused: "no".into(),
                overridden: Some(overridden),
            };
            assert_eq!(what[1], What::HandoverAsked(asked));
            assert_eq!(what[2], What::ControlEnded(4));
            assert!(matches!(&what[3], What::Alarm(alarm) if alarm.kind == "bus_lost"));
            assert_eq!(what[5], What::ControlTaken(6));
        });
    }

    /// AC2: a node that is cut off says when it stopped commanding, not when it learned of it.
    #[test]
    fn control_ends_when_it_is_not_renewed() {
        waiting(|waiting| {
            let renewed = |until| NodeEvent::Authority {
                epoch: 4,
                until: at(until).uptime,
            };
            waiting.on_event(at(1), renewed(3));
            waiting.on_tick(at(3));
            // This one was late.
            waiting.on_event(at(3), renewed(6));
            waiting.on_tick(at(6));
            waiting.on_tick(at(20));
            waiting.on_event(at(30), NodeEvent::Ended { epoch: 4 });
            // It got it back.
            waiting.on_event(at(31), renewed(33));
            waiting.on_event(at(32), NodeEvent::Ended { epoch: 4 });
            let entries = waiting.audit.first(10).into_iter();
            let entries = entries.map(|entry| (entry.at_ms, entry.what.unwrap()));
            let (taken, ended) = (What::ControlTaken(4), What::ControlEnded(4));
            let expected = [
                (1, taken.clone()),
                (6, ended.clone()),
                (31, taken),
                (32, ended),
            ];
            let expected = expected.map(|(s, what)| (at(s).wall.as_millis(), what));
            assert_eq!(entries.collect::<Vec<_>>(), expected);
        });
    }

    /// AC5: neither the same twice nor more than there is room for.
    #[test]
    fn telemetry_waits_within_limits() {
        waiting(|waiting| {
            for index in [1, 2, 1, 2, 3, 4] {
                waiting.on_telemetry(NOW, &telemetry(index));
            }
            assert_eq!((waiting.displays.len(), waiting.measurements.len()), (4, 4));
            // A clock that is far ahead.
            let mut wrong = telemetry(5);
            wrong.measurements[0].round += 1_000_000;
            waiting.on_telemetry(NOW, &wrong);
            assert_eq!((waiting.measurements.len(), waiting.lost), (4, 1));
            waiting.limit(2, 1);
            let left: Vec<_> = waiting.displays.iter().map(|d| d.index).collect();
            assert_eq!((left, waiting.lost), (vec![4, 5], 1 + 3 + 3));
        });
    }

    #[test]
    fn only_what_was_written_goes() {
        let mut waiting: VecDeque<_> = (0..10).collect();
        let batch = front(&waiting);
        // Meanwhile the first ones went, and new ones came.
        waiting.drain(..4);
        waiting.extend(10..12);
        remove(&mut waiting, batch.last());
        assert_eq!(waiting, [10, 11]);
        let batch = front(&waiting);
        waiting = (12..14).collect();
        remove(&mut waiting, batch.last());
        assert_eq!(waiting, [12, 13]);
    }

    #[test]
    fn a_recent_one_is_known() {
        let mut recent = Recent::default();
        assert!((0..RECENT + 10).all(|id| recent.is_new(id)));
        assert!((10..RECENT + 10).all(|id| !recent.is_new(id)));
        assert!(recent.now.len() + recent.before.len() <= 2 * RECENT);
    }
}
