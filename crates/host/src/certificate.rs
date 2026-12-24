use rustls::pki_types::CertificateDer;

/// The tags of a moment.
const SHORT_YEAR: u8 = 0x17;
const LONG_YEAR: u8 = 0x18;

/// When a certificate expires, in milliseconds since 1970. `None` if it is not one.
///
/// Reads only as much of the certificate (RFC 5280) as it needs. Whether it can be trusted is
/// not decided here.
pub fn expires(certificate: &CertificateDer) -> Option<u64> {
    const LIST: u8 = 0x30;
    const NUMBER: u8 = 0x02;
    const VERSION: u8 = 0xa0;
    let (signed, _) = element(certificate, LIST)?;
    let (said, _) = element(signed, LIST)?;
    // Absent in the first version.
    let rest = element(said, VERSION).map_or(said, |(_, rest)| rest);
    let (_, rest) = element(rest, NUMBER)?;
    let (_algorithm, rest) = element(rest, LIST)?;
    let (_issuer, rest) = element(rest, LIST)?;
    let (validity, _) = element(rest, LIST)?;
    // It may have begun long ago.
    let after = (element(validity, SHORT_YEAR).or_else(|| element(validity, LONG_YEAR)))?.1;
    time(after).map(|(ends, _)| ends)
}

/// The contents of the first element, and what follows it, if it has this tag.
fn element(bytes: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (first, rest) = bytes.split_first()?;
    let (length, rest) = rest.split_first()?;
    let (length, rest) = if *length < 0x80 {
        (usize::from(*length), rest)
    } else {
        let (digits, rest) = rest.split_at_checked(usize::from(length & 0x7f))?;
        let more = |sum: usize, digit: &u8| sum.checked_mul(256)?.checked_add((*digit).into());
        (digits.iter().try_fold(0, more)?, rest)
    };
    (*first == tag).then(|| rest.split_at_checked(length))?
}

/// A moment, and what follows it.
fn time(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let (year, text, rest) = if let Some((text, rest)) = element(bytes, SHORT_YEAR) {
        let (year, text) = text.split_at_checked(2)?;
        let year = number(year)?;
        (year + if year < 50 { 2_000 } else { 1_900 }, text, rest)
    } else {
        let (text, rest) = element(bytes, LONG_YEAR)?;
        let (year, text) = text.split_at_checked(4)?;
        (number(year)?, text, rest)
    };
    let digits = text.strip_suffix(b"Z").filter(|text| text.len() == 10)?;
    let parts: Option<Vec<u64>> = digits.chunks(2).map(number).collect();
    let [month, day, hour, minute, second] = *parts?.as_slice() else {
        return None;
    };
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_before(year, month, day)?;
    let seconds = ((days * 24 + hour) * 60 + minute) * 60 + second;
    Some((seconds * 1_000, rest))
}

fn number(digits: &[u8]) -> Option<u64> {
    let digits = str::from_utf8(digits).ok()?;
    let plain = digits.bytes().all(|digit| digit.is_ascii_digit());
    plain.then(|| digits.parse().ok())?
}

/// How many days have passed since 1970 began. `None` for dates before that.
fn days_before(year: u64, month: u64, day: u64) -> Option<u64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Counted from March, a leap day is the last of its year.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year.checked_sub(1)?, month + 9)
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    days.checked_sub(719_468)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use proptest::prelude::*;
    use rustls::pki_types::pem::PemObject;

    use super::*;

    /// Nobody has its key.
    pub const EXAMPLE: &str = "\
-----BEGIN CERTIFICATE-----
MIIBeDCCAR+gAwIBAgIUUR0bwyQQqM/3rxv9Gl/9pkTR/PgwCgYIKoZIzj0EAwIw
EjEQMA4GA1UEAwwHZXhhbXBsZTAeFw0yNjEyMjQxOTUxMTVaFw0yODAxMjgxOTUx
MTVaMBIxEDAOBgNVBAMMB2V4YW1wbGUwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNC
AATq+iLX2mkdGU/LefWWgyvAI82YPneOeIa8CS5GUH3pwbLPwDWS12zNYvmpyLaP
TZ1tqZ4a818t1LUbMD3I73N9o1MwUTAdBgNVHQ4EFgQUZGUfZ8R+wlJknXd9WVX5
Civ+aSkwHwYDVR0jBBgwFoAUZGUfZ8R+wlJknXd9WVX5Civ+aSkwDwYDVR0TAQH/
BAUwAwEB/zAKBggqhkjOPQQDAgNHADBEAiBvdK6WyWw4Cx6eX/SWMIhmRzJ5JNXs
25rjhApFgg3aPgIgdkYoyawM3bKV/lDiqv6pCuyzIhYWr/ki0frrSJJGDpk=
-----END CERTIFICATE-----
";
    pub const EXPIRES_MS: u64 = 1_832_701_875_000;

    /// Expires long after the other.
    const LATER: &str = "\
-----BEGIN CERTIFICATE-----
MIIBdjCCAR2gAwIBAgIUXcn8cXb7LAyMhgygvKXIUgunE80wCgYIKoZIzj0EAwIw
EDEOMAwGA1UEAwwFbGF0ZXIwIBcNMjYxMjI0MjAxNTU3WhgPMjA1MTA4MTUyMDE1
NTdaMBAxDjAMBgNVBAMMBWxhdGVyMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
B+QkA5KWvD1+Lgcv+MRkjamUxSmJ4xh9gBwKT+T0oAHQrHTTBhJz++WgPi+4v9s6
jERTXNVfSSMv5IURExgthqNTMFEwHQYDVR0OBBYEFJYQtMdretp0sc6y7EnR/2Hq
6wsqMB8GA1UdIwQYMBaAFJYQtMdretp0sc6y7EnR/2Hq6wsqMA8GA1UdEwEB/wQF
MAMBAf8wCgYIKoZIzj0EAwIDRwAwRAIgOYybHAM/UEAhx6c9ATICGdbw6Vau6HA+
tfUmcF76i3kCIF9WvCpHXu9xE2XNx3Gc+RgexzZgQz5g5lWF4Nyv7BMl
-----END CERTIFICATE-----
";

    /// What is in a file is good only for as long as all of it is.
    #[test]
    fn the_first_of_several_to_expire_counts() {
        let file = std::env::temp_dir().join(format!("caudalis-chain-{:x}", crate::random()));
        for chain in [[LATER, EXAMPLE], [EXAMPLE, LATER]] {
            std::fs::write(&file, chain.concat()).unwrap();
            assert_eq!(crate::expires_at(&file).unwrap(), EXPIRES_MS);
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_end_is_found() {
        let certificate = CertificateDer::from_pem_slice(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(expires(&certificate), Some(EXPIRES_MS));
    }

    #[test]
    fn both_kinds_of_time_are_read() {
        let time = |tag: u8, text: &str| {
            let length = u8::try_from(text.len()).unwrap();
            let bytes = [&[tag, length], text.as_bytes()].concat();
            super::time(&bytes).map(|(at, _)| crate::utc(at))
        };
        let read = |text: &str| Some(format!("{text}.000Z"));
        assert_eq!(time(0x17, "491231235959Z"), read("2049-12-31 23:59:59"));
        assert_eq!(time(0x17, "700101000000Z"), read("1970-01-01 00:00:00"));
        assert_eq!(time(0x18, "21000301000000Z"), read("2100-03-01 00:00:00"));
        assert_eq!(time(0x18, "20240229120000Z"), read("2024-02-29 12:00:00"));
        for wrong in [
            "500101000000Z",
            "271301000000Z",
            "2701010000Z",
            "27010100000+Z",
        ] {
            assert_eq!(time(0x17, wrong), None, "{wrong}");
        }
        for wrong in ["260101240000Z", "260101006000Z", "260101000060Z"] {
            assert_eq!(time(0x17, wrong), None, "{wrong}");
        }
    }

    proptest! {
        #[test]
        fn dates_go_there_and_back(day in 0u64..200_000) {
            let text = crate::date(day);
            let parts: Vec<u64> = text.split('-').map(|part| part.parse().unwrap()).collect();
            prop_assert_eq!(days_before(parts[0], parts[1], parts[2]), Some(day));
        }

        #[test]
        fn no_bytes_make_it_panic(
            cut in 0usize..600,
            changes in prop::collection::vec((0usize..600, any::<u8>()), 0..5),
        ) {
            let certificate = CertificateDer::from_pem_slice(EXAMPLE.as_bytes()).unwrap();
            let mut bytes = certificate.to_vec();
            for (at, byte) in changes {
                if let Some(old) = bytes.get_mut(at) {
                    *old = byte;
                }
            }
            bytes.truncate(cut);
            let _ = expires(&bytes.into());
        }
    }
}
