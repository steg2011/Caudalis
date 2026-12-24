use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use caudalis_api::{Client, ClientError};
use caudalis_proto::api::{Done, Probed};
use caudalis_proto::{NodeId, SiteId};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};

/// An operator who gets no answer in this time counts as one who cannot work (spec 013, A4).
const PATIENCE: Duration = Duration::from_millis(900);
/// Whoever wakes up so long after that has been standing still, and cannot tell what the nodes did.
const STALL: Duration = Duration::from_millis(200);

/// Why a probe failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No node answered.
    NoNode,
    /// No node that answered was in control.
    NoControl,
    /// The node in control has sent the command, and the canary did not carry it out.
    Canary,
    /// A node refused to send it.
    Refused,
}

impl Trouble {
    /// All of them, with their names in the file of the report.
    pub(crate) const NAMES: [(Self, &str); 4] = [
        (Self::NoNode, "no-node"),
        (Self::NoControl, "no-control"),
        (Self::Canary, "canary"),
        (Self::Refused, "refused"),
    ];
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoNode => "no node answered",
            Self::NoControl => "no node that answered was in control",
            Self::Canary => "the canary did not carry it out",
            Self::Refused => "a node refused",
        })
    }
}

/// What became of one probe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The sites through whose gateways the canary has answered, or what went wrong.
    pub result: Result<Vec<SiteId>, Trouble>,
    /// What the nodes said, for whoever looks into it.
    pub details: String,
}

/// Sends one probe. Every node is asked at once, as nobody knows which one is in control now.
/// `None` if this program or its machine stood still meanwhile, so that nothing was measured.
pub async fn ask(nodes: &BTreeMap<NodeId, Client>) -> Option<Outcome> {
    let deadline = Instant::now() + PATIENCE;
    let outcome = outcome(nodes, deadline).await;
    (Instant::now() < deadline + STALL).then_some(outcome)
}

async fn outcome(nodes: &BTreeMap<NodeId, Client>, deadline: Instant) -> Outcome {
    let mut asked = JoinSet::new();
    for (id, client) in nodes {
        let (id, client) = (id.clone(), client.clone());
        asked.spawn(async move { (id, client.post::<Probed>("/v1/probe", &Done {}).await) });
    }
    let mut answers = BTreeMap::new();
    // Whoever has not answered by then is dropped here, and the connection with it.
    while let Ok(Some(answer)) = timeout_at(deadline, asked.join_next()).await {
        let Ok((id, answer)) = answer else { continue };
        if let Ok(probed) = &answer
            && probed.applied
        {
            return Outcome {
                result: Ok(probed.sites.iter().map(SiteId::new).collect()),
                details: String::new(),
            };
        }
        answers.insert(id, answer);
    }
    let details = nodes.keys().map(|id| match answers.get(id) {
        None => format!("{id}: no answer in time"),
        Some(Ok(_)) => format!("{id}: the canary did not carry it out"),
        Some(Err(error)) => format!("{id}: {error}"),
    });
    Outcome {
        details: details.collect::<Vec<_>>().join(", "),
        result: Err(trouble(answers.values())),
    }
}

/// What went wrong, if nobody succeeded. What says most about the reason comes first.
fn trouble<'a>(answers: impl Iterator<Item = &'a Result<Probed, ClientError>>) -> Trouble {
    let each = answers.map(|answer| match answer {
        Ok(_) => Trouble::Canary,
        Err(ClientError::NoAnswer(_)) => Trouble::NoNode,
        // The second is what a node says that is starting, or busy.
        Err(ClientError::Refused(_, error))
            if ["not_in_control", "not_ready", "timeout"].contains(&error.code.as_str()) =>
        {
            Trouble::NoControl
        }
        Err(ClientError::Refused(..)) => Trouble::Refused,
    });
    let rank = |trouble: &Trouble| match trouble {
        Trouble::NoNode => 0,
        Trouble::NoControl => 1,
        Trouble::Refused => 2,
        Trouble::Canary => 3,
    };
    each.max_by_key(rank).unwrap_or(Trouble::NoNode)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// A node that always answers this. An empty answer is none at all.
    async fn node(status: u16, body: &'static str) -> Client {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut asked = [0; 4_096];
                    let read = stream.read(&mut asked).await.unwrap();
                    assert!(asked[..read].starts_with(b"POST /v1/probe "));
                    if body.is_empty() {
                        std::future::pending::<()>().await;
                    }
                    let length = body.len();
                    let answer = format!(
                        "HTTP/1.1 {status} X\r\ncontent-length: {length}\r\n\
                         connection: close\r\n\r\n{body}"
                    );
                    stream.write_all(answer.as_bytes()).await.unwrap();
                });
            }
        });
        Client::new(address, "token")
    }

    const YES: &str = r#"{"epoch":"3","sequence":"4","applied":true,"sites":["a","b"]}"#;
    const NO: &str = r#"{"epoch":"3","sequence":"4"}"#;
    const STANDBY: &str = r#"{"code":"not_in_control","message":"no"}"#;
    const STARTING: &str = r#"{"code":"not_ready","message":"no"}"#;
    const STRANGER: &str = r#"{"code":"unauthenticated","message":"no"}"#;
    const NO_CANARY: &str = r#"{"code":"no_canary","message":"no"}"#;

    #[tokio::test]
    async fn one_node_that_succeeds_is_enough() {
        let nodes = [
            ("a1".into(), node(200, "").await),
            ("a2".into(), node(409, STANDBY).await),
            ("b1".into(), node(200, YES).await),
        ];
        let outcome = ask(&nodes.into()).await.unwrap();
        assert_eq!(outcome.result, Ok(vec!["a".into(), "b".into()]));
    }

    #[tokio::test]
    async fn a_failure_has_the_reason_that_says_most() {
        use Trouble::{Canary, NoControl, NoNode, Refused};
        for (answers, trouble) in [
            (&[(200, "")][..], NoNode),
            (&[(200, ""), (409, STANDBY)], NoControl),
            (&[(503, STARTING), (409, STANDBY)], NoControl),
            (&[(409, STANDBY), (401, STRANGER)], Refused),
            (&[(409, NO_CANARY), (409, STANDBY), (200, "")], Refused),
            (&[(200, NO), (409, STANDBY), (401, STRANGER)], Canary),
        ] {
            let mut nodes = BTreeMap::new();
            for (n, (status, body)) in answers.iter().enumerate() {
                nodes.insert(NodeId::new(format!("n{n}")), node(*status, body).await);
            }
            let since = Instant::now();
            let outcome = ask(&nodes).await.unwrap();
            assert_eq!(outcome.result, Err(trouble), "{answers:?}");
            assert_eq!(outcome.details.split(", ").count(), answers.len());
            assert!(since.elapsed() < Duration::from_secs(1));
        }
        // Nobody listens there.
        let gone = Client::new("127.0.0.1:1", "token");
        let outcome = ask(&[("n".into(), gone)].into()).await.unwrap();
        assert_eq!(outcome.result, Err(NoNode));
    }

    /// The machine of the probe is frozen, and the nodes are well.
    #[tokio::test]
    async fn a_probe_that_stood_still_has_measured_nothing() {
        let nodes = [("a1".into(), node(200, YES).await)].into();
        let stall = async {
            tokio::task::yield_now().await;
            std::thread::sleep(PATIENCE + STALL);
        };
        let (outcome, ()) = tokio::join!(ask(&nodes), stall);
        assert_eq!(outcome, None);
    }
}
