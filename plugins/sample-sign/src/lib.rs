//! A sample driver (spec 007). Its signs are files in a directory, one line of text each, so
//! they go on showing what they show while the driver is not running, as real signs do.
//!
//! Copy it to begin a driver for a real protocol: everything about the invented sign is in
//! [`FileSigns`].

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::PathBuf;

use caudalis_plugin_sdk::{Driver, Refused, Sign};
use caudalis_proto::DeviceId;
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{LaneState, OutputValue};

/// The longest text on the invented sign.
const MAX_TEXT: usize = 60;

/// Signs that are files.
#[derive(Clone, Debug)]
pub struct FileSigns {
    /// Where they are. Each is named after its device.
    pub directory: PathBuf,
    /// The devices there are.
    pub devices: BTreeSet<DeviceId>,
}

impl FileSigns {
    fn look(&self, device: &DeviceId) -> Sign {
        let (shows, healthy) = match std::fs::read_to_string(self.directory.join(device.as_str())) {
            Ok(line) => (parse(&line), true),
            // It has never shown anything.
            Err(error) if error.kind() == ErrorKind::NotFound => (None, true),
            Err(_) => (None, false),
        };
        Sign {
            device: device.clone(),
            shows,
            healthy,
        }
    }
}

impl Driver for FileSigns {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), Refused> {
        if !self.devices.contains(device) {
            return Err(Refused("there is no such sign".into()));
        }
        let line = print(value)?;
        if self.look(device).shows.as_ref() == Some(value) {
            return Ok(());
        }
        let path = self.directory.join(device.as_str());
        caudalis_host::write_atomically(&path, line.as_bytes())
            .map_err(|error| Refused(error.to_string()))
    }

    fn signs(&mut self) -> Vec<Sign> {
        self.devices
            .iter()
            .map(|device| self.look(device))
            .collect()
    }
}

/// The line for a value, if the sign has a face for it.
fn print(value: &OutputValue) -> Result<String, Refused> {
    match &value.value {
        Some(Value::SpeedKmh(kmh)) if (20..=130).contains(kmh) && kmh % 10 == 0 => {
            Ok(format!("speed {kmh}"))
        }
        Some(Value::SpeedKmh(kmh)) => Err(Refused(format!("no face for {kmh} km/h"))),
        Some(Value::Lane(state)) => match LaneState::try_from(*state) {
            Ok(state) if state != LaneState::Unspecified => {
                Ok(format!("lane {}", state.as_str_name()))
            }
            _ => Err(Refused("no face for that lane state".into())),
        },
        Some(Value::Text(text)) if text.chars().count() > MAX_TEXT => {
            Err(Refused(format!("more than {MAX_TEXT} characters")))
        }
        Some(Value::Text(text)) if text.contains(['\n', '\r']) => {
            Err(Refused("it has one line".into()))
        }
        Some(Value::Text(text)) => Ok(format!("text {text}")),
        Some(Value::Blank(_)) => Ok("blank".to_owned()),
        None => Err(Refused("nothing to show".into())),
    }
}

fn parse(line: &str) -> Option<OutputValue> {
    if line == "blank" {
        return Some(OutputValue::blank());
    }
    let (kind, rest) = line.split_once(' ')?;
    let value = match kind {
        "speed" => Value::SpeedKmh(rest.parse().ok()?),
        "lane" => Value::Lane(LaneState::from_str_name(rest)?.into()),
        "text" => Value::Text(rest.to_owned()),
        _ => return None,
    };
    Some(value.into())
}
