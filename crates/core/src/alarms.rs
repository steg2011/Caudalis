use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::Duration;

use caudalis_proto::alarm::{Acknowledgement, Alarm, Priority};
use caudalis_proto::{Now, Timestamp, Uptime};

/// Something must have been right for so long before its alarm ends (spec 044, A7).
const CALM: Duration = Duration::from_secs(3);
/// How many alarms that have ended wait to be acknowledged (spec 044, A8).
const WAITING: usize = 500;
/// How long an alarm that is over and acknowledged is remembered, so that a node that has not heard of that
/// does not bring it back.
const REMEMBERED: Duration = Duration::from_secs(600);

/// The kinds of what is wrong for as long as it is so. Two more are also among [`KINDS`](crate::Alarm::KINDS):
/// `road_refused` and `no_holder`.
pub const STANDING_KINDS: [&str; 16] = [
    "no_control",
    "node_silent",
    "field_silent",
    "plan_incomplete",
    "plan_left",
    "sign_dark",
    "sign_silent",
    "sign_refuses",
    "sign_unknown",
    "sign_in_hand",
    "signs_moved",
    "camera_sees",
    "congestion",
    "cameras_silent",
    "camera_off",
    "loops_silent",
];

/// Something that is wrong now, as a node sees it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wrong {
    /// What it is. Its times and who acknowledged it are for [`AlarmList`] to fill in.
    pub alarm: Alarm,
    /// How long it must have been so before an operator is told.
    pub after: Duration,
}

/// An alarm, and what only this node knows of it.
#[derive(Clone, Debug)]
struct Entry {
    alarm: Alarm,
    /// Since when it has not been so any more.
    calm_since: Option<Uptime>,
    /// This node has not seen it end. So it may have begun, and been acknowledged, before this node looked.
    first: bool,
}

impl Entry {
    fn stands(&self) -> bool {
        self.alarm.ended_ms == 0
    }

    fn acknowledged(&self) -> bool {
        self.alarm.acknowledged.is_some()
    }

    /// Takes over what somebody has acknowledged, unless it has begun again since.
    fn acknowledge(&mut self, by: &Acknowledgement) -> bool {
        let newer = !self.acknowledged() && by.at_ms >= self.alarm.since_ms;
        if newer {
            self.alarm.acknowledged = Some(by.clone());
            self.alarm.times = 1;
        }
        newer
    }

    /// It is so again.
    fn again(&mut self, now: Timestamp) {
        let times = if self.acknowledged() {
            0
        } else {
            self.alarm.times
        };
        self.alarm.times = times.saturating_add(1);
        self.alarm.acknowledged = None;
        self.first = false;
        self.alarm.since_ms = now.as_millis();
    }
}

/// What is wrong now, and what was and no operator has acknowledged (spec 044).
#[derive(Clone, Debug, Default)]
pub struct AlarmList {
    entries: BTreeMap<String, Entry>,
    /// What is wrong, but not yet for long enough, and since when.
    soon: BTreeMap<String, Uptime>,
}

impl AlarmList {
    /// Everything that an operator should see, the most urgent first, and of those the newest.
    pub fn shown(&self) -> Vec<&Alarm> {
        let entries = self.entries.values();
        let shown = entries.filter(|entry| entry.stands() || !entry.acknowledged());
        let mut shown: Vec<_> = shown.map(|entry| &entry.alarm).collect();
        shown.sort_by_key(|alarm| (alarm.priority, Reverse(alarm.since_ms), &alarm.key));
        shown
    }

    /// Everything, for the other nodes.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Alarm> {
        self.entries.values().map(|entry| &entry.alarm)
    }

    /// Takes everything that is wrong now. What is not among it any more ends. Returns what has begun and what has
    /// ended.
    pub(crate) fn look(&mut self, now: Now, wrong: Vec<Wrong>) -> Vec<Alarm> {
        let mut news = Vec::new();
        let mut soon = BTreeMap::new();
        let mut present = BTreeMap::new();
        for Wrong { alarm, after } in wrong {
            let key = alarm.key.clone();
            if !self.entries.get(&key).is_some_and(Entry::stands) {
                let since = *self.soon.get(&key).unwrap_or(&now.uptime);
                if now.uptime.since(since) < after {
                    soon.insert(key, since);
                    continue;
                }
            }
            present.insert(key, alarm);
        }
        self.soon = soon;
        for (key, entry) in self.entries.iter_mut().filter(|(_, entry)| entry.stands()) {
            if present.contains_key(key) {
                entry.calm_since = None;
            } else if now
                .uptime
                .since(*entry.calm_since.get_or_insert(now.uptime))
                >= CALM
            {
                entry.alarm.ended_ms = now.wall.as_millis();
                news.push(entry.alarm.clone());
            }
        }
        for (key, alarm) in present {
            let began = Alarm {
                since_ms: now.wall.as_millis(),
                times: 1,
                ..alarm.clone()
            };
            let before = self.entries.get(&key).is_some_and(Entry::stands);
            let entry = self.entries.entry(key).or_insert_with(|| Entry {
                alarm: began,
                calm_since: None,
                first: true,
            });
            if !entry.stands() {
                entry.again(now.wall);
                (entry.alarm.ended_ms, entry.calm_since) = (0, None);
            }
            entry.alarm = Alarm {
                since_ms: entry.alarm.since_ms,
                times: entry.alarm.times,
                acknowledged: entry.alarm.acknowledged.take(),
                ended_ms: 0,
                ..alarm
            };
            if !before {
                news.push(entry.alarm.clone());
            }
        }
        self.tidy(now.wall);
        news
    }

    /// Something has happened, and nothing stands.
    pub(crate) fn happened(&mut self, now: Timestamp, alarm: Alarm) {
        let ended_ms = now.as_millis();
        if let Some(entry) = self.entries.get_mut(&alarm.key) {
            entry.again(now);
            entry.alarm = Alarm {
                since_ms: entry.alarm.since_ms,
                times: entry.alarm.times,
                ended_ms,
                acknowledged: None,
                ..alarm
            };
            return;
        }
        let key = alarm.key.clone();
        let alarm = Alarm {
            since_ms: ended_ms,
            ended_ms,
            times: 1,
            ..alarm
        };
        let (calm_since, first) = (None, false);
        let entry = Entry {
            alarm,
            calm_since,
            first,
        };
        self.entries.insert(key, entry);
    }

    /// An operator has seen these. Returns those that waited for it.
    pub(crate) fn acknowledge(
        &mut self,
        now: Timestamp,
        operator: &str,
        keys: &[String],
    ) -> Vec<Alarm> {
        let mut seen = Vec::new();
        for key in keys {
            let Some(entry) = self.entries.get_mut(key) else {
                continue;
            };
            // The clock of the node that noticed it may be ahead.
            let by = Acknowledgement {
                operator: operator.to_owned(),
                at_ms: now.as_millis().max(entry.alarm.since_ms),
            };
            if entry.acknowledge(&by) {
                seen.push(entry.alarm.clone());
            }
        }
        seen
    }

    /// Takes the list of another node: who has acknowledged what, and what has ended there that this node
    /// never saw. What stands, each node knows by itself.
    pub(crate) fn hear(&mut self, now: Timestamp, alarms: &[Alarm]) {
        for heard in alarms {
            match self.entries.get_mut(&heard.key) {
                Some(entry) => {
                    if !entry.stands()
                        && heard.ended_ms != 0
                        && heard.since_ms > entry.alarm.since_ms
                    {
                        // It has happened again, and only the other saw it.
                        entry.alarm = heard.clone();
                    }
                    if entry.first && entry.stands() && heard.ended_ms == 0 {
                        // It has stood since the first of them noticed.
                        entry.alarm.since_ms = entry.alarm.since_ms.min(heard.since_ms);
                    }
                    if let Some(by) = &heard.acknowledged {
                        entry.acknowledge(by);
                    }
                }
                None if heard.ended_ms != 0 && !forgotten(now, heard) => {
                    let alarm = heard.clone();
                    let entry = Entry {
                        alarm,
                        calm_since: None,
                        first: false,
                    };
                    self.entries.insert(heard.key.clone(), entry);
                }
                None => {}
            }
        }
        self.tidy(now);
    }

    fn tidy(&mut self, now: Timestamp) {
        self.entries
            .retain(|_, entry| !forgotten(now, &entry.alarm));
        let entries = self.entries.values();
        let waiting = entries.filter(|entry| !entry.stands() && !entry.acknowledged());
        let mut waiting: Vec<_> = waiting
            .map(|entry| {
                let alarm = &entry.alarm;
                (Reverse(alarm.priority), alarm.ended_ms, alarm.key.clone())
            })
            .collect();
        let surplus = waiting.len().saturating_sub(WAITING);
        waiting.sort();
        for (.., key) in waiting.into_iter().take(surplus) {
            self.entries.remove(&key);
        }
    }
}

/// It is over, acknowledged, and long enough ago.
fn forgotten(now: Timestamp, alarm: &Alarm) -> bool {
    let acknowledged = alarm.acknowledged.as_ref().map(|by| by.at_ms);
    acknowledged.is_some_and(|at_ms| {
        let over = Timestamp::from_millis(at_ms.max(alarm.ended_ms));
        alarm.ended_ms != 0 && now.since(over) >= REMEMBERED
    })
}

/// An alarm without its times.
pub(crate) fn alarm(
    kind: &str,
    subject: &str,
    priority: Priority,
    detail: impl Into<String>,
) -> Alarm {
    Alarm {
        key: format!("{kind}/{subject}"),
        kind: kind.to_owned(),
        priority: priority.into(),
        detail: detail.into(),
        ..Alarm::default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> Now {
        Now {
            wall: Timestamp::from_millis(1_000_000 + seconds * 1_000),
            uptime: Uptime::from_millis(seconds * 1_000),
        }
    }

    fn dark(sign: &str) -> Wrong {
        Wrong {
            alarm: alarm("sign_dark", sign, Priority::Medium, "dark"),
            after: Duration::from_secs(2),
        }
    }

    /// Looks every second, and sees the same each time.
    fn watch(list: &mut AlarmList, seconds: std::ops::Range<u64>, wrong: &[Wrong]) {
        for second in seconds {
            list.look(at(second), wrong.to_vec());
        }
    }

    fn keys(list: &AlarmList) -> Vec<(&str, bool, u32)> {
        let shown = list.shown().into_iter();
        shown
            .map(|a| (a.key.as_str(), a.ended_ms == 0, a.times))
            .collect()
    }

    #[test]
    fn it_stands_while_it_is_so_and_stays_until_somebody_has_seen_it() {
        let mut list = AlarmList::default();
        watch(&mut list, 0..2, &[dark("s1")]);
        assert_eq!(keys(&list), [], "not for long enough");
        watch(&mut list, 2..3, &[dark("s1")]);
        assert_eq!(keys(&list), [("sign_dark/s1", true, 1)]);
        // A moment of calm does not end it.
        watch(&mut list, 3..5, &[]);
        watch(&mut list, 5..6, &[dark("s1")]);
        assert_eq!(keys(&list), [("sign_dark/s1", true, 1)]);
        watch(&mut list, 6..10, &[]);
        assert_eq!(keys(&list), [("sign_dark/s1", false, 1)]);
        // It comes back before anybody has looked.
        watch(&mut list, 10..13, &[dark("s1")]);
        assert_eq!(keys(&list), [("sign_dark/s1", true, 2)]);
        let key = ["sign_dark/s1".to_owned()];
        assert_eq!(list.acknowledge(at(13).wall, "kim", &key).len(), 1);
        assert_eq!(list.acknowledge(at(13).wall, "lee", &key).len(), 0);
        assert_eq!(
            list.shown()[0].acknowledged.as_ref().unwrap().operator,
            "kim"
        );
        watch(&mut list, 13..17, &[]);
        assert_eq!(keys(&list), [], "over, and seen");
        // Now it is another one.
        watch(&mut list, 17..20, &[dark("s1")]);
        assert_eq!(keys(&list), [("sign_dark/s1", true, 1)]);
        assert_eq!(list.shown()[0].acknowledged, None);
    }

    #[test]
    fn nodes_tell_each_other_what_was_seen() {
        let (mut a, mut b) = (AlarmList::default(), AlarmList::default());
        watch(&mut a, 0..5, &[dark("s1")]);
        watch(&mut b, 3..8, &[dark("s1")]);
        a.happened(at(5).wall, alarm("rejected", "s2", Priority::High, "no"));
        let tell = |from: &AlarmList, to: &mut AlarmList, second| {
            let all: Vec<_> = from.all().cloned().collect();
            to.hear(at(second).wall, &all);
        };
        tell(&a, &mut b, 8);
        // It has stood since the first of them saw it, and what only happened is known to both.
        assert_eq!(
            keys(&b),
            [("rejected/s2", false, 1), ("sign_dark/s1", true, 1)]
        );
        assert_eq!(b.shown()[1].since_ms, a.shown()[1].since_ms);
        let all = ["rejected/s2".to_owned(), "sign_dark/s1".to_owned()];
        b.acknowledge(at(9).wall, "kim", &all);
        // What the other said before it heard of that changes nothing.
        tell(&a, &mut b, 9);
        assert_eq!(keys(&b), [("sign_dark/s1", true, 1)]);
        tell(&b, &mut a, 10);
        assert_eq!(keys(&a), [("sign_dark/s1", true, 1)]);
        // It ends and begins again at one of them. What was seen before does not count.
        watch(&mut a, 10..14, &[]);
        watch(&mut a, 14..17, &[dark("s1")]);
        tell(&b, &mut a, 17);
        assert_eq!(a.shown()[0].acknowledged, None);
    }

    #[test]
    fn the_least_urgent_and_oldest_go_first() {
        let mut list = AlarmList::default();
        list.happened(at(0).wall, alarm("x", "old", Priority::High, ""));
        for n in 0..WAITING as u64 {
            let one = alarm("x", &n.to_string(), Priority::Low, "");
            list.happened(at(n + 1).wall, one);
        }
        list.look(at(1_000), Vec::new());
        assert_eq!(list.shown().len(), WAITING);
        assert_eq!(list.shown()[0].key, "x/old");
        assert!(!list.shown().iter().any(|alarm| alarm.key == "x/0"));
    }
}
