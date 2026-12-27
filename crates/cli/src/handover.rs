//! `caudalis handover`: control goes to a site, if the gate is open.

use std::time::Duration;

use caudalis_api::ClientError;
use caudalis_core::{Way, compare_releases};
use caudalis_host::Clock;
use caudalis_proto::SiteId;
use caudalis_proto::api::{Done, HandOver, NodeStatus};
use tokio::task::JoinSet;

use crate::gate::{gate, notes, reasons, steps, way_past};
use crate::look::{Look, road_name, road_number};
use crate::{Failure, Nodes, Settings};

/// The node in control calls it off after a few seconds.
const PATIENCE: Duration = Duration::from_secs(15);
/// If it has control so long after it was asked, it has called it off, which it does after half a
/// second, or control has come back.
const CALLED_OFF: Duration = Duration::from_secs(3);
/// How often to ask whether control has come.
const LOOK: Duration = Duration::from_millis(50);
/// The status with which a node says that it does not know how a request ended.
const GATEWAY_TIMEOUT: u16 = 504;

/// With a reason, control goes there even if other results have been worked out there (ADR 0015).
pub async fn run(
    settings: &Settings,
    clock: &dyn Clock,
    to: &str,
    reason: Option<&str>,
) -> Result<String, Failure> {
    let reason = reason.map(str::trim);
    if reason == Some("") {
        return Err("an override needs a reason, for those who look at the history later".into());
    }
    let (nodes, to) = (&settings.nodes, SiteId::new(to));
    let look = Look::at(nodes).await;
    if !look.sites().contains(&to) {
        return Err(format!("the settings have no node at site {to}").into());
    }
    let (site, active) = look.in_control()?;
    if *site == to {
        return Ok(format!("site {to} is in control already"));
    }
    // That one would take no notice of the reason, and nobody would ever know that it was needed.
    if reason.is_some() && active.shadow_steps == 0 {
        let (node, release) = (&active.node_id, &active.release);
        return Err(format!(
            "node {node} is in control with release {release}, which knows no override. Its gate \
             cannot be passed"
        )
        .into());
    }
    let gate = gate(&look, active, &to, steps(active, settings.shadow_steps));
    let differs = !gate.mismatches.is_empty();
    if !gate.shut.is_empty() || (differs && reason.is_none()) {
        let list = reasons(&gate).join("\n  ");
        let past = way_past(&gate, &to).map(|past| format!("\n{past}"));
        let past = past.unwrap_or_default();
        return Err(format!("control stays at site {site}:\n  {list}{past}").into());
    }
    let mut text = String::new();
    if reason.is_some() {
        text += match differs {
            true => "note: the gate is overridden, which the history tells with the reason\n",
            false => "note: nothing has to be overridden\n",
        };
    }
    for note in notes(&look, active, &to) {
        text += &format!("note: {note}\n");
    }

    let ask = HandOver {
        to_site: to.as_str().to_owned(),
        override_reason: reason.unwrap_or_default().to_owned(),
    };
    let client = nodes
        .all
        .iter()
        .find(|(id, _)| id.as_str() == active.node_id);
    let (_, (_, address)) = client.ok_or("the node in control is not in the settings")?;
    let from = clock.now().uptime;
    let client = nodes.client(address);
    let asked = client.post::<Done>("/v1/handover", &ask).await;
    match &asked {
        // The node answered that it does not know how it ended: it "may still be carried out". To say that
        // control stays would send an administrator to the wrong site.
        Err(ClientError::Refused(GATEWAY_TIMEOUT, error)) => {
            text += &format!("note: {}: {}\n", error.code, error.message);
        }
        Err(ClientError::Refused(..)) => {
            let error = asked
                .err()
                .map(|error| error.to_string())
                .unwrap_or_default();
            return Err(format!("control stays at site {site}: {error}").into());
        }
        // It may have been done all the same.
        Err(ClientError::NoAnswer(error)) => text += &format!("note: no answer: {error}\n"),
        Ok(_) => {}
    }
    let called_off = async {
        tokio::time::sleep(CALLED_OFF).await;
        taken(nodes, site).await
    };
    let taken = tokio::time::timeout(PATIENCE, async {
        tokio::select! {
            taken = taken(nodes, &to) => Ok(taken),
            still = called_off => Err(still),
        }
    });
    let taken = match taken.await {
        Ok(Ok(taken)) => taken,
        Ok(Err(still)) => {
            let node = still.node_id;
            return Err(format!(
                "{text}site {to} did not take control. Node {node} at site {site} has it. Its alarms \
                 and its log tell why"
            )
            .into());
        }
        Err(_) => {
            let now = Look::at(nodes).await;
            let now = match now.in_control() {
                Ok((site, _)) => format!("site {site} is in control"),
                Err(error) => error,
            };
            let error = format!("{text}site {to} did not take control in {PATIENCE:?}: {now}");
            return Err(error.into());
        }
    };
    let lasted = clock.now().uptime.since(from).as_secs_f64();
    let surprise = surprise(&look, &taken);
    let (node, epoch) = (taken.node_id, taken.epoch);
    text += &format!(
        "site {to} is in control, {lasted:.1} s after this was asked: node {node}, epoch {epoch}\n"
    );
    if let Some(surprise) = surprise {
        return Err(format!("{text}{surprise}").into());
    }
    text += match gate.way {
        Way::Forward => "Next: `caudalis upgrade`, or `caudalis config finish` for a new road",
        Way::Back => "This was the way back, so the gate was not asked",
        Way::Swap => "Both sites run the same, so the gate was not asked",
    };
    Ok(text)
}

/// Whether another program or road is in control now than the one that was looked at.
fn surprise(look: &Look, taken: &NodeStatus) -> Option<String> {
    let before = look.answers().find(|(id, ..)| id.as_str() == taken.node_id);
    let same = |(.., said): &(_, _, &NodeStatus)| {
        compare_releases(&said.release, &taken.release).is_eq()
            && road_number(said) == road_number(taken)
    };
    if before.as_ref().is_some_and(same) {
        return None;
    }
    let was = match before {
        Some((.., said)) => format!("it had release {}, road {}", said.release, road_name(said)),
        None => "it did not answer".to_owned(),
    };
    Some(format!(
        "WARNING: node {} runs release {}, road {}. When the gate was asked {was}. See `caudalis \
         status`, and go back if this should not be",
        taken.node_id,
        taken.release,
        road_name(taken)
    ))
}

/// Waits until a node of the site is in control.
async fn taken(nodes: &Nodes, site: &SiteId) -> NodeStatus {
    let mut asked = JoinSet::new();
    for (_, address) in nodes.all.values().filter(|(at, _)| at == site) {
        let client = nodes.client(address);
        asked.spawn(async move {
            loop {
                let status = client.get::<NodeStatus>("/v1/status").await;
                if let Ok(status) = status
                    && status.in_control
                {
                    return status;
                }
                tokio::time::sleep(LOOK).await;
            }
        });
    }
    loop {
        match asked.join_next().await {
            Some(Ok(status)) => return status,
            Some(Err(_)) => {}
            // Nobody is left to ask, so the patience of the caller has to end.
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use caudalis_api::to_json;
    use caudalis_host::SystemClock;
    use caudalis_proto::api::ShadowCount;

    use super::*;
    use crate::look::tests::look;

    /// Four nodes that say what they are told to. `asked` is called when the handover is, and says
    /// whether that gets an answer.
    fn nodes(look: Look, asked: impl Fn(&mut Look) -> bool + Clone + Send + 'static) -> Settings {
        let done = move |look: &mut Look| asked(look).then_some("200 OK");
        nodes_that_answer(look, done)
    }

    /// The same, with the status of the answer to the handover. Anything but 200 is a refusal.
    fn nodes_that_answer(
        look: Look,
        asked: impl Fn(&mut Look) -> Option<&'static str> + Clone + Send + 'static,
    ) -> Settings {
        let state = Arc::new(Mutex::new(look.clone()));
        let mut settings = Settings {
            nodes: Nodes::default(),
            database: None,
            history: Default::default(),
            shadow_steps: 12,
            soak: Duration::ZERO,
        };
        for (id, (site, _)) in look.nodes {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            settings.nodes.all.insert(id.clone(), (site, address));
            let (state, asked) = (state.clone(), asked.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let mut question = [0; 4_096];
                    let length = stream.read(&mut question).unwrap();
                    let mut state = state.lock().unwrap();
                    let mut status = "200 OK";
                    let answer = if question[..length].starts_with(b"POST") {
                        let Some(with) = asked(&mut state) else {
                            continue;
                        };
                        status = with;
                        if status.starts_with("200") {
                            to_json(&Done::default()).unwrap()
                        } else {
                            let error = caudalis_proto::api::Error {
                                code: "timeout".into(),
                                message: "no answer in time".into(),
                                ..Default::default()
                            };
                            to_json(&error).unwrap()
                        }
                    } else {
                        let Ok(said) = &state.nodes[&id].1 else {
                            continue;
                        };
                        to_json(said).unwrap()
                    };
                    let length = answer.len();
                    let head = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\n\r\n");
                    let _ = stream.write_all((head + &answer).as_bytes());
                }
            });
        }
        settings
    }

    fn hand_over(settings: &Settings) -> Result<String, String> {
        hand_over_because(settings, None)
    }

    fn hand_over_because(settings: &Settings, reason: Option<&str>) -> Result<String, String> {
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.enable_all().build().unwrap();
        let clock = SystemClock::new().unwrap();
        let done = runtime.block_on(run(settings, &clock, "b", reason));
        done.map_err(|error| error.to_string())
    }

    /// Control goes to b1.
    fn goes(look: &mut Look) {
        for (node, control) in [("a1", false), ("b1", true)] {
            let (_, said) = look.nodes.get_mut(node).unwrap();
            said.as_mut().unwrap().in_control = control;
        }
    }

    /// AC2.
    #[test]
    fn inv_28_control_goes_and_people_hear_of_it() {
        let gone = nodes(look("1.0"), |look| {
            goes(look);
            true
        });
        let text = hand_over(&gone).unwrap();
        assert!(text.contains("site b is in control, "), "{text}");
        assert!(text.contains("node b1, epoch 7"), "{text}");
        assert!(hand_over(&gone).unwrap().contains("in control already"));
        // It was done, but nobody said so.
        let lost = nodes(look("1.0"), |look| {
            goes(look);
            false
        });
        let text = hand_over(&lost).unwrap();
        assert!(text.contains("note: no answer"), "{text}");
        assert!(text.contains("site b is in control, "), "{text}");
        // It was done, and the node said only that it does not know: "it may still be carried out".
        let late = nodes_that_answer(look("1.0"), |look| {
            goes(look);
            Some("504 Gateway Timeout")
        });
        let text = hand_over(&late).unwrap();
        assert!(text.contains("note: timeout: no answer in time"), "{text}");
        assert!(text.contains("site b is in control, "), "{text}");
        // Another program than the one that was looked at.
        let other = nodes(look("1.0"), |look| {
            goes(look);
            look.nodes
                .get_mut("b1")
                .unwrap()
                .1
                .as_mut()
                .unwrap()
                .release = "1.1".into();
            true
        });
        let error = hand_over(&other).unwrap_err();
        assert!(error.contains("site b is in control, "), "{error}");
        assert!(
            error.contains("WARNING: node b1 runs release 1.1"),
            "{error}"
        );
        assert!(error.contains("it had release 1.0"), "{error}");
    }

    /// Spec 021, AC5.
    #[test]
    fn an_override_needs_a_reason_and_a_node_that_writes_it_down() {
        let differs = |steps: u64, compared: u64| {
            look("1.0")
                .with(&["a1"], |said| said.shadow_steps = steps)
                .with(&["b1", "b2"], |said| {
                    said.release = "1.1".into();
                    said.shadow = vec![ShadowCount {
                        release: "1.0".into(),
                        compared,
                        mismatched: 3,
                        differed: vec!["north".into()],
                        ..ShadowCount::default()
                    }];
                })
        };
        let goes = |look: &mut Look| {
            goes(look);
            true
        };
        let stays = |_: &mut Look| -> bool { panic!("it should not have been asked") };
        let error = hand_over(&nodes(differs(9, 9), stays)).unwrap_err();
        assert!(error.contains("in corridor north"), "{error}");
        assert!(
            error.contains("caudalis handover b --override REASON"),
            "{error}"
        );
        let error = hand_over_because(&nodes(differs(9, 9), stays), Some(" ")).unwrap_err();
        assert!(error.contains("needs a reason"), "{error}");
        let text = hand_over_because(&nodes(differs(9, 9), goes), Some("new rules")).unwrap();
        assert!(text.contains("the gate is overridden"), "{text}");
        assert!(text.contains("site b is in control, "), "{text}");
        // It goes by the number of the node, and that is no matter of opinion.
        let error = hand_over_because(&nodes(differs(9, 8), stays), Some("x")).unwrap_err();
        assert!(error.contains("repeated 8 of 9 steps"), "{error}");
        assert!(!error.contains("--override"), "{error}");
        // The release before.
        let error = hand_over_because(&nodes(differs(0, 99), stays), Some("x")).unwrap_err();
        assert!(error.contains("knows no override"), "{error}");
    }

    /// AC2: if it fails it says so soon, and where control is.
    #[test]
    fn inv_28_a_handover_that_is_called_off_is_told() {
        let error = hand_over(&nodes(look("1.0"), |_| true)).unwrap_err();
        assert!(error.contains("Node a1 at site a has it"), "{error}");
        let newer = look("1.0").with(&["b2"], |said| said.release = "1.1".into());
        let error = hand_over(&nodes(newer, |_| panic!("the gate is shut"))).unwrap_err();
        assert!(error.starts_with("control stays at site a:"), "{error}");
    }
}
