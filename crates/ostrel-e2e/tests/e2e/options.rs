//! A cluster whose config a scenario sets through typed options: what a real node does with each.

use std::time::Duration;

use ostrel_contract_fixtures::example_contract;
use ostrel_e2e::cluster::{ClusterError, ClusterOptions};
use ostrel_e2e::config_options::{
    Authz, ClientSpec, ConfigOptions, ControlPrincipal, ControlRole, Federation, KeyStatus, Limits,
    OptionsError, SigningKey,
};
use ostrel_e2e::node_config::{CLIENT_ID, Extra};
use ostrel_sdk::{Executed, OutcomeCode, RejectReason};
use serde_json::{Value, json};

use crate::support::{Test, cluster_with, failed, issue_call, options};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
const OTHER_CLIENT: &str = "e2e-other";

fn configured(nodes: usize, config: ConfigOptions) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: config,
            ..Extra::default()
        },
        ..options(nodes)
    }
}

fn with_second_client() -> Result<Vec<ClientSpec>, OptionsError> {
    Ok(vec![
        ConfigOptions::default().clients.remove(0),
        ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
    ])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_client_authenticates_with_its_own_secret_and_is_held_to_its_own_authz() -> Test {
    let cluster = cluster_with(configured(
        2,
        ConfigOptions {
            clients: with_second_client()?,
            authz: Authz {
                call: Authz::clients_only(&[CLIENT_ID]),
                ..Authz::default()
            },
            ..ConfigOptions::default()
        },
    ))
    .await?;

    let allowed = cluster
        .client(0)
        .await?
        .call(issue_call("o-1", CALL_TIMEOUT)?)
        .await;
    let denied = cluster
        .client_as(1, OTHER_CLIENT)
        .await?
        .call(issue_call("o-2", CALL_TIMEOUT)?)
        .await;

    let allowed = failed(allowed)?;
    assert_eq!(
        (allowed.code(), allowed.executed()),
        (OutcomeCode::NoResponders, Executed::No)
    );
    let denied = failed(denied)?;
    assert_eq!(
        (denied.code(), denied.executed(), denied.reject_reason()),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::PermissionDenied
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn short_lived_tokens_expire_when_the_scenario_says() -> Test {
    let cluster = cluster_with(configured(
        1,
        ConfigOptions {
            token_ttl: Some(Duration::from_secs(7)),
            ..ConfigOptions::default()
        },
    ))
    .await?;

    let answer: Value = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .basic_auth(CLIENT_ID, Some("e2e-secret"))
        .form(&[("grant_type", "client_credentials")])
        .send()
        .await?
        .json()
        .await?;

    assert_eq!(answer["expires_in"], 7, "{answer}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_signing_key_is_published_beside_the_first_and_tokens_still_verify() -> Test {
    let second = SigningKey::generated(KeyStatus::VerifyOnly)?;
    let second_kid = second.kid.clone();
    let cluster = cluster_with(configured(
        2,
        ConfigOptions {
            signing_keys: vec![SigningKey::first(KeyStatus::Active), second],
            ..ConfigOptions::default()
        },
    ))
    .await?;

    let keys: Value = reqwest::get(format!(
        "{}/.well-known/jwks.json",
        cluster.node(1).data_endpoint()
    ))
    .await?
    .json()
    .await?;
    let kids: Vec<&str> = keys["keys"].as_array().map_or_else(Vec::new, |keys| {
        keys.iter().filter_map(|key| key["kid"].as_str()).collect()
    });
    let called = cluster
        .client(0)
        .await?
        .call(issue_call("o-1", CALL_TIMEOUT)?)
        .await;

    assert_eq!(kids.len(), 2, "{keys}");
    assert!(kids.contains(&second_kid.as_str()), "{keys}");
    assert_eq!(failed(called)?.code(), OutcomeCode::NoResponders);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_of_the_federated_issuer_authenticates_with_an_assertion() -> Test {
    let cluster = cluster_with(configured(
        2,
        ConfigOptions {
            clients: vec![
                ConfigOptions::default().clients.remove(0),
                ClientSpec::federated("e2e-federated"),
            ],
            federation: Some(Federation::of("e2e-federation", "e2e-federation-audience")),
            ..ConfigOptions::default()
        },
    ))
    .await?;

    let called = cluster
        .federated_client(1, "e2e-federated")
        .await?
        .call(issue_call("o-1", CALL_TIMEOUT)?)
        .await;

    let failure = failed(called)?;
    assert_eq!(
        (failure.code(), failure.executed()),
        (OutcomeCode::NoResponders, Executed::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_principal_of_a_lesser_role_is_refused_a_push_and_a_second_admin_is_not() -> Test
{
    let cluster = cluster_with(configured(
        1,
        ConfigOptions {
            control_principals: vec![
                ControlPrincipal::new("e2e-viewer", ControlRole::Viewer),
                ControlPrincipal::new("e2e-admin-two", ControlRole::Admin),
            ],
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let viewer = cluster.issuer.token("e2e-viewer")?;
    let second_admin = cluster.issuer.token("e2e-admin-two")?;
    let stranger = cluster.issuer.token("e2e-stranger")?;
    let push = |token: String| {
        let cluster = &cluster;
        async move {
            cluster
                .push_with(
                    0,
                    Some(&token),
                    example_contract::PACKAGE,
                    example_contract::DESCRIPTOR_SET,
                    false,
                )
                .await
        }
    };

    let (viewer, second_admin, stranger) = (
        push(viewer).await?,
        push(second_admin).await?,
        push(stranger).await?,
    );

    assert_eq!(viewer.status, 403, "{:?}", viewer.body);
    assert_eq!(second_admin.status, 200, "{:?}", second_admin.body);
    assert_eq!(stranger.status, 403, "{:?}", stranger.body);
    let ownership_refusal = json!([{
        "path": example_contract::PACKAGE,
        "code": "ADMIN_ONLY",
        "message": format!(
            "no registry.ownership prefix matches {}, so only an admin may push it",
            example_contract::PACKAGE
        ),
    }]);
    assert_eq!(
        viewer.body["errors"], ownership_refusal,
        "{:?}",
        viewer.body
    );
    assert_eq!(
        stranger.body["errors"], ownership_refusal,
        "{:?}",
        stranger.body
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_over_the_payload_limit_a_scenario_sets_is_rejected_payload_too_large() -> Test {
    let cluster = cluster_with(configured(
        1,
        ConfigOptions {
            limits: Limits {
                max_request_bytes: Some(32),
                max_response_bytes: None,
            },
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let caller = cluster.client(0).await?;

    let within = caller.call(issue_call("short", CALL_TIMEOUT)?).await;
    let over = caller
        .call(issue_call(&"x".repeat(64), CALL_TIMEOUT)?)
        .await;

    assert_eq!(failed(within)?.code(), OutcomeCode::NoResponders);
    let over = failed(over)?;
    assert_eq!(
        (over.code(), over.executed(), over.reject_reason()),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::PayloadTooLarge
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn options_that_contradict_each_other_refuse_the_cluster_before_any_node_starts() -> Test {
    let doubled = ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?;

    let started = cluster_with(configured(
        1,
        ConfigOptions {
            clients: vec![doubled.clone(), doubled],
            ..ConfigOptions::default()
        },
    ))
    .await;

    let Err(stopped) = started else {
        return Err("a cluster of two clients with one id started".into());
    };
    let Some(ClusterError::Options(refused)) = stopped.downcast_ref::<ClusterError>() else {
        return Err(format!("the cluster stopped for another reason: {stopped}").into());
    };
    assert_eq!(
        refused,
        &OptionsError::DuplicateClient {
            client: OTHER_CLIENT.to_owned()
        }
    );
    Ok(())
}
