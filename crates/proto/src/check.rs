use crate::field::{
    AckResult, Command, CommandAck, CommandAction, OutputValue, PlanClaim, SourceClass,
};
use crate::{DeviceId, Timestamp};

/// A field that every command must carry (INV-03) was absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("command has no {0}")]
pub struct MissingField(pub &'static str);

/// What a command asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Instruction {
    /// Occupy the slot with this value.
    Set(OutputValue),
    /// Empty the slot.
    Release,
    /// Show the default, and not blank, when every slot is empty (ADR 0013). Changes no slot.
    ShowDefault,
}

/// A command, known to be complete.
#[derive(Clone, Debug, PartialEq)]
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
    /// The plan, for a response plan command and no other.
    pub plan: Option<PlanClaim>,
    /// What it asks for.
    pub instruction: Instruction,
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
        let plan = match (source, &self.plan) {
            (SourceClass::ResponsePlan, Some(plan)) if !plan.plan_id.is_empty() => {
                Some(plan.clone())
            }
            (SourceClass::ResponsePlan, _) => return Err(MissingField("plan")),
            _ => None,
        };
        let instruction = match (CommandAction::try_from(self.action), &self.value) {
            (Ok(CommandAction::Release), _) => Instruction::Release,
            (Ok(CommandAction::ShowDefault), _) => Instruction::ShowDefault,
            (Ok(CommandAction::Unspecified | CommandAction::Set), Some(value))
                if value.value.is_some() =>
            {
                Instruction::Set(value.clone())
            }
            (Ok(_), _) => return Err(MissingField("value")),
            (Err(_), _) => return Err(MissingField("known action")),
        };
        Ok(CommandHeader {
            device: DeviceId::new(&self.device_id),
            epoch,
            sequence,
            expires_at: Timestamp::from_millis(expires_at),
            source,
            plan,
            instruction,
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
            plan_id: self
                .plan
                .as_ref()
                .map(|p| p.plan_id.clone())
                .unwrap_or_default(),
            via_site: String::new(),
        }
    }
}

impl From<crate::field::output_value::Value> for OutputValue {
    fn from(value: crate::field::output_value::Value) -> Self {
        Self { value: Some(value) }
    }
}

impl OutputValue {
    /// Nothing lit, on purpose (ADR 0013).
    pub fn blank() -> Self {
        crate::field::output_value::Value::Blank(crate::field::Blank {}).into()
    }

    /// Whether this is [`blank`](Self::blank).
    pub fn is_blank(&self) -> bool {
        matches!(
            self.value,
            Some(crate::field::output_value::Value::Blank(_))
        )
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
            ..Command::default()
        }
    }

    #[test]
    fn a_release_needs_no_value_and_a_plan_command_needs_its_plan() {
        let release = CommandAction::Release.into();
        let command = Command {
            action: release,
            value: None,
            ..complete()
        };
        assert_eq!(
            command.header().map(|h| h.instruction),
            Ok(Instruction::Release)
        );

        let source_class = Some(SourceClass::ResponsePlan.into());
        let mut command = Command {
            source_class,
            ..complete()
        };
        assert_eq!(command.header(), Err(MissingField("plan")));
        command.plan = Some(PlanClaim::default());
        assert_eq!(command.header(), Err(MissingField("plan")));
        command.plan = Some(PlanClaim {
            plan_id: "p1".into(),
            priority: 1,
            distance_m: 5,
        });
        assert!(command.header().is_ok());
    }

    #[test]
    fn an_action_from_a_later_release_is_refused_not_guessed() {
        let command = Command {
            action: 99,
            ..complete()
        };
        assert_eq!(command.header(), Err(MissingField("known action")));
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
