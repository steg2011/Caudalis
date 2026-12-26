use std::collections::BTreeMap;

use crate::crc::crc16;
use crate::frame::Frame;
use crate::message::Message;
use crate::plan::{Item, Plan};

/// Something stored, and the bytes of the message that set it: the master must get exactly
/// those back (3.6.3.24).
#[derive(Clone, Debug)]
struct Stored<T> {
    bytes: Vec<u8>,
    crc: u16,
    what: T,
}

type Shelf<T> = BTreeMap<u8, Stored<T>>;

/// The frames, messages and plans in the memory of the controller.
#[derive(Clone, Debug, Default)]
pub struct Store {
    frames: Shelf<Frame>,
    messages: Shelf<Message>,
    plans: Shelf<Plan>,
}

/// The three kinds, by their numbers in 3.6.3.24.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Frame,
    Message,
    Plan,
}

fn put<T>(shelf: &mut Shelf<T>, id: u8, bytes: &[u8], what: T) {
    let stored = Stored {
        bytes: bytes.to_vec(),
        crc: crc16(bytes.iter().copied()),
        what,
    };
    shelf.insert(id, stored);
}

fn crcs<T>(shelf: &Shelf<T>) -> impl Iterator<Item = u8> {
    shelf.values().flat_map(|stored| stored.crc.to_be_bytes())
}

impl Store {
    pub fn frame(&self, id: u8) -> Option<&Frame> {
        self.frames.get(&id).map(|stored| &stored.what)
    }

    pub fn message(&self, id: u8) -> Option<&Message> {
        self.messages.get(&id).map(|stored| &stored.what)
    }

    pub fn plan(&self, id: u8) -> Option<&Plan> {
        self.plans.get(&id).map(|stored| &stored.what)
    }

    pub fn put_frame(&mut self, id: u8, bytes: &[u8], frame: Frame) {
        put(&mut self.frames, id, bytes, frame);
    }

    pub fn put_message(&mut self, id: u8, bytes: &[u8], message: Message) {
        put(&mut self.messages, id, bytes, message);
    }

    pub fn put_plan(&mut self, id: u8, bytes: &[u8], plan: Plan) {
        put(&mut self.plans, id, bytes, plan);
    }

    /// The message that set it.
    pub fn bytes(&self, kind: Kind, id: u8) -> Option<&[u8]> {
        match kind {
            Kind::Frame => self.frames.get(&id).map(|stored| &stored.bytes),
            Kind::Message => self.messages.get(&id).map(|stored| &stored.bytes),
            Kind::Plan => self.plans.get(&id).map(|stored| &stored.bytes),
        }
        .map(Vec::as_slice)
    }

    /// The hardware checksum of the controller (3.6.3.7). The document leaves the method to the
    /// maker. This one covers all that is stored and nothing else, and is zero for nothing.
    pub fn checksum(&self) -> u16 {
        let all = crcs(&self.frames).chain(crcs(&self.messages));
        crc16(all.chain(crcs(&self.plans)))
    }

    /// Whether showing an item uses a frame.
    pub fn uses_frame(&self, item: Item, frame: u8) -> bool {
        match item {
            Item::Blank => false,
            Item::Frame(id) => id == frame,
            Item::Message(id) => self
                .message(id)
                .is_some_and(|message| message.frames().any(|part| part == frame)),
        }
    }
}
