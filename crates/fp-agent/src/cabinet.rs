//! For somebody who stands at the cabinet (spec 015, A3): a socket on this machine, and the
//! commands that use it.

use std::fmt::Write;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use caudalis_proto::cabinet::question::What;
use caudalis_proto::cabinet::{Answer, Look, Maintain, Question};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{DeviceReport, LaneState, OutputValue};
use caudalis_proto::{DeviceId, Message};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;
use tracing::{info, warn};

use crate::host::FieldHandle;
use crate::{MaintenanceError, Program, SignDriver};

/// The longest question or answer.
const LONGEST: u64 = 1 << 20;
/// How long somebody may take to ask. Others wait meanwhile.
const ASK_WITHIN: Duration = Duration::from_secs(2);
/// How long the signs may take to answer. The agent may have many commands to carry out first.
const PATIENCE: Duration = Duration::from_secs(20);
/// After an error that has nothing to do with whoever asked.
const PAUSE: Duration = Duration::from_secs(1);

/// The socket on which the agent listens.
pub struct Cabinet {
    listener: UnixListener,
    /// The user of this program. Nobody else but root may ask.
    user: u32,
}

impl Cabinet {
    /// Opens the socket. What an earlier run has left there is replaced.
    pub fn open(path: &Path) -> io::Result<Self> {
        match std::fs::symlink_metadata(path) {
            Ok(old) if old.file_type().is_socket() => std::fs::remove_file(path)?,
            Ok(_) => return Err(io::Error::other("there is something else at that place")),
            Err(_) => {}
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o600))?;
        let user = std::fs::metadata(path)?.uid();
        Ok(Self { listener, user })
    }

    /// Answers one after the other, until the agent stops.
    pub async fn run<D: SignDriver>(self, agent: &FieldHandle<D>) {
        loop {
            let stream = match self.listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    warn!(%error, "nobody at the cabinet can be heard");
                    tokio::time::sleep(PAUSE).await;
                    continue;
                }
            };
            if let Err(error) = self.serve(stream, agent).await {
                warn!(%error, "a question at the cabinet was not answered");
            }
        }
    }

    async fn serve<D: SignDriver>(
        &self,
        mut stream: UnixStream,
        agent: &FieldHandle<D>,
    ) -> io::Result<()> {
        // The file has the right mode only a moment after it was made.
        let user = stream.peer_cred()?.uid();
        if !may_ask(user, self.user) {
            return Err(io::Error::other(format!("user {user} may not ask")));
        }
        let question = timeout(ASK_WITHIN, read(&mut stream)).await??;
        let question = Question::decode(&*question).map_err(io::Error::other)?;
        let answer = answer(question, agent).await;
        timeout(ASK_WITHIN, stream.write_all(&answer.encode_to_vec())).await?
    }
}

/// Only root, and the user of this program.
fn may_ask(user: u32, own: u32) -> bool {
    user == own || user == 0
}

async fn answer<D: SignDriver>(question: Question, agent: &FieldHandle<D>) -> Answer {
    let person = question.person;
    let asked = agent.ask(move |agent, _| {
        let error = match question.what {
            Some(What::Look(_)) => None,
            Some(What::Maintain(Maintain { device_id, value })) => {
                let device = DeviceId::new(device_id);
                let release = value.is_none();
                let done = agent.set_maintenance(&device, value.clone());
                let value = value.as_ref().map_or_else(|| "released".into(), in_words);
                match &done {
                    Ok(()) => info!(%device, person, value, "local maintenance"),
                    Err(error) => warn!(%device, person, value, %error, "local maintenance"),
                }
                done.err().map(|error| explain(error, release))
            }
            None => Some("this release does not know that question".to_owned()),
        };
        Answer {
            error: error.unwrap_or_default(),
            devices: agent.look().collect(),
            sites: u32::try_from(agent.sites_connected()).unwrap_or(u32::MAX),
        }
    });
    let error = |error: String| Answer {
        error,
        ..Answer::default()
    };
    match timeout(PATIENCE, asked).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(stopped)) => error(stopped.to_string()),
        Err(_) => error("the signs take too long. It may still be done".into()),
    }
}

fn explain(error: MaintenanceError, release: bool) -> String {
    use crate::ControllerRejection::{NoAnswer, Unreachable};
    match error {
        // The agent asks the controller again and again.
        MaintenanceError::Controller(error) if release => {
            format!("the sign is released, but does not show what the centre wants yet: {error}")
        }
        MaintenanceError::Controller(error @ (Unreachable(_) | NoAnswer(_))) => {
            format!("the sign is yours, but does not show that yet: {error}")
        }
        error => format!("nothing has changed: {error}"),
    }
}

async fn read(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(LONGEST).read_to_end(&mut bytes).await?;
    Ok(bytes)
}

/// What somebody typed after the name of the program: `signs FILE`, or `maintain FILE SIGN` and a
/// value or `release`. `None` if it is something else.
pub fn command(words: &[&str]) -> Option<Result<(String, Asked), String>> {
    const USAGE: &str = "usage: signs FILE, or maintain FILE SIGN VALUE, or maintain FILE SIGN \
                         release. FILE is the configuration file. To show the word release, write \
                         text release";
    let asked = match *words {
        ["signs", file] => (file, Asked::Look),
        ["maintain", file, sign, "release"] => (file, Asked::Release(sign.into())),
        ["maintain", file, sign, "text", text] => (file, Asked::Set(sign.into(), text.into())),
        ["maintain", file, sign, value] => (file, Asked::Set(sign.into(), value.into())),
        ["signs" | "maintain", ..] => return Some(Err(USAGE.to_owned())),
        _ => return None,
    };
    Some(Ok((asked.0.to_owned(), asked.1)))
}

/// What somebody at the cabinet wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// To see every sign.
    Look,
    /// To have a sign show something, whatever the centre says.
    Set(DeviceId, String),
    /// To give it back.
    Release(DeviceId),
}

/// Asks the agent that runs with this configuration. Returns what to tell the person.
pub async fn ask(program: &Program, person: String, asked: Asked) -> Result<String, String> {
    let what = match asked {
        Asked::Look => What::Look(Look {}),
        Asked::Release(sign) => maintain(&sign, None),
        Asked::Set(sign, word) => {
            let device = program.field.agent.devices.get(&sign);
            let device = device.ok_or_else(|| format!("there is no sign {sign} here"))?;
            maintain(&sign, Some(device.kind.value(&word)?))
        }
    };
    let question = Question {
        person,
        what: Some(what),
    };
    let path = &program.cabinet;
    let error = |error: io::Error| format!("{}: {error}. Is the agent running?", path.display());
    let answer = exchange(path, &question).await.map_err(error)?;
    let text = tell(&answer);
    if answer.error.is_empty() {
        Ok(text)
    } else {
        Err(format!("{}\n{text}", answer.error))
    }
}

fn maintain(sign: &DeviceId, value: Option<OutputValue>) -> What {
    let device_id = sign.as_str().to_owned();
    What::Maintain(Maintain { device_id, value })
}

async fn exchange(path: &Path, question: &Question) -> io::Result<Answer> {
    let mut stream = UnixStream::connect(path).await?;
    stream.write_all(&question.encode_to_vec()).await?;
    stream.shutdown().await?;
    let answer = timeout(PATIENCE + 2 * ASK_WITHIN, read(&mut stream)).await??;
    if answer.is_empty() {
        return Err(io::Error::other("no answer, or this user may not ask"));
    }
    Answer::decode(&*answer).map_err(io::Error::other)
}

/// Every sign, for people.
fn tell(answer: &Answer) -> String {
    let mut text = format!("{} sites can be reached\n", answer.sites);
    for DeviceReport {
        device_id,
        output,
        slots,
        faulty,
        refusal,
    } in &answer.devices
    {
        let shown = output.as_ref().map_or_else(|| "unknown".into(), in_words);
        let _ = write!(text, "{device_id}: {shown}");
        let slots = slots.clone().unwrap_or_default();
        let mut add = |who: &str, value: &Option<OutputValue>| {
            if let Some(value) = value {
                let _ = write!(text, ", {who} {}", in_words(value));
            }
        };
        add("local maintenance", &slots.local_maintenance);
        add("operator", &slots.operator);
        for claim in &slots.plans {
            let plan = claim.claim.as_ref().map_or("", |claim| &claim.plan_id);
            add(&format!("plan {plan:?}"), &claim.value);
        }
        add("algorithm", &slots.algorithm);
        add("local fallback", &slots.local_fallback);
        if slots.unknown {
            text += ", blank until a site says that nothing is missing";
        }
        if let Some(refusal) = refusal {
            let _ = write!(text, ", refused: {:?}", refusal.reason);
        }
        if *faulty {
            text += ", DARK or silent";
        }
        text.push('\n');
    }
    text
}

/// A value as it is written in the configuration file.
fn in_words(value: &OutputValue) -> String {
    match &value.value {
        Some(Value::SpeedKmh(kmh)) => kmh.to_string(),
        Some(Value::Text(text)) => format!("{text:?}"),
        Some(Value::Lane(lane)) => match LaneState::try_from(*lane) {
            Ok(LaneState::Open) => "open".to_owned(),
            Ok(LaneState::MergeLeft) => "merge-left".to_owned(),
            Ok(LaneState::MergeRight) => "merge-right".to_owned(),
            Ok(LaneState::Closed) => "closed".to_owned(),
            _ => format!("lane {lane}"),
        },
        Some(Value::Blank(_)) => "blank".to_owned(),
        None => "nothing".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC3. The mode of the file says the same, but only a moment after it was made.
    #[test]
    fn nobody_else_may_ask() {
        assert!(may_ask(7, 7) && may_ask(0, 7));
        assert!(!may_ask(8, 7) && !may_ask(7, 0));
    }
}
