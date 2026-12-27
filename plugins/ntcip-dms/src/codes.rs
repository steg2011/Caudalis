//! What the numbers of a sign mean for the platform.

use std::net::Ipv4Addr;

/// The number for `syntaxMULTI`, which has details in another object.
const SYNTAX_IN_ACTIVATION: i64 = 8;
const SYNTAX_IN_VALIDATION: i64 = 5;

/// Why a sign did not show a message, for an operator to read (5.7.17, 5.7.18).
pub(crate) fn activation(error: i64, syntax: i64) -> String {
    let reason = match error {
        3 => "something more important is on the sign",
        4..=7 => "the sign has lost the message",
        SYNTAX_IN_ACTIVATION => return self::syntax(syntax),
        9 => "somebody at the sign has taken it over",
        _ => return format!("the sign refuses it, error {error}"),
    };
    reason.to_owned()
}

/// Whether it is worth defining the message and its picture once more.
pub(crate) fn is_lost(error: i64, syntax: i64) -> bool {
    matches!(error, 4..=7) || error == SYNTAX_IN_ACTIVATION && matches!(syntax, 14 | 15)
}

/// What has a sign show a message (5.6.8.5 and 5.7.3): for how many minutes, how important it is, the memory, row and
/// checksum of the message, and who asks.
pub(crate) fn activation_code(
    minutes: u16,
    priority: u8,
    (memory, row, sum): (u8, u16, u16),
    address: Ipv4Addr,
) -> Vec<u8> {
    let (minutes, row, sum) = (minutes.to_be_bytes(), row.to_be_bytes(), sum.to_be_bytes());
    let head = [minutes[0], minutes[1], priority, memory];
    [&head[..], &row, &sum, &address.octets()].concat()
}

/// Why a sign did not accept a message (5.6.9).
pub(crate) fn validation(error: i64, syntax: i64) -> String {
    match error {
        SYNTAX_IN_VALIDATION => self::syntax(syntax),
        _ => format!("the sign does not accept the message, error {error}"),
    }
}

fn syntax(error: i64) -> String {
    let reason = match error {
        3 | 4 | 11 => "the sign does not know this kind of message",
        5 => "it does not fit on the sign",
        6 => "the sign does not have the font",
        7 => "the text has a character that the sign cannot show",
        14 | 15 => "the sign has lost the picture",
        _ => return format!("the sign cannot show the message, error {error}"),
    };
    reason.to_owned()
}

/// The bit for failed pixels in the summary of errors.
pub(crate) const PIXELS: i64 = 1 << 5;

/// The faults in these errors that leave a sign faulty, apart from failed pixels (5.11.2.1.1, and A10 of spec 040).
/// In words, for an operator to read.
pub(crate) fn faults(errors: i64) -> Vec<&'static str> {
    const BAD: [(u8, &str); 5] = [
        (2, "power"),
        (4, "lamps"),
        (8, "controller"),
        (11, "critical temperature"),
        (12, "rotor"),
    ];
    let bad = BAD.iter().filter(|(bit, _)| errors >> bit & 1 == 1);
    bad.map(|(_, fault)| *fault).collect()
}
