//! What the error codes mean for the platform (TSI-SP-003 5.0, Appendix C).

/// Why a controller rejects a command, for an operator to read (C.1).
pub(crate) fn rejection(code: u8) -> String {
    let reason = match code {
        0x01 => "the session has ended",
        0x02..=0x04 => "the controller could not read the command",
        0x05 => "the text has a character that the sign cannot show",
        0x06 => "it does not fit on the sign",
        0x07 | 0x08 => "the controller does not know this command",
        0x09 => "the sign is switched off",
        0x0A => "the controller has no such sign",
        0x0B => "the sign does not have this font",
        0x0C | 0x1F => "the sign does not have this colour",
        0x0F => "the frame is in use",
        0x10 => "somebody at the cabinet has taken over the sign",
        0x11 => "the sign has no such lanterns or ring",
        0x13 => "the controller has lost the frame",
        0x16 | 0x17 => "the size of the sign is not the one in the configuration",
        0x21 => "the password is wrong",
        0x22 | 0x23 => "the controller does not allow this beside the other signs",
        _ => return format!("the controller refuses it, code {code:02X}"),
    };
    reason.to_owned()
}

/// Whether a sign with this fault can still be read (C.2). A8 of spec 039: only what surely leaves the display alone is
/// listed, and any other code counts as a faulty sign.
pub(crate) fn readable(fault: u8) -> bool {
    matches!(
        fault,
        // None, a silence of the driver, batteries, one LED, temperature.
        0x00 | 0x02 | 0x04 | 0x07 | 0x09 | 0x0A | 0x0D | 0x0E | 0x14
        // The door, the charger, vibration, secondary power.
        | 0x24 | 0x27 | 0x29 | 0x2A
    )
}
