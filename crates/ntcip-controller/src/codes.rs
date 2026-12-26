//! The enumerations of the objects.

/// dmsMessageMemoryType (5.6.8.1).
pub mod memory {
    pub const PERMANENT: u8 = 2;
    pub const CHANGEABLE: u8 = 3;
    pub const VOLATILE: u8 = 4;
    pub const CURRENT: u8 = 5;
    pub const SCHEDULE: u8 = 6;
    pub const BLANK: u8 = 7;
}

/// dmsMessageStatus (5.6.8.9).
pub mod message {
    pub const NOT_USED: u8 = 1;
    pub const MODIFYING: u8 = 2;
    pub const VALIDATING: u8 = 3;
    pub const VALID: u8 = 4;
    pub const ERROR: u8 = 5;
    pub const MODIFY_REQ: i64 = 6;
    pub const VALIDATE_REQ: i64 = 7;
    pub const NOT_USED_REQ: i64 = 8;
}

/// dmsGraphicStatus (5.12.6.10).
pub mod graphic {
    pub const NOT_USED: u8 = 1;
    pub const MODIFYING: u8 = 2;
    pub const CALCULATING: u8 = 3;
    pub const READY: u8 = 4;
    pub const IN_USE: u8 = 5;
    pub const MODIFY_REQ: i64 = 7;
    pub const READY_REQ: i64 = 8;
    pub const NOT_USED_REQ: i64 = 9;
}

/// dmsColorScheme and dmsGraphicType (5.5.22, 5.12.6.6).
pub mod scheme {
    pub const ONE_BIT: u8 = 1;
    pub const CLASSIC: u8 = 3;
    pub const FULL: u8 = 4;
}

/// dmsControlMode (5.7.1).
pub mod mode {
    pub const LOCAL: u8 = 2;
    pub const CENTRAL: u8 = 4;
    pub const OVERRIDE: u8 = 5;
}

/// dmsMsgSourceMode (5.7.7).
pub mod source {
    pub const LOCAL: u8 = 2;
    pub const CENTRAL: u8 = 8;
    pub const SCHEDULER: u8 = 9;
    pub const POWER_RECOVERY: u8 = 10;
    pub const RESET: u8 = 11;
    pub const COMM_LOSS: u8 = 12;
    pub const END_DURATION: u8 = 14;
}

/// dmsValidateMessageError (5.6.9).
pub mod validation {
    pub const NONE: u8 = 2;
    pub const SYNTAX: u8 = 5;
}

/// dmsActivateMsgError (5.7.17).
pub mod activation {
    pub const OTHER: u8 = 1;
    pub const NONE: u8 = 2;
    pub const PRIORITY: u8 = 3;
    pub const STATUS: u8 = 4;
    pub const MEMORY_TYPE: u8 = 5;
    pub const NUMBER: u8 = 6;
    pub const CRC: u8 = 7;
    pub const SYNTAX: u8 = 8;
    pub const LOCAL_MODE: u8 = 9;
    pub const CENTRAL_MODE: u8 = 10;
    pub const OVERRIDE_MODE: u8 = 11;
}

/// dmsMultiSyntaxError (5.7.18).
pub mod syntax {
    pub const NONE: u8 = 2;
    pub const TAG: u8 = 3;
    pub const VALUE: u8 = 4;
    pub const TOO_BIG: u8 = 5;
    pub const FONT: u8 = 6;
    pub const CHARACTER: u8 = 7;
    pub const CONFLICT: u8 = 11;
    pub const PAGES: u8 = 12;
    pub const FONT_ID: u8 = 13;
    pub const GRAPHIC_ID: u8 = 14;
    pub const GRAPHIC: u8 = 15;
}

/// The justifications of tables 8 and 9 (6.4.10, 6.4.11), also the values of the defaults.
pub mod justify {
    /// Left, or top.
    pub const FIRST: u8 = 2;
    /// Centre, or middle.
    pub const MIDDLE: u8 = 3;
    /// Right, or bottom.
    pub const LAST: u8 = 4;
}

/// The bits of shortErrorStatus (5.11.2.1.1).
pub mod fault {
    pub const COMMUNICATIONS: u8 = 1;
    pub const POWER: u8 = 2;
    pub const PIXEL: u8 = 5;
    pub const MESSAGE: u8 = 7;
    pub const CONTROLLER: u8 = 8;
    pub const CRITICAL_TEMPERATURE: u8 = 11;
    pub const LAST: u8 = 14;
}
