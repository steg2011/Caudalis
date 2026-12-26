//! As much of SNMP version 1 as the driver needs (RFC 1157): it asks and sets, and reads the answer.

use crate::objects::label;

const INTEGER: u8 = 0x02;
const OCTETS: u8 = 0x04;
const NULL: u8 = 0x05;
const OBJECT: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const GET: u8 = 0xA0;
const RESPONSE: u8 = 0xA2;
const SET: u8 = 0xA3;

/// The name of an object.
pub(crate) type Name = Vec<u32>;

/// What is in an object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Number(i64),
    Octets(Vec<u8>),
    /// Of a kind that the driver has no use for.
    Other,
}

impl Value {
    pub fn number(&self) -> Option<i64> {
        match self {
            Value::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub fn octets(&self) -> Option<&[u8]> {
        match self {
            Value::Octets(octets) => Some(octets),
            _ => None,
        }
    }
}

/// Why a sign did not carry out a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    TooBig,
    NoSuchName,
    BadValue,
    /// `genErr`, `readOnly`, or a number that nobody knows.
    General,
}

/// What a sign answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub id: i32,
    pub values: Result<Vec<(Name, Value)>, Error>,
}

fn field(tag: u8, content: &[u8]) -> Vec<u8> {
    let length = content.len();
    let mut out = vec![tag];
    if let Ok(length @ 0..=0x7F) = u8::try_from(length) {
        out.push(length);
    } else {
        let bytes = length.to_be_bytes();
        let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
        let count = u8::try_from(bytes.len() - zeros).unwrap_or(0);
        out.push(0x80 | count);
        out.extend(&bytes[zeros..]);
    }
    out.extend(content);
    out
}

fn integer(number: i64) -> Vec<u8> {
    let bytes = number.to_be_bytes();
    let mut from = 0;
    // As short as it can be: the first nine bits are not all the same.
    while from < 7 && matches!((bytes[from], bytes[from + 1] >> 7), (0, 0) | (0xFF, 1)) {
        from += 1;
    }
    field(INTEGER, &bytes[from..])
}

fn object(name: &[u32]) -> Vec<u8> {
    let (first, rest) = name.split_at(name.len().min(2));
    let first = match first {
        [a, b] => a * 40 + b,
        _ => 0,
    };
    let mut content = Vec::new();
    for number in std::iter::once(&first).chain(rest) {
        for shift in (1..5).rev().map(|sevens| sevens * 7) {
            if number >> shift != 0 {
                content.push(0x80 | u8::try_from(number >> shift & 0x7F).unwrap_or(0));
            }
        }
        content.push(u8::try_from(number & 0x7F).unwrap_or(0));
    }
    field(OBJECT, &content)
}

fn message(kind: u8, community: &str, id: i32, bindings: Vec<Vec<u8>>) -> Vec<u8> {
    let bindings: Vec<_> = bindings.iter().flat_map(|b| field(SEQUENCE, b)).collect();
    let request = [
        integer(id.into()),
        integer(0),
        integer(0),
        field(SEQUENCE, &bindings),
    ];
    let content = [
        integer(0),
        field(OCTETS, community.as_bytes()),
        field(kind, &request.concat()),
    ];
    field(SEQUENCE, &content.concat())
}

/// Asks for objects.
pub(crate) fn get(community: &str, id: i32, names: &[Name]) -> Vec<u8> {
    let bindings = names.iter().map(|name| [object(name), field(NULL, &[])]);
    let bindings = bindings.map(|binding| binding.concat()).collect();
    message(GET, community, id, bindings)
}

/// Sets objects, all of them or none.
pub(crate) fn set(community: &str, id: i32, bindings: &[(Name, Value)]) -> Vec<u8> {
    let bindings = bindings.iter().map(|(name, value)| {
        let value = match value {
            Value::Number(number) => integer(*number),
            Value::Octets(octets) => field(OCTETS, octets),
            Value::Other => field(NULL, &[]),
        };
        [object(name), value].concat()
    });
    message(SET, community, id, bindings.collect())
}

/// Takes one field off the front.
fn take<'a>(bytes: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (tag, rest) = bytes.split_first()?;
    let (length, rest) = rest.split_first()?;
    let (length, rest) = match length {
        0..=0x7F => (usize::from(*length), rest),
        // A length of up to four bytes.
        0x81..=0x84 => {
            let (length, rest) = rest.split_at_checked(usize::from(length & 0x7F))?;
            let length = length.iter().fold(0, |sum, b| sum << 8 | usize::from(*b));
            (length, rest)
        }
        _ => return None,
    };
    let (content, rest) = rest.split_at_checked(length)?;
    *bytes = rest;
    Some((*tag, content))
}

fn take_a<'a>(tag: u8, bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    take(bytes)
        .filter(|(found, _)| *found == tag)
        .map(|(_, content)| content)
}

fn number(content: &[u8], signed: bool) -> Option<i64> {
    let first = *content.first()?;
    if content.len() > 8 {
        return None;
    }
    let start = if signed && first >= 0x80 { -1 } else { 0 };
    Some(content.iter().fold(start, |n, b| n << 8 | i64::from(*b)))
}

fn take_number(bytes: &mut &[u8]) -> Option<i64> {
    number(take_a(INTEGER, bytes)?, true)
}

fn name(content: &[u8]) -> Option<Name> {
    let mut numbers = Vec::new();
    let mut number = 0u32;
    for byte in content {
        number = number.checked_mul(128)? | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            numbers.push(number);
            number = 0;
        }
    }
    let first = numbers.first_mut()?;
    let area = (*first / 40).min(2);
    *first -= area * 40;
    numbers.insert(0, area);
    Some(numbers)
}

/// A request or an answer in words, for people. The community name, which is a secret, is not in it.
pub fn describe(bytes: &[u8]) -> Option<String> {
    let mut bytes = bytes;
    let mut content = take_a(SEQUENCE, &mut bytes)?;
    take_number(&mut content)?;
    take_a(OCTETS, &mut content)?;
    let (kind, mut request) = take(&mut content)?;
    take_number(&mut request)?;
    let error = take_number(&mut request)?;
    take_number(&mut request)?;
    if error != 0 {
        return Some(format!("Error {error}"));
    }
    let mut bindings = take_a(SEQUENCE, &mut request)?;
    let mut parts = Vec::new();
    while !bindings.is_empty() {
        let mut binding = take_a(SEQUENCE, &mut bindings)?;
        let name = label(&name(take_a(OBJECT, &mut binding)?)?);
        parts.push(match take(&mut binding)? {
            (INTEGER, content) => format!("{name} = {}", number(content, true)?),
            (OCTETS, content) => format!("{name} = {}", in_words(content)),
            _ => name,
        });
    }
    let kind = match kind {
        GET => "Get",
        SET => "Set",
        RESPONSE => "Answer",
        _ => return None,
    };
    Some(format!("{kind} {}", parts.join(", ")))
}

fn in_words(octets: &[u8]) -> String {
    const MOST: usize = 16;
    match std::str::from_utf8(octets) {
        Ok(text) if !text.contains(|c: char| c.is_control()) => format!("\"{text}\""),
        _ if octets.len() > MOST => format!("{} bytes", octets.len()),
        _ => {
            let bytes: Vec<_> = octets.iter().map(|byte| format!("{byte:02X}")).collect();
            bytes.join(" ")
        }
    }
}

/// Reads an answer. `None` for anything else.
pub(crate) fn answer(mut bytes: &[u8], community: &str) -> Option<Answer> {
    let mut content = take_a(SEQUENCE, &mut bytes)?;
    if !bytes.is_empty()
        || take_number(&mut content)? != 0
        || take_a(OCTETS, &mut content)? != community.as_bytes()
    {
        return None;
    }
    let mut response = take_a(RESPONSE, &mut content)?;
    let id = i32::try_from(take_number(&mut response)?).ok()?;
    let error = match take_number(&mut response)? {
        0 => None,
        1 => Some(Error::TooBig),
        2 => Some(Error::NoSuchName),
        3 => Some(Error::BadValue),
        _ => Some(Error::General),
    };
    take_number(&mut response)?;
    if let Some(error) = error {
        return Some(Answer {
            id,
            values: Err(error),
        });
    }
    let mut bindings = take_a(SEQUENCE, &mut response)?;
    let mut values = Vec::new();
    while !bindings.is_empty() {
        let mut binding = take_a(SEQUENCE, &mut bindings)?;
        let name = name(take_a(OBJECT, &mut binding)?)?;
        let value = match take(&mut binding)? {
            (INTEGER, content) => Value::Number(number(content, true)?),
            // Counters, gauges and times.
            (0x41..=0x43, content) => Value::Number(number(content, false)?),
            (OCTETS, content) => Value::Octets(content.to_vec()),
            _ => Value::Other,
        };
        values.push((name, value));
    }
    Some(Answer {
        id,
        values: Ok(values),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// A well-known request: the name of a system, from the community `public`.
    #[test]
    fn a_request_byte_for_byte() {
        let name = vec![1, 3, 6, 1, 2, 1, 1, 5, 0];
        let expected = [
            0x30, 0x26, 0x02, 0x01, 0x00, 0x04, 0x06, b'p', b'u', b'b', b'l', b'i', b'c', 0xA0,
            0x19, 0x02, 0x01, 0x01, 0x02, 0x01, 0x00, 0x02, 0x01, 0x00, 0x30, 0x0E, 0x30, 0x0C,
            0x06, 0x08, 0x2B, 0x06, 0x01, 0x02, 0x01, 0x01, 0x05, 0x00, 0x05, 0x00,
        ];
        assert_eq!(get("public", 1, &[name]), expected);
    }

    #[test]
    fn numbers_are_as_short_as_they_can_be() {
        for (value, bytes) in [
            (0, &[0][..]),
            (127, &[0x7F]),
            (128, &[0, 0x80]),
            (65_535, &[0, 0xFF, 0xFF]),
            (-1, &[0xFF]),
            (-129, &[0xFF, 0x7F]),
        ] {
            assert_eq!(integer(value), field(INTEGER, bytes));
            assert_eq!(number(bytes, true), Some(value));
        }
    }

    /// The bytes of an answer, made from those of a request.
    fn as_answer(mut request: Vec<u8>, community: &str) -> Vec<u8> {
        let at = request.windows(2 + community.len());
        let text = field(OCTETS, community.as_bytes());
        let at = at.clone().position(|w| w == text).unwrap() + text.len();
        request[at] = RESPONSE;
        request
    }

    proptest! {
        #[test]
        fn an_answer_is_read_as_it_was_written(
            id in any::<i32>(),
            values in prop::collection::vec((
                prop::collection::vec(any::<u32>(), 0..12),
                prop_oneof![
                    any::<i32>().prop_map(|n| Value::Number(n.into())),
                    prop::collection::vec(any::<u8>(), 0..300).prop_map(Value::Octets),
                ],
            ), 0..4),
        ) {
            let values: Vec<_> = values
                .into_iter()
                .map(|(rest, value)| ([vec![1, 3], rest].concat(), value))
                .collect();
            let bytes = as_answer(set("a", id, &values), "a");
            prop_assert_eq!(answer(&bytes, "a"), Some(Answer { id, values: Ok(values) }));
            prop_assert_eq!(answer(&bytes, "b"), None);
            prop_assert_eq!(answer(&bytes[..bytes.len() - 1], "a"), None);
        }

        #[test]
        fn no_bytes_make_it_panic(bytes in prop::collection::vec(any::<u8>(), 0..80)) {
            let _ = answer(&bytes, "a");
            let inside = field(SEQUENCE, &[integer(0), field(OCTETS, b"a"), field(RESPONSE, &bytes)].concat());
            let _ = answer(&inside, "a");
        }
    }
}
