/// The codes of the messages (3.6.4).
pub mod mi {
    pub const REJECT: u8 = 0x00;
    pub const ACKNOWLEDGE: u8 = 0x01;
    pub const START_SESSION: u8 = 0x02;
    pub const PASSWORD_SEED: u8 = 0x03;
    pub const PASSWORD: u8 = 0x04;
    pub const HEARTBEAT_POLL: u8 = 0x05;
    pub const STATUS_REPLY: u8 = 0x06;
    pub const END_SESSION: u8 = 0x07;
    pub const SYSTEM_RESET: u8 = 0x08;
    pub const UPDATE_TIME: u8 = 0x09;
    pub const SET_TEXT_FRAME: u8 = 0x0A;
    pub const SET_GRAPHICS_FRAME: u8 = 0x0B;
    pub const SET_MESSAGE: u8 = 0x0C;
    pub const SET_PLAN: u8 = 0x0D;
    pub const DISPLAY_FRAME: u8 = 0x0E;
    pub const DISPLAY_MESSAGE: u8 = 0x0F;
    pub const ENABLE_PLAN: u8 = 0x10;
    pub const DISABLE_PLAN: u8 = 0x11;
    pub const REQUEST_ENABLED_PLANS: u8 = 0x12;
    pub const REPORT_ENABLED_PLANS: u8 = 0x13;
    pub const SET_DIMMING: u8 = 0x14;
    pub const POWER: u8 = 0x15;
    pub const ENABLE_DEVICE: u8 = 0x16;
    pub const REQUEST_STORED: u8 = 0x17;
    pub const RETRIEVE_FAULT_LOG: u8 = 0x18;
    pub const FAULT_LOG_REPLY: u8 = 0x19;
    pub const RESET_FAULT_LOG: u8 = 0x1A;
    pub const EXTENDED_STATUS_REQUEST: u8 = 0x1B;
    pub const EXTENDED_STATUS_REPLY: u8 = 0x1C;
    pub const SET_HIGH_RESOLUTION_FRAME: u8 = 0x1D;
    pub const CONFIGURATION_REQUEST: u8 = 0x21;
    pub const CONFIGURATION_REPLY: u8 = 0x22;
    pub const DISPLAY_ATOMIC_FRAMES: u8 = 0x2B;
}

/// Why a command is not carried out: the application error codes of Appendix C.1 that a sign
/// controller without interlocking has a use for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    OffLine = 0x01,
    Syntax = 0x02,
    Length = 0x03,
    Checksum = 0x04,
    NotAscii = 0x05,
    TooLarge = 0x06,
    UnknownCode = 0x07,
    NotSupported = 0x08,
    PowerOff = 0x09,
    UndefinedDevice = 0x0A,
    Font = 0x0B,
    Colour = 0x0C,
    Overlay = 0x0D,
    Dimming = 0x0E,
    Active = 0x0F,
    FacilitySwitch = 0x10,
    Conspicuity = 0x11,
    Undefined = 0x13,
    PlanNotEnabled = 0x14,
    PlanEnabled = 0x15,
    SizeMismatch = 0x16,
    TooSmall = 0x17,
    ColourDepth = 0x1F,
    WrongPassword = 0x21,
}

/// The error codes of controllers and signs (Appendix C.2) that mean something here.
pub mod fault {
    pub const POWER_FAILURE: u8 = 0x01;
    pub const COMMUNICATIONS_TIME_OUT: u8 = 0x02;
    pub const SINGLE_LED: u8 = 0x07;
    pub const MULTI_LED: u8 = 0x08;
    pub const POWERED_OFF: u8 = 0x0F;
    pub const FACILITY_SWITCH: u8 = 0x10;
    pub const DISPLAY_DRIVER: u8 = 0x11;
    pub const SAME_AS_BEFORE: u8 = 0xFF;
}
