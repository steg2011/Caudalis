//! Spec 010, AC5: the operator API over TLS.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use caudalis_api::{Client, ClientError};
use caudalis_proto::api::NodeStatus;
use common::{Fake, Server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Authorities `one` and `two`, and a certificate for 127.0.0.1 from each, in a new directory.
fn pki(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = std::fs::remove_dir_all(&dir);
    for name in ["one", "two"] {
        let dir = dir.join(name);
        make(&dir, "authority", &["s"]);
        make(&dir, "certificate", &["s", "api", "127.0.0.1"]);
    }
    dir
}

fn make(dir: &Path, what: &str, names: &[&str]) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/dev-ca.sh");
    let output = Command::new(script)
        .arg(what)
        .arg(dir)
        .args(names)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn server(dir: &Path) -> Server {
    let one = dir.join("one");
    Server::with(
        Fake::new(),
        Some((one.join("api.pem"), one.join("api.key"))),
    )
}

async fn status(client: &Client) -> Result<NodeStatus, ClientError> {
    client.get("/v1/status").await
}

#[tokio::test]
async fn only_clients_with_the_right_authority_talk_to_it() {
    let dir = pki("authority");
    let server = server(&dir);
    let client = || server.client("viewer");
    assert!(
        status(&client().trusting(dir.join("one/ca.pem")))
            .await
            .is_ok()
    );
    let other = status(&client().trusting(dir.join("two/ca.pem"))).await;
    assert!(matches!(other, Err(ClientError::NoAnswer(_))), "{other:?}");
    for (version, taken) in [("-tls1_3", true), ("-tls1_2", false)] {
        let address = server.address.to_string();
        let asked = tokio::task::spawn_blocking(move || {
            Command::new("openssl")
                .args(["s_client", "-brief", version, "-connect", &address])
                .stdin(std::process::Stdio::null())
                .output()
        });
        let asked = asked.await.unwrap().unwrap();
        assert_eq!(asked.status.success(), taken, "{version}: {asked:?}");
    }
    // Whoever forgets TLS gets no answer, and neither does the token they sent.
    let plain = status(&client()).await;
    assert!(plain.is_err(), "{plain:?}");
}

#[tokio::test]
async fn a_replaced_certificate_serves_the_next_connection() {
    let dir = pki("replaced");
    let server = server(&dir);
    let client = server.client("viewer").trusting(dir.join("two/ca.pem"));
    assert!(status(&client).await.is_err());
    // Half a change serves nobody, but it does not stop the server.
    std::fs::copy(dir.join("two/api.pem"), dir.join("one/api.pem")).unwrap();
    assert!(status(&client).await.is_err());
    std::fs::copy(dir.join("two/api.key"), dir.join("one/api.key")).unwrap();
    assert!(status(&client).await.is_ok());
}

/// AC12 of spec 008, for those who never finish the handshake.
#[tokio::test]
async fn silent_strangers_do_not_keep_operators_out() {
    let dir = pki("silent");
    let server = server(&dir);
    let mut strangers = Vec::new();
    for _ in 0..600 {
        strangers.push(TcpStream::connect(server.address).await.unwrap());
    }
    let client = server.client("viewer").trusting(dir.join("one/ca.pem"));
    assert!(status(&client).await.is_ok());
    // They are sent away, whether they say something or not.
    let mut last = strangers.pop().unwrap();
    last.write_all(&[22, 3, 1]).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), last.read(&mut [0; 10])).await;
    assert!(matches!(ended, Ok(Ok(0) | Err(_))), "{ended:?}");
}
