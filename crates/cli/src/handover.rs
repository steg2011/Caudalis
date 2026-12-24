//! `caudalis handover`: control goes to a site, if the gate is open.

use std::time::Duration;

use caudalis_api::ClientError;
use caudalis_host::Clock;
use caudalis_proto::SiteId;
use caudalis_proto::api::{Done, HandOver, NodeStatus};
use tokio::task::JoinSet;

use crate::gate::{Way, notes, reasons, way};
use crate::look::{Look, compare_releases, road_name, road_number};
use crate::{Failure, Nodes, Settings};

/// The node in control calls it off after a few seconds.
const PATIENCE: Duration = Duration::from_secs(15);
/// If it has control so long after it was asked, it has called it off, which it does after half a
/// second, or control has come back.
const CALLED_OFF: Duration = Duration::from_secs(3);
/// How often to ask whether control has come.
const LOOK: Duration = Duration::from_millis(50);

pub async fn run(settings: &Settings, clock: &dyn Clock, to: &str) -> Result<String, Failure> {
    let (nodes, to) = (&settings.nodes, SiteId::new(to));
    let look = Look::at(nodes).await;
    if !look.sites().contains(&to) {
        return Err(format!("the settings have no node at site {to}").into());
    }
    let (site, active) = look.in_control()?;
    if *site == to {
        return Ok(format!("site {to} is in control already"));
    }
    let reasons = reasons(&look, active, &to, settings.shadow_steps);
    if !reasons.is_empty() {
        let list = reasons.join("\n  ");
        return Err(format!("control stays at site {site}:\n  {list}").into());
    }
    let way = way(&look, active, &to);
    let mut text = String::new();
    for note in notes(&look, active, &to) {
        text += &format!("note: {note}\n");
    }

    let ask = HandOver {
        to_site: to.as_str().to_owned(),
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
    text += match way {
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

    use super::*;
    use crate::look::tests::look;

    /// Four nodes that say what they are told to. `asked` is called when the handover is, and says
    /// whether that gets an answer.
    fn nodes(look: Look, asked: impl Fn(&mut Look) -> bool + Clone + Send + 'static) -> Settings {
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
                    let answer = if question[..length].starts_with(b"POST") {
                        if !asked(&mut state) {
                            continue;
                        }
                        to_json(&Done::default()).unwrap()
                    } else {
                        let Ok(said) = &state.nodes[&id].1 else {
                            continue;
                        };
                        to_json(said).unwrap()
                    };
                    let length = answer.len();
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n\r\n");
                    let _ = stream.write_all((head + &answer).as_bytes());
                }
            });
        }
        settings
    }

    fn hand_over(settings: &Settings) -> Result<String, String> {
        let runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = { runtime }.enable_all().build().unwrap();
        let clock = SystemClock::new().unwrap();
        let done = runtime.block_on(run(settings, &clock, "b"));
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
