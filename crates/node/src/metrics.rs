use std::collections::BTreeMap;

use caudalis_core::{Alarm, Tally};
use caudalis_host::{Metrics, Times};
use caudalis_proto::{Now, Uptime};

use crate::Core;

/// What only the program itself sees, and nobody else counts.
#[derive(Debug, Default)]
pub(crate) struct Counts {
    /// Of the tenures that have ended.
    pub ended: Tally,
    /// From the issue of a command to the answer.
    pub took: Times,
    /// By kind.
    pub alarms: BTreeMap<&'static str, u64>,
    ticked_at: Option<Uptime>,
    /// Between two rounds of the loop.
    gaps: Times,
}

impl Counts {
    /// The loop has come round.
    pub fn ticked(&mut self, now: Uptime) {
        if let Some(before) = self.ticked_at.replace(now) {
            self.gaps.add(now.since(before));
        }
    }
}

/// Everything about a node (spec 016, AC2 and AC3). `fields` says how many field processors there
/// are, and how many are connected here.
pub(crate) fn page(
    counts: &Counts,
    now: Now,
    core: &Core,
    (fields, connected): (usize, usize),
) -> Metrics {
    let mut page = Metrics::default();
    let count = |number: usize| u64::try_from(number).unwrap_or(u64::MAX);
    let (commander, replica) = (core.commander(), core.replica());
    let (node, site) = (replica.node().as_str(), commander.lease().site().as_str());
    let about = [("node", node), ("site", site), ("release", core.release())];
    page.gauge("caudalis_info", "Always 1. What this program is.")
        .add(&about, 1);
    page.times(
        "caudalis_loop_gap_seconds",
        "How long the loop took to come round, each time. It should be 0.02.",
        &counts.gaps,
    );

    let epoch = commander.authority(now.uptime);
    page.gauge("caudalis_in_control", "Whether this node has control.")
        .yes(&[], epoch.is_some());
    page.gauge("caudalis_epoch", "The epoch under which it commands, or 0.")
        .add(&[], epoch.unwrap_or(0));
    let until = commander.lease().fence_at().unwrap_or_default();
    page.gauge(
        "caudalis_control_left_seconds",
        "How long it may still command if the lease is not renewed.",
    )
    .time(&[], until.since(now.uptime));

    let mut tally = counts.ended;
    if let Some(desk) = commander.desk() {
        tally += desk.tally();
    }
    page.counter(
        "caudalis_commands_total",
        "Commands that this node has sent, and what became of each as far as the first answer told. \
         Without probes.",
    )
    .add(&[("result", "issued")], tally.issued)
    .add(&[("result", "applied")], tally.applied)
    .add(&[("result", "refused")], tally.refused)
    .add(&[("result", "unconfirmed")], tally.unconfirmed);
    page.times(
        "caudalis_command_seconds",
        "From the issue of a command to the first answer.",
        &counts.took,
    );
    let mut alarms = page.counter(
        "caudalis_alarms_total",
        "What operators were told, by kind.",
    );
    for kind in Alarm::KINDS {
        let count = counts.alarms.get(kind).copied();
        alarms.add(&[("kind", kind)], count.unwrap_or(0));
    }

    page.gauge(
        "caudalis_field_processors",
        "Field processors on the road, and those with a session at this node. Each has one with one \
         node of each site.",
    )
    .add(&[("state", "known")], count(fields))
    .add(&[("state", "connected")], count(connected));
    let live = core.live();
    let [mut all, mut silent, mut faulty, mut maintained] = [0; 4];
    for sign in core.road().signs() {
        let report = live.device(sign);
        let slots = report.and_then(|report| report.slots.as_ref());
        all += 1;
        silent += u64::from(!live.heard(now.uptime, sign));
        faulty += u64::from(report.is_some_and(|report| report.faulty));
        maintained += u64::from(slots.is_some_and(|s| s.local_maintenance.is_some()));
    }
    page.gauge(
        "caudalis_signs",
        "Signs on the road, those that nobody has reported on lately, those that are dark or do not \
         answer, and those in the hands of somebody at the cabinet.",
    )
    .add(&[("state", "known")], all)
    .add(&[("state", "silent")], silent)
    .add(&[("state", "faulty")], faulty)
    .add(&[("state", "maintenance")], maintained);
    page.gauge("caudalis_plans", "Response plans on the road.")
        .add(&[], count(core.active_plans(now.uptime).len()));

    let mut events = page.gauge(
        "caudalis_log_events",
        "Operator events in the log of each node, as far as this node has heard.",
    );
    events.add(&[("node", node)], replica.extent().count());
    for (peer, _, extent) in replica.peers(now.uptime) {
        events.add(&[("node", peer.as_str())], extent.count());
    }
    let mut heard = page.gauge(
        "caudalis_node_silent_seconds",
        "How long ago each other node was heard. It should be below 1. Absent if never.",
    );
    for (peer, ago, _) in replica.peers(now.uptime) {
        if let Some(ago) = ago {
            heard.time(&[("node", peer.as_str())], ago);
        }
    }
    page.gauge(
        "caudalis_log_behind_seconds",
        "For how long this node has lacked an event that another one has.",
    )
    .time(&[], replica.behind(now.uptime));

    let releases: Vec<_> = core.shadow_releases().collect();
    let shadows = releases.iter().map(|r| (*r, core.shadow_counts(r)));
    let shadows: Vec<_> = shadows.collect();
    let mut steps = page.gauge(
        "caudalis_shadow_steps",
        "Steps of the algorithms compared with a node in control, by its release, as the gate for \
         upgrades counts them. Those agreed count for each corridor on its own.",
    );
    for (release, counts) in &shadows {
        for (result, value) in [
            ("compared", counts.compared),
            ("agreed", counts.agreed),
            ("quiet", counts.quiet),
            ("mismatched", counts.mismatched),
        ] {
            steps.add(&[("release", *release), ("result", result)], value);
        }
    }
    let mut apart = page.gauge(
        "caudalis_shadow_apart",
        "Whether control would change what the algorithms set if it came here now.",
    );
    for (release, counts) in &shadows {
        apart.yes(&[("release", *release)], counts.apart);
    }

    let road = core.road_source();
    page.gauge("caudalis_road_version", "The version of the road.")
        .add(&[], core.road().version);
    page.gauge(
        "caudalis_road_refused",
        "Whether this node cannot run the version that it should.",
    )
    .yes(&[], road.missed.is_some() && !road.waits);
    page.gauge(
        "caudalis_road_waits",
        "Whether another version is staged here, for when the other site has control.",
    )
    .yes(&[], road.waits);
    page
}
