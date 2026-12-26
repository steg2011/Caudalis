use caudalis_proto::Now;

use crate::application::Application;
use crate::codes::{fault, mi};
use crate::crc::crc16;
use crate::model::Model;
use crate::plan::Item;

/// Name, kind and version of the maker.
const MANUFACTURER: [u8; 10] = *b"CAUDSIM001";

/// The level that a sign says it has while it dims itself. We have no daylight to measure.
const AUTOMATIC_LEVEL: u8 = 8;

/// The replies that tell the state. Each count is of at most 255 signs, so it fits in a byte.
impl Application {
    fn count(&self) -> u8 {
        u8::try_from(self.signs.len()).unwrap_or(u8::MAX)
    }

    /// The Sign Status Reply (3.6.3.7).
    pub fn status(&self, online: bool, now: Now) -> Vec<u8> {
        let mut reply = vec![mi::STATUS_REPLY, u8::from(online), self.error];
        reply.extend(self.time(now));
        reply.extend(self.store.checksum().to_be_bytes());
        reply.extend([self.faults.shown(), self.count()]);
        for (id, sign) in (1..=u8::MAX).zip(&self.signs) {
            let shown = self.shown(sign, now);
            // The frame of a message whose turn it is, and none in a transition.
            let (_, frame) = self.lit(shown);
            let message = match shown.item {
                Item::Message(id) => id,
                Item::Blank | Item::Frame(_) => 0,
            };
            let store = &self.store;
            reply.extend([
                id,
                sign.faults.shown(),
                u8::from(sign.enabled),
                frame,
                store.frame(frame).map_or(0, |frame| frame.revision),
                message,
                store.message(message).map_or(0, |message| message.revision),
                shown.plan,
                store.plan(shown.plan).map_or(0, |plan| plan.revision),
            ]);
        }
        reply
    }

    /// The Sign Extended Status Reply (3.6.3.29), only for a master with a session.
    pub fn extended_status(&self, now: Now) -> Vec<u8> {
        let mut reply = vec![mi::EXTENDED_STATUS_REPLY, 1, self.error];
        reply.extend(MANUFACTURER);
        reply.extend(self.time(now));
        reply.extend([self.faults.shown(), self.count()]);
        for (id, sign) in (1..=u8::MAX).zip(&self.signs) {
            let (rows, columns) = sign.model.size();
            // Eight modules of LEDs in every sign, a bit for each that is broken.
            let modules = if sign.faults.has(fault::MULTI_LED) {
                0b11
            } else {
                u8::from(sign.faults.has(fault::SINGLE_LED))
            };
            reply.extend([
                id,
                u8::from(!sign.model.is_text()),
                rows,
                columns,
                sign.faults.shown(),
                u8::from(sign.dimming.is_some()),
                sign.dimming.unwrap_or(AUTOMATIC_LEVEL),
                1,
                modules,
            ]);
        }
        reply.extend(crc16(reply.iter().copied()).to_be_bytes());
        reply
    }

    /// The Sign Configuration Reply (3.6.3.32). There is no interlocking, so no signature.
    pub fn configuration(&self) -> Vec<u8> {
        let mut reply = vec![mi::CONFIGURATION_REPLY];
        reply.extend(MANUFACTURER);
        reply.push(self.count());
        for (id, sign) in (1..=u8::MAX).zip(&self.signs) {
            let (rows, columns) = sign.model.size();
            let kind = match sign.model {
                Model::Vms { .. } => 0,
                Model::Vss { .. } => 1,
                Model::Lums { .. } => 2,
            };
            reply.extend([id, 1, id, kind, 0, columns, 0, rows, 0]);
        }
        reply
    }

    /// The Report Enabled Plans (3.6.3.20). It has room for 255.
    pub fn enabled_plans(&self) -> Vec<u8> {
        let groups = (1..=u8::MAX).zip(&self.signs);
        let mut entries: Vec<_> = groups
            .flat_map(|(group, sign)| sign.plans.iter().map(move |plan| [group, *plan]))
            .collect();
        entries.truncate(u8::MAX.into());
        let count = u8::try_from(entries.len()).unwrap_or(u8::MAX);
        let mut reply = vec![mi::REPORT_ENABLED_PLANS, count];
        reply.extend(entries.as_flattened());
        reply
    }

    /// The Fault Log Reply (3.6.3.26).
    pub fn fault_log(&self) -> Vec<u8> {
        let entries = self.log.entries();
        let count = u8::try_from(entries.len()).unwrap_or(u8::MAX);
        let mut reply = vec![mi::FAULT_LOG_REPLY, count];
        for entry in entries {
            reply.extend([entry.device, entry.number]);
            reply.extend(entry.time);
            reply.extend([entry.code, u8::from(entry.onset)]);
        }
        reply
    }
}
