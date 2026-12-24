use std::collections::BTreeMap;

use caudalis_proto::Timestamp;
use caudalis_proto::field::{Shown, Telemetry};

/// Notices when a sign shows something else, for history (spec 012, A7).
#[derive(Debug, Default)]
pub struct Displays {
    last: BTreeMap<String, Shown>,
    index: u64,
}

impl Displays {
    /// What has changed since the last call. `showing` is what every sign shows now.
    pub fn look(
        &mut self,
        now: Timestamp,
        boot: u64,
        showing: impl Iterator<Item = Shown>,
    ) -> Option<Telemetry> {
        let mut changes = Vec::new();
        for mut shown in showing {
            let last = self.last.get(&shown.device_id);
            if last.is_some_and(|last| same(last, &shown)) {
                continue;
            }
            self.index += 1;
            shown.index = self.index;
            shown.at_ms = now.as_millis();
            self.last.insert(shown.device_id.clone(), shown.clone());
            changes.push(shown);
        }
        telemetry(now, boot, changes)
    }

    /// What every sign shows, as it was told before, with the same index and time. For a site
    /// that has just connected, and may have missed it.
    pub fn again(&self, now: Timestamp, boot: u64) -> Option<Telemetry> {
        telemetry(now, boot, self.last.values().cloned().collect())
    }
}

fn telemetry(now: Timestamp, boot: u64, shown: Vec<Shown>) -> Option<Telemetry> {
    (!shown.is_empty()).then(|| Telemetry {
        shown,
        boot,
        sent_at_ms: now.as_millis(),
        ..Telemetry::default()
    })
}

/// A command that repeats what the sign shows already is no change.
fn same(a: &Shown, b: &Shown) -> bool {
    let what = |s: &Shown| (s.output.clone(), s.faulty, s.slot, s.plan_id.clone());
    what(a) == what(b)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::field::{OutputValue, Slot, output_value::Value};

    use super::*;

    fn shown(device: &str, kmh: u32, slot: Slot, sequence: u64) -> Shown {
        Shown {
            device_id: device.into(),
            output: Some(OutputValue {
                value: Some(Value::SpeedKmh(kmh)),
            }),
            slot: slot.into(),
            sequence,
            ..Shown::default()
        }
    }

    #[test]
    fn each_change_is_told_once() {
        let mut displays = Displays::default();
        let mut look = |ms, now: &[Shown]| {
            let told = displays.look(Timestamp::from_millis(ms), 7, now.iter().cloned());
            let told = told.into_iter().flat_map(|t| {
                assert_eq!(t.boot, 7);
                t.shown
            });
            told.map(|s| (s.device_id, s.index, s.at_ms, s.sequence))
                .collect::<Vec<_>>()
        };
        let [a, b] = [
            shown("a", 100, Slot::Unspecified, 0),
            shown("b", 100, Slot::Unspecified, 0),
        ];
        let both = look(5, &[a.clone(), b.clone()]);
        assert_eq!(both, [("a".into(), 1, 5, 0), ("b".into(), 2, 5, 0)]);
        assert_eq!(look(6, &[a.clone(), b.clone()]), []);
        // The same value, but somebody else wants it now.
        let a = shown("a", 100, Slot::Algorithm, 1);
        assert_eq!(look(7, &[a, b.clone()]), [("a".into(), 3, 7, 1)]);
        // The algorithm repeats it.
        let a = shown("a", 100, Slot::Algorithm, 2);
        assert_eq!(look(8, &[a.clone(), b.clone()]), []);
        let dark = Shown { faulty: true, ..b };
        assert_eq!(look(9, &[a, dark]), [("b".into(), 4, 9, 0)]);
        // The time is still that of the change.
        let again = displays.again(Timestamp::from_millis(12), 7).unwrap();
        assert_eq!((again.boot, again.sent_at_ms), (7, 12));
        let told: Vec<_> = again.shown.iter().map(|s| (s.index, s.at_ms)).collect();
        assert_eq!(told, [(3, 7), (4, 9)]);
        assert_eq!(
            Displays::default().again(Timestamp::from_millis(12), 7),
            None
        );
    }
}
