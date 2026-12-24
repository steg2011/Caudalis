use std::fmt;
use std::ops::{Add, Sub};
use std::time::Duration;

macro_rules! clock_reading {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Wraps a count of milliseconds.
            pub const fn from_millis(millis: u64) -> Self {
                Self(millis)
            }

            /// The count of milliseconds.
            pub const fn as_millis(self) -> u64 {
                self.0
            }

            /// Time from `earlier` to `self`, or zero if `earlier` is the later of the two.
            pub fn since(self, earlier: Self) -> Duration {
                Duration::from_millis(self.0.saturating_sub(earlier.0))
            }
        }

        impl Add<Duration> for $name {
            type Output = Self;

            fn add(self, rhs: Duration) -> Self {
                let millis = u64::try_from(rhs.as_millis()).unwrap_or(u64::MAX);
                Self(self.0.saturating_add(millis))
            }
        }

        impl Sub<Duration> for $name {
            type Output = Self;

            fn sub(self, rhs: Duration) -> Self {
                let millis = u64::try_from(rhs.as_millis()).unwrap_or(u64::MAX);
                Self(self.0.saturating_sub(millis))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}.{:03}", self.0 / 1000, self.0 % 1000)
            }
        }
    };
}

clock_reading! {
    /// A point in time, in milliseconds since the Unix epoch, as read from an injected clock.
    ///
    /// Two machines can compare these, more or less. But the clock behind it can be set, so
    /// it may jump in either direction. Never use it to measure how long something takes:
    /// that is what [`Uptime`] is for.
    Timestamp
}

clock_reading! {
    /// A point in time, in milliseconds since this machine started, as read from an injected
    /// clock that nobody can set.
    ///
    /// It means nothing to another machine. It must count time spent suspended or frozen by
    /// a hypervisor, or a lease could outlive its fence. On Linux that is `CLOCK_BOOTTIME`,
    /// not `CLOCK_MONOTONIC`.
    Uptime
}

/// How long a round of measurements lasts, in milliseconds.
pub const ROUND_MS: u64 = 10_000;

/// The round of measurements that a moment falls in. All machines count alike.
pub const fn round_of(at: Timestamp) -> u64 {
    at.0 / ROUND_MS
}

/// Both clocks of one machine, read at the same moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// For what other machines will read.
    pub wall: Timestamp,
    /// For measuring.
    pub uptime: Uptime,
}
