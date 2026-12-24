//! Spec 008, AC10: an operator's client goes on when the node in control loses power.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use caudalis_api::ClientError;
use caudalis_integration::{Lab, NODES, site_of};
use caudalis_proto::api::{
    CommandProgress, CommandSent, CommandState, NodeStatus, SetOverride, watch_message::Message,
};
use caudalis_proto::field::output_value::Value;

/// Asks one node to set a sign, and waits until the sign has done it.
async fn set(lab: &Lab, node: &str, kmh: u32) -> Result<(), ClientError> {
    let gone = || ClientError::NoAnswer("no such program".into());
    let client = lab.client(node).ok_or_else(gone)?;
    let value = SetOverride {
        value: Some(Value::SpeedKmh(kmh).into()),
    };
    let path = "/v1/devices/speed1";
    let sent: CommandSent = client.put(&format!("{path}/override"), &value).await?;
    let path = format!("{path}/commands/{}/{}", sent.epoch, sent.sequence);
    loop {
        let state: CommandState = client.get(&path).await?;
        if state.progress() == CommandProgress::Applied {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Finds the node in control as a console does, from any node: by the site that a refusal
/// names, and the status of the nodes there.
async fn find(lab: &Lab) -> Option<&'static str> {
    for node in NODES {
        let site = match set(lab, node, 50).await {
            Ok(()) => return Some(node),
            Err(ClientError::Refused(409, error)) => error.site_in_control,
            Err(_) => continue,
        };
        let there: Vec<_> = NODES.into_iter().filter(|n| n.starts_with(&site)).collect();
        for node in there {
            let Some(client) = lab.client(node) else {
                continue;
            };
            let status = client.get::<NodeStatus>("/v1/status").await;
            if status.is_ok_and(|status| status.in_control) {
                return Some(node);
            }
        }
    }
    None
}

#[test]
fn inv_26_an_operator_goes_on_when_the_active_node_is_lost() {
    let lab = Lab::new();
    lab.lead_etcd_from("a1");
    lab.start_nodes();
    lab.start_fields();
    lab.wait_until("a node is in control", Duration::from_secs(20), || {
        lab.holder().is_some()
    });
    lab.wait_until_equal();
    lab.wait_until_connected();
    let holder = lab.holder().unwrap();
    lab.lead_etcd_from(holder);
    lab.runtime.block_on(async {
        assert_eq!(find(&lab).await, Some(holder));
        // Every node tells what the node in control has done.
        let peer = site_of(holder).into_iter().find(|n| *n != holder).unwrap();
        let mut watch = lab.client(peer).unwrap().watch().await.unwrap();
        let Message::Snapshot(view) = watch.next().await.unwrap() else {
            panic!("no snapshot");
        };
        assert_eq!(view.status.unwrap().site_in_control, holder[..1]);
        set(&lab, holder, 60).await.unwrap();
        let shows = async {
            loop {
                let Message::Update(update) = watch.next().await.unwrap() else {
                    panic!("a second snapshot");
                };
                let sixty = Some(Value::SpeedKmh(60).into());
                let mut reports = update.devices.into_iter().filter_map(|d| d.report);
                if reports.any(|r| r.device_id == "speed1" && r.output == sixty) {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), shows)
            .await
            .unwrap();

        let from = lab.record.now();
        lab.power_off(holder);
        let next = loop {
            if let Some(node) = find(&lab).await
                && set(&lab, node, 80).await.is_ok()
            {
                break node;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let took = lab.record.now().since(from);
        println!("operators waited for {took:?}, then went on at {next}");
        assert_ne!(next, holder);
        assert!(took <= Duration::from_secs(5), "{took:?}");
    });
}
