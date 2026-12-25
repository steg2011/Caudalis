//! `just storm`: thousands of field processors lose both sites at once and come back (spec 018).
//!
//! Prints what it measures, and fails if control was interrupted by it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_integration::{CROWD, Change, Crowd, Event, Lab, NODES, run_crowd};
use caudalis_proto::{DeviceId, Uptime};

/// How long the ways are cut: longer than a session lives, and shorter than any hold time.
const OUTAGE: Duration = Duration::from_secs(5);
/// How long the canary may be without commands once it is connected again (INV-26).
const LIMIT: Duration = Duration::from_secs(5);
/// How long everybody may take to connect.
const LONGEST: Duration = Duration::from_secs(120);
/// How long to look on, before and after.
const WATCH: Duration = Duration::from_secs(10);

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match words.split_first() {
        Some((first, rest)) if first == "crowd" => run_crowd(rest),
        Some((count, sites)) if sites.len() <= 1 => {
            let both = sites.first().is_some_and(|sites| sites == "both");
            storm(count.parse().expect("how many field processors"), both);
        }
        _ => panic!("caudalis-storm FIELDS [one|both]"),
    }
}

/// What the watch over the nodes saw.
#[derive(Clone, Default)]
struct Seen {
    /// The longest that a node took to answer a question put to its core.
    answer: BTreeMap<&'static str, Duration>,
    /// When a node was not ready.
    not_ready: Vec<(Uptime, &'static str)>,
}

/// All of them have a session with the site in control, or with both. The sites share no server, so one
/// site has as much to do either way, and both take twice the machine.
fn storm(count: usize, both: bool) {
    let lab = Lab::with_crowd(count);
    lab.start_nodes();
    lab.start_fields();
    lab.wait_until("a node is in control", LIMIT * 4, || lab.holder().is_some());
    lab.wait_until_connected();
    lab.wait_until_equal();

    let begun = lab.record.now();
    let holder = lab.holder().expect("a node is in control");
    let sites = if both {
        vec!["a", "b"]
    } else {
        vec![&holder[..1]]
    };
    let mut crowd = Crowd::start(count, &sites, &lab.pki, &lab.bus_servers());
    let all = sites.len() * count;
    wait_for_all(&lab, &crowd, all);
    println!(
        "{count} field processors connect to {sites:?}: {}",
        times(&crowd.changes(), begun)
    );
    std::thread::sleep(WATCH);

    let canary = DeviceId::new("speed1");
    let operators = lab.operate(canary.as_str(), Duration::from_millis(50));
    let seen = Arc::new(Mutex::new(Seen::default()));
    let watching = Arc::new(AtomicBool::new(true));
    std::thread::scope(|scope| {
        scope.spawn(|| watch(&lab, &seen, &watching));
        let quiet = lab.record.now();
        std::thread::sleep(WATCH);
        let cut = lab.record.now();
        report(&lab, "before", &canary, quiet, cut, &seen);
        let holder = lab.record.holders().last().cloned();

        let fields = lab.field_names();
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        crowd.cut();
        lab.links.set_cut(&fields, &NODES, true);
        std::thread::sleep(OUTAGE);
        let gone = up(&crowd.changes());
        assert_eq!(gone, 0, "everybody has lost both sites");
        *seen.lock().unwrap() = Seen::default();

        let back = lab.record.now();
        crowd.mend();
        lab.links.close(&fields, &NODES);
        wait_for_all(&lab, &crowd, all);
        let since = crowd.changes();
        let since: Vec<_> = since.into_iter().filter(|c| c.at >= back).collect();
        println!("after an outage of {OUTAGE:?}: {}", times(&since, back));
        let lost = since.iter().filter(|change| !change.up).count();
        println!("sessions lost again on the way: {lost}");
        std::thread::sleep(WATCH);
        assert_eq!(up(&crowd.changes()), all, "everybody stays");

        // INV-26, from when the canary has a session again.
        let session = lab.record.entries().into_iter().find(|entry| {
            let Event::Note(note) = &entry.event else {
                return false;
            };
            entry.at >= back && note.contains("Session") && note.ends_with("true)")
        });
        let connected = session.expect("the canary is back").at;
        println!("the canary is back after {:?}", connected.since(back));
        let now = lab.record.now();
        let interrupted = report(&lab, "in the storm", &canary, connected, now, &seen);
        watching.store(false, Ordering::Relaxed);
        assert!(interrupted < LIMIT, "{interrupted:?}");
        assert_eq!(lab.record.holders().last().cloned(), holder);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.not_ready, [], "every node stays ready");
    });
    drop(operators);
    drop(crowd);
    assert_eq!(lab.record.check(), Vec::<String>::new());
    println!("{CROWD}: control was kept, and every node stayed ready");
}

/// Waits until so many sessions are up, and says now and then how many are.
fn wait_for_all(lab: &Lab, crowd: &Crowd, all: usize) {
    let begun = lab.record.now();
    let mut told = begun;
    loop {
        let changes = crowd.changes();
        let (up, now) = (up(&changes), lab.record.now());
        if up == all {
            return;
        }
        if now.since(told) >= Duration::from_secs(5) {
            told = now;
            let lost = changes.iter().filter(|change| !change.up).count();
            println!(
                "  after {:?}: {up} of {all} sessions, {lost} lost",
                now.since(begun)
            );
        }
        assert!(now.since(begun) < LONGEST, "{up} of {all} sessions");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Asks every node again and again how it is.
fn watch(lab: &Lab, seen: &Mutex<Seen>, watching: &AtomicBool) {
    std::thread::scope(|scope| {
        for node in NODES {
            scope.spawn(move || {
                let handle = lab.node(node).unwrap();
                while watching.load(Ordering::Relaxed) {
                    let asked = lab.record.now();
                    let ready = handle.ask(|core, _| core.replica().ready());
                    let ready = lab.runtime.block_on(ready).unwrap();
                    let now = lab.record.now();
                    let mut seen = seen.lock().unwrap();
                    let longest = seen.answer.entry(node).or_default();
                    *longest = now.since(asked).max(*longest);
                    if !ready {
                        seen.not_ready.push((now, node));
                    }
                    drop(seen);
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        }
    });
}

fn report(
    lab: &Lab,
    when: &str,
    canary: &DeviceId,
    from: Uptime,
    to: Uptime,
    seen: &Mutex<Seen>,
) -> Duration {
    let interrupted = lab.record.interruption(canary, from, to);
    let answer = &seen.lock().unwrap().answer;
    println!("{when}: the canary had to wait {interrupted:?}, and a question to a node {answer:?}");
    interrupted
}

/// How many sessions there are.
fn up(changes: &[Change]) -> usize {
    let mut sessions = BTreeMap::new();
    for change in changes {
        sessions.insert((change.field, change.site), change.up);
    }
    sessions.values().filter(|up| **up).count()
}

/// How long sessions took to begin.
fn times(changes: &[Change], from: Uptime) -> String {
    let begun = changes.iter().filter(|change| change.up);
    let mut begun: Vec<_> = begun.map(|change| change.at.since(from)).collect();
    begun.sort();
    let part = |percent: usize| begun[(begun.len() - 1) * percent / 100];
    format!(
        "half after {:?}, 99 of 100 after {:?}, all after {:?}",
        part(50),
        part(99),
        part(100)
    )
}
