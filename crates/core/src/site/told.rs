//! What an alarm says to people.

use caudalis_proto::DeviceId;

use super::Alarm;

/// An alarm in words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// The plan that it is about, or nothing.
    pub plan_id: String,
    /// The devices that it is about.
    pub devices: Vec<String>,
    /// What an operator reads.
    pub detail: String,
}

impl Alarm {
    /// What it says to people.
    pub fn told(&self) -> Told {
        let one = |device: &DeviceId| vec![device.as_str().to_owned()];
        let (plan, devices, detail) = match self {
            Self::NotAcknowledged { plan, devices } => (
                plan.as_str(),
                devices.iter().map(|d| d.as_str().to_owned()).collect(),
                "signs did not confirm the plan or its removal in time".to_owned(),
            ),
            Self::Rejected {
                plan,
                device,
                reason,
            } => (plan.as_str(), one(device), reason.clone()),
            Self::SignLost { plan, device } => (
                plan.as_str(),
                one(device),
                "the sign no longer shows the plan: ask for a new proposal".to_owned(),
            ),
            Self::SkippedSignReturned { plan, device } => (
                plan.as_str(),
                one(device),
                "a sign that the plan left out works again: ask for a new proposal".to_owned(),
            ),
            Self::EventSetAside { event, reason } => {
                ("", Vec::new(), format!("event {event}: {reason}"))
            }
            Self::Drift { corridor } => (
                "",
                Vec::new(),
                format!("corridor {corridor} differed from the active node and was repaired"),
            ),
            Self::ShadowMismatch { corridor, round } => (
                "",
                Vec::new(),
                format!("corridor {corridor}, round {round}: this release acts differently"),
            ),
            Self::BusLost => (
                "",
                Vec::new(),
                "nothing reaches this node: its bus server has failed".to_owned(),
            ),
            Self::WrongInstallation => (
                "",
                Vec::new(),
                "the lease store is of another installation, by its kind or its network: this node \
                 takes no control"
                    .to_owned(),
            ),
            Self::RoadRefused { version, problem } => (
                "",
                Vec::new(),
                format!("this node does not run version {version} of the road: {problem}"),
            ),
            Self::LogDiskFailed => ("", Vec::new(), "this node cannot save events".to_owned()),
            Self::OverrideRefused { device, reason } => ("", one(device), reason.clone()),
            Self::OverrideDiffers { device } => (
                "",
                one(device),
                "the event log now says what the device holds".to_owned(),
            ),
            Self::HandoverFailed { to } => {
                ("", Vec::new(), format!("control did not pass to site {to}"))
            }
            Self::EpochRefused { device, epoch } => (
                "",
                one(device),
                format!(
                    "it has seen a higher epoch than {epoch}, so it takes no command from this node"
                ),
            ),
            Self::WarningsOverridden {
                plan,
                operator,
                reason,
                warnings,
            } => {
                let warnings: Vec<_> = warnings.iter().map(ToString::to_string).collect();
                let warnings = warnings.join("; ");
                let detail =
                    format!("{operator} confirmed it because \"{reason}\", in spite of: {warnings}");
                (plan.as_str(), Vec::new(), detail)
            }
            Self::PlanReplaced { plan, before } => (
                plan.as_str(),
                Vec::new(),
                format!("it has taken the place of plan {before}"),
            ),
            Self::ChangeIncomplete { plan, before } => (
                plan.as_str(),
                Vec::new(),
                format!(
                    "the changed plan did not reach every sign, so plan {before} is still in force too: \
                     clear that by hand"
                ),
            ),
            Self::Began {
                detail,
                plan,
                devices,
            } => (plan.as_str(), devices.clone(), detail.clone()),
            Self::Ended {
                detail,
                plan,
                devices,
            } => (plan.as_str(), devices.clone(), format!("over: {detail}")),
            Self::Acknowledged { operator, what } => {
                ("", Vec::new(), format!("acknowledged by {operator}: {what}"))
            }
            Self::FieldOrdered {
                field,
                operator,
                what,
            } => (
                "",
                Vec::new(),
                format!("{operator} asked field processor {field}: {what}"),
            ),
            Self::DevicesMoved { to, devices } => (
                "",
                devices.iter().map(|id| id.as_str().to_owned()).collect(),
                format!("field processor {to} drives these signs now"),
            ),
            Self::NoHolder { devices } => (
                "",
                devices.iter().map(|id| id.as_str().to_owned()).collect(),
                "no field processor drives these signs, and none has room for them or can reach them"
                    .to_owned(),
            ),
        };
        Told {
            plan_id: plan.to_owned(),
            devices,
            detail,
        }
    }
}
