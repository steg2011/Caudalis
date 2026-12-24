use crate::field::{AckResult, Command, CommandAck, OutputValue, SourceClass};
use crate::{DeviceId, Timestamp};

/// A field that every command must carry (INV-03) was absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("command has no {0}")]
pub struct MissingField(pub &'static str);

/// The part of a command that decides whether it may be applied, known to be complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHeader {
    /// The device it is for.
    pub device: DeviceId,
    /// The lease epoch it was issued under.
    pub epoch: u64,
    /// Its place in that device's sequence.
    pub sequence: u64,
    /// When it stops being valid.
    pub expires_at: Timestamp,
    /// Who asked for it.
    pub source: SourceClass,
}

impl Command {
    /// Checks that nothing required is missing and returns the header.
    ///
    /// An unknown or unspecified source class counts as missing: the receiver could not
    /// tell which slot the command belongs in.
    pub fn header(&self) -> Result<CommandHeader, MissingField> {
        if self.device_id.is_empty() {
            return Err(MissingField("device"));
        }
        let epoch = self.epoch.ok_or(MissingField("epoch"))?;
        let sequence = self.sequence.ok_or(MissingField("sequence"))?;
        let expires_at = self.expires_at_ms.ok_or(MissingField("expiry"))?;
        let source = match self.source_class.map(SourceClass::try_from) {
            Some(Ok(source)) if source != SourceClass::Unspecified => source,
            _ => return Err(MissingField("source class")),
        };
        if self.value.as_ref().is_none_or(|v| v.value.is_none()) {
            return Err(MissingField("value"));
        }
        Ok(CommandHeader {
            device: DeviceId::new(&self.device_id),
            epoch,
            sequence,
            expires_at: Timestamp::from_millis(expires_at),
            source,
        })
    }

    /// Builds the reply to this command, copying what identifies it.
    pub fn ack(&self, result: AckResult, detail: impl Into<String>) -> CommandAck {
        CommandAck {
            device_id: self.device_id.clone(),
            epoch: self.epoch.unwrap_or_default(),
            sequence: self.sequence.unwrap_or_default(),
            result: result.into(),
            detail: detail.into(),
        }
    }
}

impl From<crate::field::output_value::Value> for OutputValue {
    fn from(value: crate::field::output_value::Value) -> Self {
        Self { value: Some(value) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::output_value::Value;

    fn complete() -> Command {
        Command {
            device_id: "s1".into(),
            epoch: Some(0),
            sequence: Some(0),
            expires_at_ms: Some(0),
            source_class: Some(SourceClass::Operator.into()),
            value: Some(Value::SpeedKmh(80).into()),
        }
    }

    #[test]
    fn inv_03_zero_is_a_value_and_absence_is_not() {
        // A plain proto3 field could not tell these apart.
        assert!(complete().header().is_ok());

        type Break = fn(&mut Command);
        let cases: [(&str, Break); 8] = [
            ("device", |c| c.device_id.clear()),
            ("epoch", |c| c.epoch = None),
            ("sequence", |c| c.sequence = None),
            ("expiry", |c| c.expires_at_ms = None),
            ("source class", |c| c.source_class = None),
            ("source class", |c| c.source_class = Some(0)),
            ("source class", |c| c.source_class = Some(99)),
            ("value", |c| c.value = Some(OutputValue { value: None })),
        ];
        for (field, break_it) in cases {
            let mut command = complete();
            break_it(&mut command);
            assert_eq!(command.header(), Err(MissingField(field)));
        }
    }
}
