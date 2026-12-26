//! SNMP version 1 messages (RFC 1157, 4).

use crate::ber::{
    INTEGER, OCTETS, OID, Oid, Reader, SEQUENCE, Value, element, read_oid, write_oid,
};

const VERSION_1: &[u8] = &[0];
const GET: u8 = 0xA0;
const GET_NEXT: u8 = 0xA1;
const RESPONSE: u8 = 0xA2;
const SET: u8 = 0xA3;

/// The longest message that it sends: what fits into one Ethernet frame. RFC 1157 asks for 484
/// octets at least.
pub const LONGEST: usize = 1472;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Get,
    GetNext,
    Set,
}

/// The values of error-status. RFC 1157 also has readOnly, and then has no use for it: 4.1.5
/// answers noSuchName to a SET of an object that cannot be set. Annex C.3.13.11 of the document
/// expects readOnly for a community without the right to write, but there is none here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NoError = 0,
    TooBig = 1,
    NoSuchName = 2,
    BadValue = 3,
    GenErr = 5,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub name: Oid,
    pub value: Value,
}

/// A request that an agent can answer.
#[derive(Clone, Debug)]
pub struct Request {
    pub community: Vec<u8>,
    pub operation: Operation,
    /// The contents of request-id. The answer repeats them.
    id: Vec<u8>,
    pub bindings: Vec<Binding>,
}

impl Request {
    /// None for whatever gets no answer: anything that is not a whole message of version 1 with
    /// one of the three requests in it. Bytes after the message make it unsound too.
    pub fn read(datagram: &[u8]) -> Option<Self> {
        let mut outside = Reader(datagram);
        let mut message = Reader(outside.expect(SEQUENCE)?);
        if !outside.ended() || message.expect(INTEGER)? != VERSION_1 {
            return None;
        }
        let community = message.expect(OCTETS)?.to_vec();
        let (tag, contents) = message.element()?;
        let operation = match tag {
            GET => Operation::Get,
            GET_NEXT => Operation::GetNext,
            SET => Operation::Set,
            _ => return None,
        };
        let mut pdu = Reader(contents);
        let mut number = || Value::read(&mut pdu).filter(|value| value.tag == INTEGER);
        // The two after the identifier are the errors, which say nothing in a request.
        let (id, _, _) = (number()?, number()?, number()?);
        let mut list = Reader(pdu.expect(SEQUENCE)?);
        if !message.ended() || !pdu.ended() {
            return None;
        }
        let mut bindings = Vec::new();
        while !list.ended() {
            let mut binding = Reader(list.expect(SEQUENCE)?);
            bindings.push(Binding {
                name: read_oid(binding.expect(OID)?)?,
                value: Value::read(&mut binding)?,
            });
            if !binding.ended() {
                return None;
            }
        }
        Some(Self {
            community,
            operation,
            id: id.contents,
            bindings,
        })
    }

    /// The answer with these variables.
    fn write(&self, status: Status, index: usize, bindings: &[Binding]) -> Vec<u8> {
        let list: Vec<_> = bindings
            .iter()
            .flat_map(|Binding { name, value }| {
                element(
                    SEQUENCE,
                    &[element(OID, &write_oid(name)), value.write()].concat(),
                )
            })
            .collect();
        // An index that does not fit has already made the message too big.
        let index = u32::try_from(index).unwrap_or(0);
        let pdu = [
            element(INTEGER, &self.id),
            Value::integer(status as u8).write(),
            Value::integer(index).write(),
            element(SEQUENCE, &list),
        ];
        let message = [
            element(INTEGER, VERSION_1),
            element(OCTETS, &self.community),
            element(RESPONSE, &pdu.concat()),
        ];
        element(SEQUENCE, &message.concat())
    }

    /// Whether an answer with these variables would be longer than it can send.
    pub fn too_big(&self, bindings: &[Binding]) -> bool {
        self.write(Status::NoError, 0, bindings).len() > LONGEST
    }

    pub fn answer(&self, bindings: &[Binding]) -> Vec<u8> {
        if self.too_big(bindings) {
            self.refuse(Status::TooBig, 0)
        } else {
            self.write(Status::NoError, 0, bindings)
        }
    }

    /// The request as it came, with the error.
    pub fn refuse(&self, status: Status, index: usize) -> Vec<u8> {
        let answer = self.write(status, index, &self.bindings);
        if answer.len() <= LONGEST {
            answer
        } else {
            // Reading: RFC 1157 wants the variables of the request back even then, in a message
            // that is too long to be sent. Without them it can be.
            self.write(Status::TooBig, 0, &[])
        }
    }
}
