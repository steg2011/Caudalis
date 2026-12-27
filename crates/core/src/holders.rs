use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use caudalis_proto::field::{DeviceReport, Slots};
use caudalis_proto::share::{Grant, HoldAnswer, HoldRequest, Holding, Term};
use caudalis_proto::{DeviceId, FieldProcessorId, Uptime};

use crate::STALE_AFTER;

/// How many earlier starts of each field processor to remember, so that what they said is not taken for new.
const STARTS: usize = 8;
/// How much later than possible a device may get a holder before operators are told that it has none. Field
/// processors ask every 5 s.
const UNPLACED_AFTER: Duration = Duration::from_secs(15);

/// How long rights last, and when devices go home (ADR 0022).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldTimes {
    /// How long a right counts, from when it was asked for. Longer than the claim hold (INV-16).
    pub lasts: Duration,
    /// How much longer to wait before somebody else gets it.
    pub margin: Duration,
    /// PROVISIONAL (spec 042, A5). How long a field processor must have been there before its devices come home.
    pub home_after: Duration,
}

impl Default for HoldTimes {
    fn default() -> Self {
        Self {
            lasts: Duration::from_secs(75),
            margin: Duration::from_secs(15),
            home_after: Duration::from_secs(300),
        }
    }
}

/// What somebody else has to say about a device before it may move.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct About {
    /// A plan or an operator wants something of it.
    pub wanted: bool,
    /// Somebody at the cabinet of this field processor has it in hand.
    pub in_hand: Option<FieldProcessorId>,
    /// This field processor has reported on it lately.
    pub reported_by: Option<FieldProcessorId>,
}

/// What a field processor said last.
#[derive(Clone, Debug)]
struct Asked {
    request: HoldRequest,
    at: Uptime,
    /// Since when it has asked without a break.
    since: Uptime,
    /// Other starts that it was heard to have had, the newest last, and the last question of each.
    before: VecDeque<(u64, u64)>,
}

impl Asked {
    fn here(&self, now: Uptime) -> bool {
        now.since(self.at) < STALE_AFTER
    }

    fn able(&self, device: &DeviceId) -> bool {
        self.request.able.iter().any(|id| id == device.as_str())
    }
}

/// The holder of a device, as far as this node knows.
#[derive(Clone, Debug, Default)]
struct Held {
    holder: Option<FieldProcessorId>,
    /// Who had it last, if nobody has it now.
    last: Option<FieldProcessorId>,
    term: (u64, u64),
    /// When the holder was last heard to have it, or was given it.
    seen_at: Uptime,
    /// When this node, in this tenure, last gave the right to anybody.
    given_at: Option<Uptime>,
    /// The holder has it for certain, so nobody else can have it unless this node says so.
    sure: bool,
    /// The holder has said that it let go, and nobody has it.
    free: bool,
    /// How it was then.
    left: Option<DeviceReport>,
    /// The holder has been told to let go.
    leaving: bool,
}

/// Which field processor drives each device that several could drive (ADR 0022).
///
/// Every node hears what the field processors ask. Only the one in control answers. It gives a device to
/// another only when the last right to it must have run out, or was given back. Whatever it does not know
/// after a takeover it finds out by waiting for just as long.
#[derive(Clone, Debug, Default)]
pub struct Holders {
    times: HoldTimes,
    homes: BTreeMap<DeviceId, FieldProcessorId>,
    asked: BTreeMap<FieldProcessorId, Asked>,
    held: BTreeMap<DeviceId, Held>,
    /// The epoch of this tenure, and when it began.
    tenure: Option<(u64, Uptime)>,
    /// Devices without a holder that operators know of.
    told: BTreeSet<DeviceId>,
}

/// How full a field processor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    /// Its own devices, wherever they are, and those of others that it has now.
    pub devices: u32,
    /// How many it can carry.
    pub most: u32,
}

impl Load {
    fn has_room(self) -> bool {
        self.devices < self.most
    }

    /// Compares how full they are, without rounding.
    fn fuller(self, other: Self) -> std::cmp::Ordering {
        let share = |a: Self, b: Self| u64::from(a.devices) * u64::from(b.most);
        share(self, other).cmp(&share(other, self))
    }
}

fn term_of(holding: &Holding) -> (u64, u64) {
    let term = holding.term.unwrap_or_default();
    (term.epoch, term.sequence)
}

impl Holders {
    pub(crate) fn new(times: HoldTimes) -> Self {
        Self {
            times,
            ..Self::default()
        }
    }

    /// The field processor that each device belongs to.
    pub(crate) fn homes(&self) -> &BTreeMap<DeviceId, FieldProcessorId> {
        &self.homes
    }

    /// Says which field processor each device belongs to.
    pub(crate) fn set_homes(&mut self, homes: BTreeMap<DeviceId, FieldProcessorId>) {
        self.homes = homes;
    }

    /// Takes a question that any node may answer. Returns false if it is old or has come before.
    pub(crate) fn on_request(&mut self, now: Uptime, request: &HoldRequest) -> bool {
        let field = FieldProcessorId::new(&request.field_processor_id);
        let (mut since, mut before) = (now, VecDeque::new());
        if let Some(known) = self.asked.get(&field) {
            let last = (known.request.boot, known.request.request);
            let mut starts = known.before.iter().copied().chain([last]);
            if starts.any(|(boot, last)| boot == request.boot && request.request <= last) {
                return false;
            }
            if known.here(now) {
                since = known.since;
            }
            before.clone_from(&known.before);
            if last.0 != request.boot {
                before.retain(|(boot, _)| *boot != last.0);
                before.push_back(last);
                if before.len() > STARTS {
                    before.pop_front();
                }
            }
        }
        // Another start has been heard since this one was. A message may have been late, and it is not
        // certain which: so this may be the present start, or what it said before it stopped.
        let doubtful = before.iter().any(|(boot, _)| *boot == request.boot);
        let epoch = self.tenure.map(|(epoch, _)| epoch);
        for gone in &request.let_go {
            let Some(holding) = &gone.holding else {
                continue;
            };
            let term = term_of(holding);
            let held = self
                .held
                .entry(DeviceId::new(&holding.device_id))
                .or_default();
            if term < held.term {
                continue;
            }
            held.left.clone_from(&gone.report);
            // If it has not had an answer of this tenure since, an earlier one may have given it to somebody.
            // And the present start may have it again, if this is from an earlier one.
            if epoch == Some(request.epoch) && !doubtful {
                (held.free, held.term) = (true, term);
                held.holder = None;
            }
        }
        for holding in &request.held {
            let term = term_of(holding);
            let held = self
                .held
                .entry(DeviceId::new(&holding.device_id))
                .or_default();
            if term < held.term {
                continue;
            }
            if term > held.term || held.holder.is_none() {
                if held.free {
                    // It let go of this very term. This question must be older.
                    continue;
                }
                held.left = None;
            }
            held.term = term;
            held.holder = Some(field.clone());
            held.last.clone_from(&held.holder);
            held.seen_at = now;
            held.sure |= epoch == Some(request.epoch);
        }
        for holding in &request.idle {
            let device = DeviceId::new(&holding.device_id);
            let held = self.held.entry(device).or_default();
            held.last.get_or_insert_with(|| field.clone());
            if term_of(holding) > held.term {
                held.term = term_of(holding);
                held.holder = None;
            }
        }
        for device in &request.shared {
            self.held.entry(DeviceId::new(device)).or_default();
        }
        let request = request.clone();
        let asked = Asked {
            request,
            at: now,
            since,
            before,
        };
        self.asked.insert(field, asked);
        true
    }

    /// This node is in control under this epoch, or not at all.
    pub(crate) fn in_control(&mut self, now: Uptime, epoch: Option<u64>) {
        if self.tenure.map(|(epoch, _)| epoch) == epoch {
            return;
        }
        self.tenure = epoch.map(|epoch| (epoch, now));
        self.told.clear();
        for held in self.held.values_mut() {
            (held.given_at, held.sure, held.free, held.leaving) = (None, false, false, false);
        }
    }

    /// From when on nobody can have a right to it that was given before.
    fn clear_at(&self, held: &Held) -> Option<Uptime> {
        let (_, began) = self.tenure?;
        let last = held.given_at.map_or(began, |given| given.max(began));
        Some(last + self.times.lasts + self.times.margin)
    }

    fn is_free(&self, now: Uptime, held: &Held) -> bool {
        held.free || self.clear_at(held).is_some_and(|clear| now >= clear)
    }

    /// Whom a device belongs to. One that the road does not name any more stays with whoever had it last.
    fn home(&self, device: &DeviceId) -> Option<&FieldProcessorId> {
        let last = || self.held.get(device)?.last.as_ref();
        self.homes.get(device).or_else(last)
    }

    /// The devices that belong to a field processor and others could drive too.
    fn shares(&self, field: &FieldProcessorId) -> usize {
        let shared = self.held.keys();
        shared
            .filter(|device| self.homes.get(*device) == Some(field))
            .count()
    }

    /// How full a field processor is, if it has asked.
    pub fn load(&self, field: &FieldProcessorId) -> Option<Load> {
        let request = &self.asked.get(field)?.request;
        let guests = self.held.iter().filter(|(device, held)| {
            held.holder.as_ref() == Some(field) && self.homes.get(*device) != Some(field)
        });
        let own = u32::try_from(self.shares(field) + guests.count()).unwrap_or(u32::MAX);
        Some(Load {
            devices: request.fixed.saturating_add(own),
            most: request.most,
        })
    }

    /// Whether this field processor could take the device now, leaving aside how full it is.
    fn could(
        &self,
        now: Uptime,
        field: &FieldProcessorId,
        device: &DeviceId,
        about: &About,
    ) -> bool {
        let Some(home) = self.home(device) else {
            return false;
        };
        let asked = self.asked.get(field);
        let at_home = self.asked.get(home).filter(|_| home != field);
        // Whoever has it at home may not have agreed to share it.
        let agreed = at_home.is_none_or(|home| {
            let mut shared = home.request.shared.iter();
            shared.any(|id| id == device.as_str())
        });
        // One that drives it without asking has it for good, whatever others say.
        let held = self.held.get(device).and_then(|held| held.holder.as_ref());
        let fixed = about.reported_by.as_ref() == Some(home)
            && !self.asked.contains_key(home)
            && held != Some(home)
            && field != home;
        asked.is_some_and(|asked| asked.here(now) && asked.able(device))
            && agreed
            && !fixed
            && about.in_hand.as_ref().is_none_or(|at| at == field)
    }

    /// Whom to give the device to: home, or else whoever is least full.
    fn place(
        &self,
        now: Uptime,
        device: &DeviceId,
        about: &About,
        loads: &BTreeMap<FieldProcessorId, Load>,
    ) -> Option<FieldProcessorId> {
        let home = self.home(device)?;
        if self.could(now, home, device, about) {
            return Some(home.clone());
        }
        let others = loads.iter().filter(|(field, load)| {
            load.has_room() && *field != home && self.could(now, field, device, about)
        });
        let best = others.min_by(|(a, x), (b, y)| x.fuller(**y).then_with(|| a.cmp(b)));
        best.map(|(field, _)| field.clone())
    }

    fn loads(&self) -> BTreeMap<FieldProcessorId, Load> {
        let fields = self.asked.keys();
        fields
            .filter_map(|field| Some((field.clone(), self.load(field)?)))
            .collect()
    }

    /// Whether the device should leave its holder for its home.
    fn goes_home(
        &self,
        now: Uptime,
        device: &DeviceId,
        holder: &FieldProcessorId,
        about: &About,
    ) -> bool {
        let Some(home) = self.homes.get(device).filter(|home| *home != holder) else {
            return false;
        };
        let well = self
            .asked
            .get(home)
            .is_some_and(|asked| now.since(asked.since) >= self.times.home_after);
        well && !about.wanted && about.in_hand.is_none() && self.could(now, home, device, about)
    }

    /// Works out what a field processor that has just asked may drive. `begin` gives a new term, and what a
    /// device is to show under it. The second result says which devices have moved here.
    pub(crate) fn answer(
        &mut self,
        now: Uptime,
        field: &FieldProcessorId,
        about: impl Fn(&DeviceId) -> About,
        mut begin: impl FnMut(&DeviceId, Option<&DeviceReport>) -> Option<((u64, u64), Slots)>,
    ) -> Option<(HoldAnswer, BTreeSet<DeviceId>)> {
        let (epoch, _) = self.tenure?;
        let request = self.asked.get(field)?.request.clone();
        let mut grants = Vec::new();
        let has = |list: &[Holding], device: &DeviceId, term| {
            let mut list = list.iter();
            list.any(|held| held.device_id == device.as_str() && term_of(held) == term)
        };
        // What it has already, or had when it last stopped.
        let known: Vec<_> = self.held.keys().cloned().collect();
        let mut stays = BTreeSet::new();
        for device in &known {
            let Some(held) = self.held.get(device) else {
                continue;
            };
            if held.holder.as_ref() != Some(field) {
                continue;
            }
            let has_it = has(&request.held, device, held.term);
            // Nobody else can have had it since.
            let resumes = held.sure
                && has(&request.idle, device, held.term)
                && self.could(now, field, device, &about(device));
            if !has_it && !resumes {
                continue;
            }
            let leaves = self.goes_home(now, device, field, &about(device));
            let term = held.term;
            if let Some(held) = self.held.get_mut(device) {
                held.leaving = leaves;
                if leaves {
                    continue;
                }
                (held.seen_at, held.given_at) = (now, Some(now));
            }
            stays.insert(device.clone());
            grants.push(grant(device, term, None));
        }
        // What nobody has. All of it is shared out in thought, so that no field processor waits for another.
        let mut loads = self.loads();
        let mut moved = BTreeSet::new();
        for device in known.iter().filter(|device| !stays.contains(*device)) {
            let Some(held) = self.held.get(device).filter(|held| self.is_free(now, held)) else {
                continue;
            };
            let Some(to) = self.place(now, device, &about(device), &loads) else {
                continue;
            };
            let home = self.homes.get(device);
            // It counts as one more there, unless it is home.
            if home != Some(&to)
                && held.holder.as_ref() != Some(&to)
                && let Some(load) = loads.get_mut(&to)
            {
                load.devices += 1;
            }
            if to != *field {
                continue;
            }
            let Some((term, slots)) = begin(device, held.left.as_ref()) else {
                continue;
            };
            let had = held.last.as_ref().or(home);
            if had != Some(&to) || self.told.contains(device) {
                moved.insert(device.clone());
            }
            self.told.remove(device);
            let now_held = Held {
                holder: Some(to.clone()),
                last: Some(to),
                term,
                seen_at: now,
                given_at: Some(now),
                sure: true,
                ..Held::default()
            };
            self.held.insert(device.clone(), now_held);
            grants.push(grant(device, term, Some(slots)));
        }
        let answer = HoldAnswer {
            field_processor_id: field.as_str().to_owned(),
            boot: request.boot,
            request: request.request,
            epoch,
            lasts_ms: u32::try_from(self.times.lasts.as_millis()).unwrap_or(u32::MAX),
            grants,
        };
        Some((answer, moved))
    }

    /// The devices that have had no holder for a while because nobody can take them, if there are more
    /// than operators have been told of.
    pub(crate) fn unplaced(
        &mut self,
        now: Uptime,
        about: impl Fn(&DeviceId) -> About,
    ) -> Option<BTreeSet<DeviceId>> {
        self.tenure?;
        let loads = self.loads();
        let late = |held: &Held| {
            let clear = self.clear_at(held);
            clear.is_some_and(|clear| now >= clear + UNPLACED_AFTER)
        };
        let lost = self.held.iter().filter(|(device, held)| {
            self.homes.contains_key(*device)
                && late(held)
                && self.place(now, device, &about(device), &loads).is_none()
        });
        let lost: BTreeSet<_> = lost.map(|(device, _)| device.clone()).collect();
        let news = !lost.is_subset(&self.told);
        self.told.clone_from(&lost);
        news.then_some(lost)
    }

    /// Who drives a device that several could drive. `None` if nobody does, or nobody shares it.
    pub fn holder(&self, now: Uptime, device: &DeviceId) -> Option<&FieldProcessorId> {
        let held = self.held.get(device)?;
        let within = self.times.lasts + self.times.margin;
        let holder = held.holder.as_ref();
        holder.filter(|_| now.since(held.seen_at) < within)
    }

    /// How long a device may go unheard while it finds another field processor, or its first.
    pub(crate) fn move_time(&self) -> Duration {
        self.times.lasts + self.times.margin + UNPLACED_AFTER
    }

    /// Every field processor that has ever asked what it may drive.
    pub fn askers(&self) -> impl Iterator<Item = &FieldProcessorId> {
        self.asked.keys()
    }

    /// Every device that several field processors could drive, and whom it belongs to.
    pub fn shared(&self) -> impl Iterator<Item = (&DeviceId, Option<&FieldProcessorId>)> {
        self.held.keys().map(|device| (device, self.home(device)))
    }

    /// Whether others could drive this device too.
    pub fn is_shared(&self, device: &DeviceId) -> bool {
        self.held.contains_key(device)
    }

    /// The device is between two field processors, so nothing should be sent to it.
    pub fn moves(&self, device: &DeviceId) -> bool {
        self.held
            .get(device)
            .is_some_and(|held| held.leaving || held.free)
    }

    /// How many of the devices of a field processor the others have room for now, and how many it shares.
    pub fn spare_for(&self, now: Uptime, field: &FieldProcessorId) -> (usize, usize) {
        let mut loads = self.loads();
        loads.remove(field);
        let mut placed = 0;
        let own = self.held.keys();
        let own = own.filter(|device| self.homes.get(*device) == Some(field));
        for device in own {
            let others = loads.iter_mut().filter(|(other, load)| {
                load.has_room() && self.could(now, other, device, &About::default())
            });
            let best = others.min_by(|(a, x), (b, y)| x.fuller(**y).then_with(|| a.cmp(b)));
            if let Some((_, load)) = best {
                load.devices += 1;
                placed += 1;
            }
        }
        (placed, self.shares(field))
    }
}

fn grant(device: &DeviceId, (epoch, sequence): (u64, u64), slots: Option<Slots>) -> Grant {
    Grant {
        holding: Some(Holding {
            device_id: device.as_str().to_owned(),
            term: Some(Term { epoch, sequence }),
        }),
        slots,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use caudalis_proto::share::LetGo;

    use super::*;

    const HOLD: Duration = Duration::from_secs(90);

    fn at(seconds: u64) -> Uptime {
        Uptime::default() + Duration::from_secs(seconds)
    }

    fn field(name: &str) -> FieldProcessorId {
        FieldProcessorId::new(name)
    }

    fn device(name: &str) -> DeviceId {
        DeviceId::new(name)
    }

    /// Two devices of `fp1` and one of `fp2`, that all three field processors can drive.
    fn holders() -> Holders {
        let mut holders = Holders::new(HoldTimes::default());
        let homes = [("a", "fp1"), ("b", "fp1"), ("c", "fp2")];
        holders.set_homes(homes.map(|(d, f)| (device(d), field(f))).into());
        holders.in_control(at(0), Some(1));
        holders
    }

    /// A field processor with room for four, that remembers what it was told.
    #[derive(Clone)]
    struct Asker(HoldRequest);

    impl Asker {
        fn new(name: &str) -> Self {
            let all = || ["a", "b", "c"].map(str::to_owned).to_vec();
            Self(HoldRequest {
                field_processor_id: name.to_owned(),
                boot: 1,
                able: all(),
                shared: all(),
                most: 4,
                ..HoldRequest::default()
            })
        }

        fn next(&mut self) -> HoldRequest {
            self.0.request += 1;
            self.0.clone()
        }

        /// It starts again, and knows only what is on its disk.
        fn restart(&mut self) {
            (self.0.boot, self.0.request) = (self.0.boot + 1, 0);
            self.0.idle.append(&mut self.0.held);
            self.0.let_go.clear();
        }

        fn ask(&mut self, holders: &mut Holders, now: Uptime) -> Vec<String> {
            self.ask_about(holders, now, About::default())
        }

        /// Asks, and does what the answer says. Returns what it has then.
        fn ask_about(&mut self, holders: &mut Holders, now: Uptime, about: About) -> Vec<String> {
            let request = self.next();
            assert!(holders.on_request(now, &request));
            let mut sequence = now.since(Uptime::default()).as_secs() * 10;
            let begin = |_: &DeviceId, _: Option<&DeviceReport>| {
                sequence += 1;
                Some(((1, sequence), Slots::default()))
            };
            let id = field(&self.0.field_processor_id);
            let (answer, _) = holders.answer(now, &id, |_| about.clone(), begin).unwrap();
            assert_eq!(answer.request, request.request);
            self.0.epoch = answer.epoch;
            let gone = std::mem::take(&mut self.0.held).into_iter();
            self.0.held = answer
                .grants
                .iter()
                .filter_map(|g| g.holding.clone())
                .collect();
            let has = |held: &Holding| self.0.held.iter().any(|h| h.device_id == held.device_id);
            self.0.let_go = gone
                .filter(|held| !has(held))
                .map(|held| LetGo {
                    holding: Some(held),
                    report: None,
                })
                .collect();
            self.has()
        }

        fn has(&self) -> Vec<String> {
            let held = self.0.held.iter().map(|held| held.device_id.clone());
            let mut held: Vec<_> = held.collect();
            held.sort();
            held
        }
    }

    #[test]
    fn inv_05_nothing_is_given_away_before_every_earlier_right_has_run_out() {
        let mut holders = holders();
        let (mut one, mut two) = (Asker::new("fp1"), Asker::new("fp2"));
        for second in (0..90).step_by(5) {
            assert_eq!(one.ask(&mut holders, at(second)), [""; 0]);
            assert_eq!(two.ask(&mut holders, at(second)), [""; 0]);
        }
        assert_eq!(one.ask(&mut holders, at(90)), ["a", "b"]);
        assert_eq!(two.ask(&mut holders, at(90)), ["c"]);
        // The first is heard of no more.
        for second in (95..180).step_by(5) {
            assert_eq!(two.ask(&mut holders, at(second)), ["c"]);
        }
        assert_eq!(two.ask(&mut holders, at(90) + HOLD), ["a", "b", "c"]);
        assert_eq!(holders.holder(at(180), &device("a")), Some(&field("fp2")));
    }

    #[test]
    fn inv_05_a_new_controller_waits_as_long_again() {
        let mut holders = holders();
        let (mut one, mut two) = (Asker::new("fp1"), Asker::new("fp2"));
        for second in [85, 90] {
            one.ask(&mut holders, at(second));
            two.ask(&mut holders, at(second));
        }
        holders.in_control(at(100), Some(2));
        assert_eq!(one.ask(&mut holders, at(101)), ["a", "b"], "it goes on");
        for second in (105..190).step_by(5) {
            assert_eq!(two.ask(&mut holders, at(second)), ["c"]);
        }
        // Its right was last renewed at 101.
        assert_eq!(two.ask(&mut holders, at(190)), ["c"]);
        assert_eq!(two.ask(&mut holders, at(191)), ["a", "b", "c"]);
    }

    #[test]
    fn inv_08_the_least_full_takes_a_device_and_nobody_gets_too_many() {
        let mut holders = holders();
        let mut askers = ["fp1", "fp2", "fp3"].map(Asker::new);
        askers[1].0.fixed = 2;
        for second in [85, 90] {
            for asker in &mut askers {
                asker.ask(&mut holders, at(second));
            }
        }
        let load = |holders: &Holders, name| holders.load(&field(name)).unwrap().devices;
        assert_eq!([load(&holders, "fp1"), load(&holders, "fp2")], [2, 3]);
        assert_eq!(holders.spare_for(at(91), &field("fp1")), (2, 2));
        for second in (95..=180).step_by(5) {
            askers[1].ask(&mut holders, at(second));
            askers[2].ask(&mut holders, at(second));
        }
        // It is empty, so it takes both. The other one is at three of four.
        assert_eq!(askers[2].has(), ["a", "b"]);
        assert_eq!(load(&holders, "fp3"), 2);

        // With room for one there, and one here.
        let mut holders = self::holders();
        let mut askers = ["fp1", "fp2", "fp3"].map(Asker::new);
        (askers[1].0.fixed, askers[2].0.most) = (3, 1);
        for second in (85..=180).step_by(5) {
            for asker in &mut askers[usize::from(second > 90)..] {
                asker.ask(&mut holders, at(second));
            }
        }
        assert_eq!(
            (askers[1].has(), askers[2].has()),
            (vec!["c".into()], vec!["a".into()])
        );
        let left = holders.unplaced(at(195), |_| About::default());
        assert_eq!(left, Some([device("b")].into()));
        assert_eq!(
            holders.unplaced(at(196), |_| About::default()),
            None,
            "told once"
        );
    }

    #[test]
    fn inv_18_a_device_goes_home_when_nobody_wants_it_and_home_has_been_well() {
        let mut holders = holders();
        let (mut one, mut two) = (Asker::new("fp1"), Asker::new("fp2"));
        for second in (90..=180).step_by(5) {
            two.ask(&mut holders, at(second));
        }
        assert_eq!(two.has(), ["a", "b", "c"]);
        let wanted = About {
            wanted: true,
            ..About::default()
        };
        for second in (185..485).step_by(5) {
            one.ask(&mut holders, at(second));
            assert_eq!(two.ask(&mut holders, at(second)).len(), 3);
        }
        one.ask(&mut holders, at(485));
        assert_eq!(two.ask_about(&mut holders, at(485), wanted).len(), 3);
        assert_eq!(two.ask(&mut holders, at(486)), ["c"]);
        assert!(holders.moves(&device("a")));
        assert_eq!(
            one.ask(&mut holders, at(487)),
            [""; 0],
            "nobody has said it is free"
        );
        two.ask(&mut holders, at(488));
        assert_eq!(one.ask(&mut holders, at(489)), ["a", "b"]);
        assert!(!holders.moves(&device("a")));
    }

    #[test]
    fn inv_05_what_a_field_processor_said_before_it_stopped_frees_nothing() {
        let mut holders = holders();
        let (mut one, mut two) = (Asker::new("fp1"), Asker::new("fp2"));
        for second in [85, 90] {
            one.ask(&mut holders, at(second));
            two.ask(&mut holders, at(second));
        }
        // It lets go, and stops. That message is late.
        let mut late = one.clone();
        late.0.let_go = vec![LetGo {
            holding: late.0.held.pop(),
            report: None,
        }];
        one.restart();
        assert_eq!(one.ask(&mut holders, at(92)), ["a", "b"]);
        for _ in 0..3 {
            assert!(holders.on_request(at(93), &late.next()));
            assert_eq!(two.ask(&mut holders, at(94)), ["c"]);
        }
        assert_eq!(one.ask(&mut holders, at(95)), ["a", "b"]);
    }

    /// Found by the simulator: sharing, seed 3405.
    #[test]
    fn inv_19_a_late_question_does_not_shut_out_the_present_start() {
        let mut one = Asker::new("fp1");
        let mut late = one.clone();
        one.restart();
        // This node was not there before.
        let mut holders = holders();
        one.ask(&mut holders, at(80));
        assert!(holders.on_request(at(81), &late.next()));
        assert!(!holders.on_request(at(82), &one.0), "it has come before");
        assert_eq!(one.ask(&mut holders, at(90)), ["a", "b", "c"]);
        assert_eq!(one.ask(&mut holders, at(95)), ["a", "b", "c"]);
    }

    #[test]
    fn inv_12_a_device_in_hand_at_a_cabinet_stays_there() {
        let mut holders = holders();
        let mut two = Asker::new("fp2");
        let in_hand = About {
            in_hand: Some(field("fp1")),
            ..About::default()
        };
        assert_eq!(two.ask_about(&mut holders, at(90), in_hand), [""; 0]);
        assert_eq!(two.ask(&mut holders, at(95)).len(), 3);
    }

    #[test]
    fn inv_08_a_device_is_not_taken_from_a_home_that_does_not_share_it() {
        let mut holders = holders();
        let (mut one, mut two) = (Asker::new("fp1"), Asker::new("fp2"));
        one.0.shared = vec!["b".into()];
        one.0.able = vec!["b".into()];
        one.ask(&mut holders, at(1));
        two.ask(&mut holders, at(1));
        assert_eq!(two.ask(&mut holders, at(200)), ["b", "c"]);

        // One of the release before does not ask at all, but reports.
        let mut holders = self::holders();
        let reported = About {
            reported_by: Some(field("fp1")),
            ..About::default()
        };
        let mut two = Asker::new("fp2");
        assert_eq!(two.ask_about(&mut holders, at(300), reported), ["c"]);
    }
}
