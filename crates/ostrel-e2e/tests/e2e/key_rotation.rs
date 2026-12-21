//! The two rolling restarts of a signing key rotation, with calls made throughout.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64URL;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ConfigOptions, KeyStatus, SigningKey};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::raw_client::{RawClient, RawError};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::invoice_number;
use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
use serde_json::Value;
use tonic::Code;

use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call, options};

const NODES: usize = 3;

fn key_id_of(token: &str) -> Result<String, Box<dyn std::error::Error>> {
    let header = token.split('.').next().ok_or("the token has no header")?;
    let header: Value = serde_json::from_slice(&BASE64URL.decode(header)?)?;
    Ok(header
        .get("kid")
        .and_then(Value::as_str)
        .ok_or("the token header names no key")?
        .to_owned())
}

async fn verifies(
    cluster: &Cluster,
    node: usize,
    token: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let read = RawClient::with_token(&cluster.node(node).data_endpoint(), token)?
        .get_call(GetCallRequest {
            call_id: ostrel_gateway_proto::identifiers::CallId::generate().to_string(),
            ..GetCallRequest::default()
        })
        .await;
    match read {
        Err(RawError::Status(status)) if status.code() == Code::NotFound => Ok(true),
        Err(RawError::Status(status)) if status.code() == Code::Unauthenticated => Ok(false),
        other => Err(format!("a read of an unknown call was answered {other:?}").into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_signed_by_the_old_key_verify_on_every_node_through_both_rolling_restarts_of_a_rotation_and_calls_keep_ending_ok()
-> Test {
    let old = SigningKey::first(KeyStatus::Active);
    let new = SigningKey::generated(KeyStatus::VerifyOnly)?;
    let mut cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                signing_keys: vec![old.clone(), new.clone()],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(NODES)
    })
    .await?;
    let callers = Proxy::start(vec![cluster.data_address(0)]).await?;
    let responders = Proxy::start(vec![cluster.data_address(2)]).await?;
    let responder = cluster.responder_at(&responders.endpoint(), "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let old_token = cluster.raw_client(0).await?.token().to_owned();
    let promoted = [
        old.with_status(KeyStatus::VerifyOnly),
        new.with_status(KeyStatus::Active),
    ];
    let mut served = 0;
    let mut unverified = Vec::new();

    for keys in [vec![old.clone(), new.clone()], promoted.to_vec()] {
        for node in 0..NODES {
            let alive: Vec<_> = (0..NODES)
                .filter(|other| *other != node)
                .map(|other| cluster.data_address(other))
                .collect();
            callers.point_at(alive.clone());
            responders.point_at(alive);
            cluster.restart_node_with_keys(node, keys.clone()).await?;
            callers.point_at(
                (0..NODES)
                    .map(|other| cluster.data_address(other))
                    .collect(),
            );
            responders.point_at(
                (0..NODES)
                    .map(|other| cluster.data_address(other))
                    .collect(),
            );
            let caller = cluster.client_of(&callers.endpoint()).await?;
            cluster.until_serving(&caller).await?;
            served += 1;
            let order = format!("rotation-{served}");
            let completion = caller.call(issue_call(&order, LONG_CALL)?).await;
            assert_eq!(invoice_of(completion)?, invoice_number(&order));
            for reader in 0..NODES {
                if !verifies(&cluster, reader, &old_token).await? {
                    unverified.push((served, reader));
                }
            }
        }
    }
    let fresh = cluster.raw_client(1).await?.token().to_owned();

    assert_eq!(
        unverified,
        Vec::<(usize, usize)>::new(),
        "a token of the old key is refused"
    );
    assert_eq!(key_id_of(&old_token)?, old.kid);
    assert_eq!(key_id_of(&fresh)?, new.kid);
    for reader in 0..NODES {
        assert!(verifies(&cluster, reader, &fresh).await?);
    }
    Ok(())
}

/// The key sets of the three restarts of a rotation, in order: the new key beside the old, the new key active, and
/// the new key alone.
fn the_three_key_sets(old: &SigningKey, new: &SigningKey) -> [Vec<SigningKey>; 3] {
    [
        vec![old.clone(), new.clone()],
        vec![
            old.with_status(KeyStatus::VerifyOnly),
            new.with_status(KeyStatus::Active),
        ],
        vec![new.with_status(KeyStatus::Active)],
    ]
}

/// The mutation that fails it: the third restart keeps the old key, and its token still verifies.
#[tokio::test(flavor = "multi_thread")]
async fn the_third_restart_of_a_rotation_removes_the_old_key_and_calls_keep_ending_ok() -> Test {
    let old = SigningKey::first(KeyStatus::Active);
    let new = SigningKey::generated(KeyStatus::VerifyOnly)?;
    let mut cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                signing_keys: vec![old.clone(), new.clone()],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(NODES)
    })
    .await?;
    let callers = Proxy::start(vec![cluster.data_address(0)]).await?;
    let responders = Proxy::start(vec![cluster.data_address(2)]).await?;
    let responder = cluster.responder_at(&responders.endpoint(), "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let old_token = cluster.raw_client(0).await?.token().to_owned();
    let mut served = 0;

    for keys in the_three_key_sets(&old, &new) {
        for node in 0..NODES {
            let alive: Vec<_> = (0..NODES)
                .filter(|other| *other != node)
                .map(|other| cluster.data_address(other))
                .collect();
            callers.point_at(alive.clone());
            responders.point_at(alive);
            cluster.restart_node_with_keys(node, keys.clone()).await?;
            let everyone: Vec<_> = (0..NODES)
                .map(|other| cluster.data_address(other))
                .collect();
            callers.point_at(everyone.clone());
            responders.point_at(everyone);
            let caller = cluster.client_of(&callers.endpoint()).await?;
            cluster.until_serving(&caller).await?;
            served += 1;
            let order = format!("third-{served}");
            let completion = caller.call(issue_call(&order, LONG_CALL)?).await;
            assert_eq!(invoice_of(completion)?, invoice_number(&order));
        }
    }
    let fresh = cluster.raw_client(1).await?.token().to_owned();

    assert_eq!(key_id_of(&old_token)?, old.kid);
    assert_eq!(key_id_of(&fresh)?, new.kid);
    for reader in 0..NODES {
        assert!(
            !verifies(&cluster, reader, &old_token).await?,
            "node {reader} still accepts the token of the removed key"
        );
        assert!(verifies(&cluster, reader, &fresh).await?);
    }
    Ok(())
}
