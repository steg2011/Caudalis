use std::time::Duration;

use caudalis_proto::field::AckResult;
use caudalis_proto::{CommandHeader, Timestamp};

/// Epoch and sequence of the last command applied to a device.
///
/// Ordered by epoch first, because sequence numbers restart in each epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Applied {
    /// Lease epoch.
    pub epoch: u64,
    /// Sequence within the epoch.
    pub sequence: u64,
}

/// Why a complete command must not be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// A newer lease holder has been heard from (INV-05).
    #[error("epoch {got} is below {highest}")]
    StaleEpoch {
        /// Epoch on the command.
        got: u64,
        /// Highest epoch seen.
        highest: u64,
    },
    /// This is the command last applied (INV-06).
    #[error("already applied")]
    AlreadyApplied,
    /// A later command has been applied (INV-06).
    #[error("sequence {got} is below {last}")]
    StaleSequence {
        /// Sequence on the command.
        got: u64,
        /// Sequence last applied.
        last: u64,
    },
    /// Its validity has run out (INV-07).
    #[error("expired {}ms ago", late.as_millis())]
    Expired {
        /// How far past the expiry it arrived.
        late: Duration,
    },
}

impl From<Refusal> for AckResult {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::StaleEpoch { .. } => Self::StaleEpoch,
            Refusal::AlreadyApplied => Self::AlreadyApplied,
            Refusal::StaleSequence { .. } => Self::StaleSequence,
            Refusal::Expired { .. } => Self::Expired,
        }
    }
}

/// The fence at the field processor (ADR 0003): may this command be applied now?
///
/// `highest_epoch` is the highest seen by the field processor, including this command.
/// `last` is what this device last applied. A command has expired once `now` reaches its
/// expiry plus `tolerance`.
///
/// The sequence is checked before the expiry so that the slower copy of the command on
/// display is reported as already applied however late it arrives.
pub fn accept(
    command: &CommandHeader,
    highest_epoch: u64,
    last: Option<Applied>,
    now: Timestamp,
    tolerance: Duration,
) -> Result<Applied, Refusal> {
    if command.epoch < highest_epoch {
        return Err(Refusal::StaleEpoch {
            got: command.epoch,
            highest: highest_epoch,
        });
    }
    let this = Applied {
        epoch: command.epoch,
        sequence: command.sequence,
    };
    if let Some(last) = last {
        if this == last {
            return Err(Refusal::AlreadyApplied);
        }
        if this < last {
            return Err(Refusal::StaleSequence {
                got: this.sequence,
                last: last.sequence,
            });
        }
    }
    let deadline = command.expires_at + tolerance;
    if now >= deadline {
        return Err(Refusal::Expired {
            late: now.since(deadline),
        });
    }
    Ok(this)
}
