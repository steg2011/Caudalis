//! Spec 012: the history in a real TimescaleDB.
#![allow(clippy::unwrap_used)]

use std::ops::Range;

use caudalis_db::{DbError, Display, History, Station, extent_of};
use caudalis_integration::DatabaseServer;
use caudalis_proto::log::event::Change;
use caudalis_proto::log::{AuditEntry, Deletion, Event, LogRecord, audit_entry::What};
use caudalis_proto::{EventId, Message, Timestamp};

const DAY: u64 = 86_400_000;

fn event(epoch: u64, index: u64, operator: &str, at_ms: u64) -> LogRecord {
    let event = Event {
        entity_id: format!("{epoch}-{index}"),
        operator: operator.into(),
        at_ms,
        change: Some(Change::Deletion(Deletion::default())),
        ..Event::default()
    };
    LogRecord {
        id: Some(EventId { epoch, index }.into()),
        event: event.encode_to_vec().into(),
    }
}

fn audit(index: u64, at_ms: u64) -> AuditEntry {
    AuditEntry {
        node: "a1".into(),
        start: u64::MAX >> 1,
        index,
        at_ms,
        what: Some(What::ControlTaken(index)),
    }
}

fn display(index: u64, at_ms: u64) -> Display {
    Display {
        field_processor: "fp1".into(),
        boot: u64::MAX,
        index,
        at_ms,
        clock_right: true,
        device: "s1".into(),
        value: Some(format!("speed {index}")),
        faulty: false,
        slot: "operator".into(),
        plan: String::new(),
        epoch: 1,
        sequence: index,
    }
}

fn station(at_ms: u64) -> Station {
    Station {
        station: "d1".into(),
        at_ms,
        vehicles: u32::MAX,
        speed_kmh: 90,
        occupancy_permille: 100,
    }
}

async fn count(history: &History, time: &Range<Timestamp>) -> [usize; 4] {
    [
        history.events(time).await.unwrap().len(),
        history.audit(time).await.unwrap().len(),
        history.displays("s1", time).await.unwrap().len(),
        history.measurements("d1", time).await.unwrap().len(),
    ]
}

/// AC1, AC4, AC7 and AC8.
#[tokio::test(flavor = "multi_thread")]
async fn a_history_is_only_added_to() {
    let server = tokio::task::spawn_blocking(DatabaseServer::new)
        .await
        .unwrap();
    let [admin, node] = server.history();
    let mut keeper = admin.history().await.unwrap();
    assert!(keeper.migrate().await.unwrap() > 0);
    assert_eq!(keeper.migrate().await.unwrap(), 0);
    let now = keeper.moment("now").await.unwrap().as_millis();
    let time = Timestamp::from_millis(now - 10 * DAY)..Timestamp::from_millis(now + DAY);

    // Two nodes write the same, at the same time and in pieces of different sizes.
    let events: Vec<_> = (1..=2_000).map(|i| event(1, i, "kim", now - i)).collect();
    let audits: Vec<_> = (1..=2_000).map(|i| audit(i, now - i)).collect();
    let displays: Vec<_> = (1..=2_000).map(|i| display(i, now - 5_000 + i)).collect();
    let stations: Vec<_> = (1..=2_000).map(|i| station(now - i * 10_000)).collect();
    let writers = [300, 700, 2_000].map(|piece| {
        let node = node.clone();
        let (events, audits) = (events.clone(), audits.clone());
        let (displays, stations) = (displays.clone(), stations.clone());
        tokio::spawn(async move {
            let history = node.history().await.unwrap();
            for events in events.chunks(piece) {
                history.add_events(events).await.unwrap();
            }
            for audits in audits.chunks(piece) {
                history.add_audit(audits).await.unwrap();
            }
            for displays in displays.chunks(piece) {
                history.add_displays(displays).await.unwrap();
            }
            for stations in stations.chunks(piece) {
                history.add_measurements(stations).await.unwrap();
            }
        })
    });
    for writer in writers {
        writer.await.unwrap();
    }
    let history = node.history().await.unwrap();
    assert_eq!(count(&history, &time).await, [2_000; 4]);
    assert_eq!(history.extent().await.unwrap(), extent_of(&events));
    let mut read = history.events(&time).await.unwrap();
    read.sort_by_key(|event| event.id);
    let same = |(read, event): (&caudalis_db::Logged, &LogRecord)| read.event == event.event;
    assert!(read.iter().zip(&events).all(same));
    assert_eq!(history.displays("s1", &time).await.unwrap(), displays);
    assert_eq!(history.audit(&time).await.unwrap().last(), Some(&audits[0]));
    // Spec 014, A9: only starts and takeovers, oldest first.
    let mut ended = audit(9_999, now);
    ended.what = Some(What::ControlEnded(1));
    history.add_audit(&[ended]).await.unwrap();
    let takeovers = history.takeovers(Timestamp::from_millis(now)).await;
    assert!(takeovers.unwrap().iter().eq(audits.iter().rev()));
    // What it showed when the time began comes first.
    let from = Timestamp::from_millis(now - 5_000 + 1_000);
    let part = history.displays("s1", &(from..time.end)).await.unwrap();
    assert_eq!((part[0].index, part.len()), (999, 1_002));

    // AC8: things that Postgres knows no way to store.
    let strange = [
        event(2, 1, "k\0im", now),
        event(2, 2, "kim", 0),
        event(2, 3, "kim", u64::MAX),
        LogRecord {
            id: Some(EventId { epoch: 2, index: 4 }.into()),
            event: vec![0xff, 0, 1].into(),
        },
        event(u64::MAX, 1, "kim", now),
    ];
    history.add_events(&strange).await.unwrap();
    assert_eq!(history.extent().await.unwrap(), {
        let mut extent = extent_of(&events);
        extent.extend(extent_of(&strange));
        extent
    });
    let found = history.events(&time).await.unwrap();
    assert!(
        strange
            .iter()
            .all(|s| found.iter().any(|f| f.event == s.event))
    );
    let mut strange = display(1, now);
    (strange.device, strange.value) = ("s\0".into(), Some("text \"\0\"".into()));
    strange.boot = 1;
    history.add_displays(&[strange]).await.unwrap();
    history.add_audit(&[audit(5_000, u64::MAX)]).await.unwrap();

    // AC7.
    drop(history);
    for table in ["operator_event", "audit_entry", "sign_display"] {
        for change in [
            format!("UPDATE {table} SET at = now()"),
            format!("DELETE FROM {table}"),
            format!("TRUNCATE {table}"),
        ] {
            // Not even the superuser.
            let error = server.sql_in("caudalis_history", &change).unwrap_err();
            assert!(error.contains("never changed"), "{change}: {error}");
            let as_node = format!("SET ROLE caudalis_node; {change}");
            let error = server.sql_in("caudalis_history", &as_node).unwrap_err();
            assert!(error.contains("permission denied"), "{change}: {error}");
        }
    }
    // TimescaleDB keeps the rows in tables of their own.
    let delete = "DO $$ DECLARE chunk regclass; BEGIN
        SELECT show_chunks('sign_display') INTO chunk LIMIT 1;
        EXECUTE format('DELETE FROM %s', chunk); END $$";
    let error = server.sql_in("caudalis_history", delete).unwrap_err();
    assert!(error.contains("never changed"), "{error}");
    let delete = "SET ROLE caudalis_node; DELETE FROM measurement";
    let error = server.sql_in("caudalis_history", delete).unwrap_err();
    assert!(error.contains("permission denied"), "{error}");
    let mut history = node.history().await.unwrap();
    assert!(matches!(history.keep(1).await, Err(DbError::Postgres(_))));
    assert!(history.migrate().await.is_err());
}

/// AC4: old measurements go, and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn only_old_measurements_go() {
    let server = tokio::task::spawn_blocking(DatabaseServer::new)
        .await
        .unwrap();
    let [admin, node] = server.history();
    let mut keeper = admin.history().await.unwrap();
    keeper.migrate().await.unwrap();
    let now = keeper.moment("now").await.unwrap().as_millis();
    let history = node.history().await.unwrap();
    let old = [now - 300 * DAY, now - 40 * DAY, now - 20 * DAY, now];
    let stations: Vec<_> = old.map(station).into();
    let displays: Vec<_> = (1..).zip(old).map(|(i, at)| display(i, at)).collect();
    let events: Vec<_> = (1..)
        .zip(old)
        .map(|(i, at)| event(1, i, "kim", at))
        .collect();
    let audits: Vec<_> = (1..).zip(old).map(|(i, at)| audit(i, at)).collect();
    history.add_measurements(&stations).await.unwrap();
    history.add_displays(&displays).await.unwrap();
    history.add_events(&events).await.unwrap();
    history.add_audit(&audits).await.unwrap();
    let all = Timestamp::from_millis(now - 400 * DAY)..Timestamp::from_millis(now + DAY);
    assert_eq!(count(&history, &all).await, [4; 4]);

    // What the database does by itself once a day.
    let jobs = "SELECT format('CALL run_job(%s);', job_id) FROM timescaledb_information.jobs
        WHERE hypertable_name IS NOT NULL ORDER BY proc_name DESC";
    let run = || {
        let calls = server.sql_in("caudalis_history", jobs).unwrap();
        assert_eq!(calls.lines().count(), 2, "{calls}");
        for call in calls.lines() {
            server.sql_in("caudalis_history", call).unwrap();
        }
    };
    run();
    assert_eq!(count(&history, &all).await, [4, 4, 4, 3]);
    // Those that are left may be compressed. They are still there once, also if they come again.
    let compressed = "SELECT count(*) FROM timescaledb_information.chunks WHERE is_compressed";
    let compressed = server.sql_in("caudalis_history", compressed).unwrap();
    assert_eq!(compressed.trim(), "2");
    history.add_measurements(&stations[1..]).await.unwrap();
    let late = station(old[2] + 10_000);
    history.add_measurements(&[late]).await.unwrap();
    assert_eq!(count(&history, &all).await, [4, 4, 4, 4]);
    keeper.keep(30).await.unwrap();
    keeper.keep(30).await.unwrap();
    run();
    assert_eq!(count(&history, &all).await, [4, 4, 4, 3]);
}
