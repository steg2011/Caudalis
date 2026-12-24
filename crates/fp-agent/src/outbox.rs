use std::collections::VecDeque;
use std::time::Duration;

use caudalis_proto::field::Telemetry;
use caudalis_proto::{Message, Uptime};

/// The most that waits, whatever the time (spec 015, A5).
const LARGEST: usize = 8 << 20;
/// How much goes at once. A bus takes 1 MiB, and other messages want to get through as well.
const BATCH: usize = 64 << 10;
/// How long to wait before the next batch of what is old.
const PAUSE: Duration = Duration::from_secs(1);
/// What was sent so shortly before a connection was given up goes again (spec 015, A6). A
/// session is given up 2 s after the gateway was last heard.
const IN_DOUBT: Duration = Duration::from_secs(4);

/// What a site has been sent.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    /// The number of the next message for it.
    next: u64,
    /// When the last batches went, and the number of the first message in each.
    sent: VecDeque<(Uptime, u64)>,
    /// Not before this. `None` if it has everything.
    pause_until: Option<Uptime>,
}

impl Reader {
    /// A batch that begins with this number goes now.
    fn went(&mut self, now: Uptime, first: u64) {
        while (self.sent.front()).is_some_and(|(at, _)| now.since(*at) > IN_DOUBT) {
            self.sent.pop_front();
        }
        self.sent.push_back((now, first));
    }
}

/// Telemetry of the last hour or so, for the sites that could not be reached then.
#[derive(Clone, Debug)]
pub struct Outbox {
    /// When each was put here, and what it says. Oldest first.
    held: VecDeque<(Uptime, Vec<u8>)>,
    /// The number of the first of them.
    first: u64,
    bytes: usize,
    keep: Duration,
}

impl Outbox {
    /// Keeps everything for so long.
    pub fn new(keep: Duration) -> Self {
        Self {
            held: VecDeque::new(),
            first: 0,
            bytes: 0,
            keep: keep.max(IN_DOUBT),
        }
    }

    /// Adds a message for every site.
    pub fn push(&mut self, now: Uptime, telemetry: &Telemetry) {
        let message = telemetry.encode_to_vec();
        self.bytes += message.len();
        self.held.push_back((now, message));
        let keep = self.keep;
        let old = |(at, _): &(Uptime, Vec<u8>)| now.since(*at) > keep;
        while self.bytes > LARGEST || self.held.front().is_some_and(old) {
            let Some((_, message)) = self.held.pop_front() else {
                break;
            };
            self.bytes -= message.len();
            self.first += 1;
        }
    }

    /// How many bytes wait here.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// How old the oldest message is that a site has not been sent. Zero if it has everything.
    pub fn waits(&self, now: Uptime, reader: &Reader) -> Duration {
        let next = reader.next.saturating_sub(self.first);
        let next = usize::try_from(next)
            .ok()
            .and_then(|next| self.held.get(next));
        next.map(|(at, _)| now.since(*at)).unwrap_or_default()
    }

    /// The connection to a site is lost, and perhaps the last messages with it.
    pub fn lost(now: Uptime, reader: &mut Reader) {
        let doubt = |(at, _): &&(Uptime, u64)| now.since(*at) <= IN_DOUBT;
        if let Some((_, first)) = reader.sent.iter().find(doubt) {
            reader.next = *first;
        }
        reader.sent.clear();
        reader.pause_until = None;
    }

    /// What a site is to be sent now, as one message. `None` if it has everything, or has to
    /// wait.
    pub fn take(&self, now: Uptime, reader: &mut Reader) -> Option<Vec<u8>> {
        if reader.pause_until.is_some_and(|until| now < until) {
            return None;
        }
        // The others are too old and gone.
        reader.next = reader.next.max(self.first);
        let first = reader.next;
        let skip = usize::try_from(first - self.first).ok()?;
        let mut batch = Vec::new();
        for (_, message) in self.held.iter().skip(skip) {
            if !batch.is_empty() && batch.len() + message.len() > BATCH {
                reader.pause_until = Some(now + PAUSE);
                reader.went(now, first);
                return Some(batch);
            }
            // Protobuf defines that messages one after the other are one message: lists are
            // joined, and of every other field the last value counts.
            batch.extend_from_slice(message);
            reader.next += 1;
        }
        reader.pause_until = None;
        if batch.is_empty() {
            return None;
        }
        reader.went(now, first);
        Some(batch)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;

    use caudalis_proto::field::{Measurement, Shown};
    use proptest::prelude::*;

    use super::*;

    const HOUR: Duration = Duration::from_secs(3_600);

    fn at(ms: u64) -> Uptime {
        Uptime::from_millis(ms)
    }

    fn message(index: u64, size: usize) -> Telemetry {
        Telemetry {
            field_processor_id: "fp1".into(),
            shown: vec![Shown {
                index,
                plan_id: "x".repeat(size),
                ..Shown::default()
            }],
            boot: 7,
            sent_at_ms: index,
            ..Telemetry::default()
        }
    }

    /// The indexes in a batch.
    fn read(batch: &[u8]) -> Vec<u64> {
        let told = Telemetry::decode(batch).unwrap();
        assert_eq!((told.field_processor_id.as_str(), told.boot), ("fp1", 7));
        let indexes: Vec<_> = told.shown.iter().map(|shown| shown.index).collect();
        // It says when the last was sent.
        assert_eq!(Some(&told.sent_at_ms), indexes.last());
        indexes
    }

    #[test]
    fn each_site_gets_what_it_has_missed() {
        let mut outbox = Outbox::new(HOUR);
        let (mut a, mut b) = (Reader::default(), Reader::default());
        outbox.push(at(0), &message(1, 0));
        assert_eq!(outbox.waits(at(5), &a).as_millis(), 5);
        assert_eq!(
            outbox.take(at(0), &mut a).as_deref().map(read),
            Some(vec![1])
        );
        assert_eq!(outbox.take(at(0), &mut a), None);
        for index in 2..5 {
            outbox.push(at(index * 1_000), &message(index, 0));
        }
        let waited = outbox.take(at(5_000), &mut b).unwrap();
        assert_eq!(read(&waited), [1, 2, 3, 4]);
        outbox.take(at(5_000), &mut a);
        // Its connection was given up at 7 s, so what went at 5 s may be lost, however old it was.
        Outbox::lost(at(7_000), &mut a);
        outbox.push(at(8_000), &message(5, 0));
        let again = outbox.take(at(9_000), &mut a).unwrap();
        assert_eq!(read(&again), [2, 3, 4, 5]);
        // And what went more than 4 s before has certainly arrived.
        Outbox::lost(at(13_001), &mut a);
        assert_eq!(outbox.take(at(13_001), &mut a), None);
        assert_eq!(read(&outbox.take(at(9_000), &mut b).unwrap()), [5]);
    }

    /// Measurements and displays wait together.
    #[test]
    fn different_messages_become_one() {
        let mut outbox = Outbox::new(HOUR);
        outbox.push(at(0), &message(1, 0));
        let measured = Telemetry {
            field_processor_id: "fp1".into(),
            measurements: vec![Measurement::default()],
            ..Telemetry::default()
        };
        outbox.push(at(0), &measured);
        let batch = outbox.take(at(0), &mut Reader::default()).unwrap();
        let told = Telemetry::decode(&*batch).unwrap();
        assert_eq!((told.shown.len(), told.measurements.len()), (1, 1));
        assert_eq!((told.boot, told.sent_at_ms), (7, 1));
    }

    #[test]
    fn what_is_old_goes_slowly() {
        let mut outbox = Outbox::new(HOUR);
        for index in 1..=100 {
            outbox.push(at(index), &message(index, 2_000));
        }
        let mut reader = Reader::default();
        let (mut now, mut told) = (1_000, Vec::new());
        while told.len() < 100 {
            let batch = outbox.take(at(now), &mut reader).unwrap();
            assert!(batch.len() <= BATCH);
            told.extend(read(&batch));
            if told.len() < 100 {
                assert_eq!(outbox.take(at(now + 999), &mut reader), None);
            }
            now += 1_000;
        }
        assert_eq!(told, (1..=100).collect::<Vec<_>>());
        assert_eq!(now, 5_000);
        // And what is new goes at once.
        outbox.push(at(now), &message(101, 0));
        assert_eq!(read(&outbox.take(at(now), &mut reader).unwrap()), [101]);
        // One that is larger than a batch has to go all the same.
        outbox.push(at(now), &message(102, 2 * BATCH));
        assert_eq!(read(&outbox.take(at(now), &mut reader).unwrap()), [102]);
    }

    proptest! {
        /// AC4 and AC5: whatever happens to the connections, each site gets everything that is
        /// not too old, in order, and nothing twice but what was in doubt.
        #[test]
        fn nothing_is_lost_and_nothing_grows(
            steps in prop::collection::vec((0u64..60_000, 0usize..9, 0usize..200_000), 1..200),
        ) {
            let keep = Duration::from_secs(600);
            let mut outbox = Outbox::new(keep);
            let mut reader = Reader::default();
            let (mut now, mut pushed, mut told) = (0, Vec::new(), 0);
            // When each went last.
            let mut went = BTreeMap::new();
            for (gap, what, size) in steps {
                now += gap;
                match what {
                    0..5 => {
                        pushed.push(now);
                        outbox.push(at(now), &message(pushed.len() as u64, size));
                    }
                    5 => {
                        Outbox::lost(at(now), &mut reader);
                        let doubt = went.iter().find(|(_, at)| now - **at <= 4_000);
                        told = doubt.map_or(told, |(index, _)| index - 1);
                        went.clear();
                    }
                    _ => {
                        let batch = outbox.take(at(now), &mut reader);
                        for index in batch.iter().flat_map(|batch| read(batch)) {
                            // Skipped only if it was too old, or there was too much.
                            let gone = index - 1 - told;
                            let first = outbox.first;
                            prop_assert!(gone == 0 || index - 1 == first, "{index} after {told}");
                            told = index;
                            went.insert(index, now);
                        }
                    }
                }
                prop_assert!(outbox.bytes <= LARGEST);
                let sum: usize = outbox.held.iter().map(|(_, message)| message.len()).sum();
                prop_assert_eq!(outbox.bytes, sum);
                let last = pushed.last().copied().unwrap_or(0);
                let fresh = |(at, _): &(Uptime, Vec<u8>)| {
                    Uptime::from_millis(last).since(*at) <= keep
                };
                prop_assert!(outbox.held.iter().all(fresh));
            }
            // In the end it has everything that is still there.
            for _ in 0..200 {
                now += 1_000;
                outbox.take(at(now), &mut reader);
            }
            prop_assert_eq!(reader.next, pushed.len() as u64);
        }
    }
}
