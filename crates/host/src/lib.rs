//! What every program needs to run a service on a real machine: clocks, files, random
//! numbers and connections to the bus.
//!
//! What belongs here: I/O that both the site nodes and the field processors do. The services
//! themselves do none, so that the simulator can run them.
//!
//! What does not: any decision about control. This crate is also part of the field
//! processor, so its dependencies are kept to a minimum.

mod bus;
mod calendar;
mod certificate;
mod clock;
mod files;
mod health;
mod logging;
mod metrics;
mod program;
mod random;
mod settings;
mod tls;

pub use bus::{
    BadServer, BusUser, Incoming, Link, LinkConfig, NotAToken, bus_users, check_server, subject,
    token,
};
pub use calendar::{date, utc};
pub use clock::{Clock, END_OF_TIME, SystemClock};
pub use files::write_atomically;
pub use health::{HANGS_AFTER, Health, probe};
pub use logging::start_logging;
pub use metrics::{Certificates, Metrics, Numbers, Times};
pub use program::{Wanted, run_program, wanted};
pub use random::random;
pub use settings::{BadSettings, Line, Once, read_settings};
pub use tls::{Pem, Tls, TlsError, client_trusting, expires_at, server_with};
