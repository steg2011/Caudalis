//! The basic encoding rules, as far as SNMP uses them (RFC 1157, 3.2.2): one octet of tag,
//! definite lengths, and strings in one piece.

pub const INTEGER: u8 = 0x02;
pub const OCTETS: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const SEQUENCE: u8 = 0x30;
pub const IP_ADDRESS: u8 = 0x40;
pub const COUNTER: u8 = 0x41;
pub const GAUGE: u8 = 0x42;
pub const TIME_TICKS: u8 = 0x43;
pub const OPAQUE: u8 = 0x44;

/// RFC 1157 sets no limit. This is that of its successor.
const LONGEST_OID: usize = 128;

/// Takes the elements of a buffer apart, one after the other.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    /// The next element: its tag and its contents. None if it is not a whole one.
    pub fn element(&mut self) -> Option<(u8, &'a [u8])> {
        let (&[tag, first], mut rest) = self.0.split_first_chunk::<2>()?;
        if tag & 0x1F == 0x1F {
            return None;
        }
        let length = if first < 0x80 {
            usize::from(first)
        } else {
            // 0x80 is the indefinite form. A length may have more octets than it needs, but one
            // of four fills any datagram.
            let count = usize::from(first & 0x7F);
            if !(1..=4).contains(&count) {
                return None;
            }
            let (octets, after) = rest.split_at_checked(count)?;
            rest = after;
            octets
                .iter()
                .fold(0, |length, octet| length << 8 | usize::from(*octet))
        };
        let (contents, rest) = rest.split_at_checked(length)?;
        self.0 = rest;
        Some((tag, contents))
    }

    pub fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        self.element()
            .and_then(|(found, contents)| (found == tag).then_some(contents))
    }

    pub fn ended(&self) -> bool {
        self.0.is_empty()
    }
}

/// An element with its tag and length.
pub fn element(tag: u8, contents: &[u8]) -> Vec<u8> {
    let length = contents.len();
    let mut out = vec![tag];
    if length < 0x80 {
        out.push(length as u8);
    } else {
        let octets = length.to_be_bytes();
        let skip = octets.iter().take_while(|octet| **octet == 0).count();
        out.push(0x80 | (octets.len() - skip) as u8);
        out.extend(octets.iter().skip(skip));
    }
    out.extend(contents);
    out
}

/// A value as it is on the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub tag: u8,
    pub contents: Vec<u8>,
}

/// Whether the contents are an integer in as few octets as it takes. BER allows no more.
fn integer_is_minimal(contents: &[u8]) -> bool {
    match contents {
        [] => false,
        [_] => true,
        [0x00, second, ..] => second & 0x80 != 0,
        [0xFF, second, ..] => second & 0x80 == 0,
        _ => true,
    }
}

impl Value {
    pub fn integer(value: impl Into<i64>) -> Self {
        let octets = value.into().to_be_bytes();
        let mut contents = &octets[..];
        while let [_, rest @ ..] = contents
            && !integer_is_minimal(contents)
        {
            contents = rest;
        }
        Self {
            tag: INTEGER,
            contents: contents.to_vec(),
        }
    }

    pub fn octets(contents: impl Into<Vec<u8>>) -> Self {
        Self {
            tag: OCTETS,
            contents: contents.into(),
        }
    }

    pub fn counter(value: u32) -> Self {
        Self {
            tag: COUNTER,
            ..Self::integer(value)
        }
    }

    pub fn ip_address(address: [u8; 4]) -> Self {
        Self {
            tag: IP_ADDRESS,
            contents: address.to_vec(),
        }
    }

    /// Reads one of the types that an SNMP variable can have.
    pub fn read(reader: &mut Reader<'_>) -> Option<Self> {
        let (tag, contents) = reader.element()?;
        let sound = match tag {
            INTEGER | COUNTER | GAUGE | TIME_TICKS => integer_is_minimal(contents),
            OCTETS | OPAQUE => true,
            NULL => contents.is_empty(),
            OID => read_oid(contents).is_some(),
            IP_ADDRESS => contents.len() == 4,
            _ => false,
        };
        sound.then(|| Self {
            tag,
            contents: contents.to_vec(),
        })
    }

    pub fn write(&self) -> Vec<u8> {
        element(self.tag, &self.contents)
    }

    /// The number, if it is an integer that is not absurdly long.
    pub fn as_integer(&self) -> Option<i64> {
        let negative = self.contents.first()? & 0x80 != 0;
        (self.tag == INTEGER && self.contents.len() <= 8).then(|| {
            self.contents
                .iter()
                .fold(if negative { -1 } else { 0 }, |value, octet| {
                    value << 8 | i64::from(*octet)
                })
        })
    }
}

/// The name of an object.
pub type Oid = Vec<u32>;

pub fn read_oid(contents: &[u8]) -> Option<Oid> {
    let mut oid = Vec::new();
    let mut part = 0_u32;
    let mut inside = false;
    for octet in contents {
        // The first octet of a part must not be a leading zero.
        if !inside && *octet == 0x80 {
            return None;
        }
        part = part.checked_mul(0x80)? | u32::from(octet & 0x7F);
        inside = octet & 0x80 != 0;
        if !inside {
            if oid.is_empty() {
                let first = (part / 40).min(2);
                oid.extend([first, part - first * 40]);
            } else {
                oid.push(part);
            }
            part = 0;
        }
    }
    (!inside && !oid.is_empty() && oid.len() <= LONGEST_OID).then_some(oid)
}

pub fn write_oid(oid: &[u32]) -> Vec<u8> {
    let mut contents = Vec::new();
    let (first, rest) = match oid {
        [first, second, rest @ ..] => (first.saturating_mul(40).saturating_add(*second), rest),
        _ => (0, &[][..]),
    };
    for part in std::iter::once(&first).chain(rest) {
        for shift in [28, 21, 14, 7] {
            if part >> shift != 0 {
                contents.push((part >> shift & 0x7F) as u8 | 0x80);
            }
        }
        contents.push((part & 0x7F) as u8);
    }
    contents
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn integers_as_short_as_they_get() {
        for (number, octets) in [
            (0, &[0][..]),
            (127, &[0x7F]),
            (128, &[0, 0x80]),
            (256, &[1, 0]),
            (-1, &[0xFF]),
            (-128, &[0x80]),
            (-129, &[0xFF, 0x7F]),
            (4_294_967_295, &[0, 0xFF, 0xFF, 0xFF, 0xFF]),
        ] {
            let value = Value::integer(number);
            assert_eq!(value.contents, octets, "{number}");
            assert_eq!(value.as_integer(), Some(number));
        }
        for long in [&[2, 0][..], &[2, 2, 0, 1], &[2, 2, 0xFF, 0x80]] {
            assert_eq!(Value::read(&mut Reader(long)), None, "{long:?}");
        }
    }

    #[test]
    fn lengths() {
        // The indefinite form, one longer than the buffer, and one of too many octets.
        for wrong in [
            &[4, 0x80, 0, 0][..],
            &[4, 2, 0],
            &[4, 0x85, 0, 0, 0, 0, 0],
            &[0x1F, 1, 0],
            &[4],
        ] {
            assert!(Reader(wrong).element().is_none(), "{wrong:?}");
        }
        // The long form where the short one would do.
        assert_eq!(
            Reader(&[4, 0x82, 0, 1, 9]).element(),
            Some((4, &[9_u8][..]))
        );
        assert_eq!(element(4, &[0; 200])[..3], [4, 0x81, 200]);
        assert_eq!(element(4, &[0; 300])[..4], [4, 0x82, 1, 44]);
    }

    #[test]
    fn names() {
        let oid = [1, 3, 6, 1, 4, 1, 1206, 4, 2, 3];
        let octets = [0x2B, 6, 1, 4, 1, 0x89, 0x36, 4, 2, 3];
        assert_eq!(write_oid(&oid), octets);
        assert_eq!(read_oid(&octets).unwrap(), oid);
        // Empty, cut off, with a leading zero, and larger than 32 bits.
        for wrong in [
            &[][..],
            &[0x2B, 0x89],
            &[0x2B, 0x80, 1],
            &[0x2B, 0x90, 0x80, 0x80, 0x80, 0],
        ] {
            assert_eq!(read_oid(wrong), None, "{wrong:?}");
        }
    }

    proptest! {
        #[test]
        fn what_is_written_can_be_read(number: i64, octets: Vec<u8>, rest: Vec<u32>) {
            let oid: Vec<_> = [1, 3].into_iter().chain(rest).collect();
            let name = Value { tag: OID, contents: write_oid(&oid) };
            let values = [Value::integer(number), Value::octets(octets), name];
            let bytes: Vec<_> = values.iter().flat_map(Value::write).collect();
            let mut reader = Reader(&bytes);
            prop_assert_eq!(Value::read(&mut reader).unwrap().as_integer(), Some(number));
            prop_assert_eq!(&Value::read(&mut reader).unwrap(), &values[1]);
            prop_assert_eq!(read_oid(reader.expect(OID).unwrap()).unwrap(), oid);
            prop_assert!(reader.ended());
        }

        #[test]
        fn any_bytes(bytes: Vec<u8>) {
            let mut reader = Reader(&bytes);
            while Value::read(&mut reader).is_some() {}
            read_oid(&bytes);
        }
    }
}
