//! Who a node lets in: the token endpoint, a federated issuer, and a token that expired or that is not one.

use std::time::Duration;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions, Federation};
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::raw_client::{RawClient, RawError, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_proto::ostrel::gateway::v1::{GetCallRequest, InvokeClientFrame, invoke_client_frame};
use ostrel_testkit::billing_contract::Invoices;
use serde_json::{Value, json};
use tonic::Code;

use crate::issued_tokens::TokenIssuer;
use crate::support::{Test, accepted_call_id, cluster_with, final_of, options};

const FEDERATED_CLIENT: &str = "e2e-federated";
const AUDIENCE: &str = "e2e-federation-audience";
const CLIENT_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

fn federated(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::federated(FEDERATED_CLIENT),
                ],
                federation: Some(Federation::of("e2e-federation", AUDIENCE)),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(nodes)
    }
}

/// What the token endpoint of `cluster`'s first node answers to `form`, with the credentials of `basic` in a header.
async fn token_endpoint(
    cluster: &Cluster,
    form: &[(&str, &str)],
    basic: Option<(&str, &str)>,
) -> Result<(u16, Value), Box<dyn std::error::Error>> {
    let mut request = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .form(form);
    if let Some((id, secret)) = basic {
        request = request.basic_auth(id, Some(secret));
    }
    let answer = request.send().await?;
    let status = answer.status().as_u16();
    Ok((status, answer.json().await?))
}

/// Whether a node authenticates `token`: an unknown call is answered `NOT_FOUND` to whoever is let in.
async fn is_let_in(
    cluster: &Cluster,
    node: usize,
    token: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let read = RawClient::with_token(&cluster.node(node).data_endpoint(), token)?
        .get_call(GetCallRequest {
            call_id: ostrel_proto::identifiers::CallId::generate().to_string(),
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
async fn the_token_endpoint_grants_a_token_that_works_to_a_client_with_its_secret_and_refuses_the_rest_with_the_error_of_the_protocol()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let credentials = [
        ("grant_type", "client_credentials"),
        ("client_id", CLIENT_ID),
        ("client_secret", CLIENT_SECRET),
    ];

    let (in_form, granted) = token_endpoint(&cluster, &credentials, None).await?;
    let (in_header, granted_by_header) = token_endpoint(
        &cluster,
        &[("grant_type", "client_credentials")],
        Some((CLIENT_ID, CLIENT_SECRET)),
    )
    .await?;
    let wrong_secret = token_endpoint(
        &cluster,
        &[
            ("grant_type", "client_credentials"),
            ("client_id", CLIENT_ID),
            ("client_secret", "not-the-secret"),
        ],
        None,
    )
    .await?;
    let unknown_client = token_endpoint(
        &cluster,
        &[
            ("grant_type", "client_credentials"),
            ("client_id", "nobody"),
            ("client_secret", CLIENT_SECRET),
        ],
        None,
    )
    .await?;
    let other_grant = token_endpoint(&cluster, &[("grant_type", "password")], None).await?;
    let no_grant = token_endpoint(&cluster, &[("client_id", CLIENT_ID)], None).await?;

    assert_eq!((in_form, in_header), (200, 200));
    for answer in [&granted, &granted_by_header] {
        assert_eq!(answer["token_type"], "Bearer", "{answer}");
        assert_eq!(answer["expires_in"], 900, "{answer}");
    }
    let token = granted["access_token"].as_str().ok_or("no access token")?;
    assert!(is_let_in(&cluster, 0, token).await?);
    assert!(
        is_let_in(&cluster, 1, token).await?,
        "every node verifies a token any node granted"
    );
    assert_eq!(wrong_secret, (401, json!({"error": "invalid_client"})));
    assert_eq!(unknown_client, (401, json!({"error": "invalid_client"})));
    assert_eq!(
        other_grant,
        (
            400,
            json!({
                "error": "unsupported_grant_type",
                "error_description": "grant type `password` is not supported; only client_credentials is"
            })
        )
    );
    assert_eq!(
        no_grant,
        (
            400,
            json!({"error": "invalid_request", "error_description": "grant_type is missing"})
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_assertion_of_the_federated_issuer_is_granted_a_token_as_the_client_its_subject_maps_to_and_one_of_another_issuer_or_audience_is_refused()
-> Test {
    let cluster = cluster_with(federated(2)).await?;
    let issuer = cluster
        .federated_issuer
        .as_ref()
        .ok_or("the cluster has no federated issuer")?;
    let stranger = Issuer::start().await?;
    let hour = Duration::from_secs(3600);
    let presenting = |assertion: String| {
        let cluster = &cluster;
        async move {
            token_endpoint(
                cluster,
                &[
                    ("grant_type", "client_credentials"),
                    ("client_assertion_type", CLIENT_ASSERTION_TYPE),
                    ("client_assertion", &assertion),
                ],
                None,
            )
            .await
        }
    };

    let trusted = presenting(issuer.token_for(FEDERATED_CLIENT, AUDIENCE, hour)?).await?;
    let unknown_issuer = presenting(stranger.token_for(FEDERATED_CLIENT, AUDIENCE, hour)?).await?;
    let wrong_audience =
        presenting(issuer.token_for(FEDERATED_CLIENT, "another-audience", hour)?).await?;
    let unregistered_subject = presenting(issuer.token_for("nobody", AUDIENCE, hour)?).await?;

    assert_eq!(trusted.0, 200, "{}", trusted.1);
    let token = trusted.1["access_token"]
        .as_str()
        .ok_or("no access token")?;
    assert!(is_let_in(&cluster, 1, token).await?);
    let refusal = (401, json!({"error": "invalid_client"}));
    assert_eq!(unknown_issuer, refusal);
    assert_eq!(wrong_audience, refusal);
    assert_eq!(unregistered_subject, refusal);
    let owner = RawClient::with_token(&cluster.node(1).data_endpoint(), token)?;
    let mut stream = owner.invoke();
    stream
        .send(crate::support::issue_header_frame("o-federated"))
        .await?;
    let call_id = accepted_call_id(&mut stream).await?;
    final_of(&mut stream).await?;
    let as_owner = owner
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            ..GetCallRequest::default()
        })
        .await;
    let as_other = cluster
        .raw_client(0)
        .await?
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            ..GetCallRequest::default()
        })
        .await;
    assert!(
        as_owner.is_ok(),
        "the federated client owns the call it made: {as_owner:?}"
    );
    assert!(
        matches!(as_other, Err(RawError::Status(ref status)) if status.code() == Code::NotFound),
        "the registered client that did not make it does not: {as_other:?}"
    );
    Ok(())
}

fn header_of_a_call() -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Invoices::ISSUE,
            Vec::new(),
        ))),
    }
}

async fn refused_with(raw: &RawClient) -> Result<(Code, String), Box<dyn std::error::Error>> {
    let mut stream = raw.invoke();
    stream.send(header_of_a_call()).await?;
    match stream.next(GRACE).await {
        Err(RawError::Status(status)) => Ok((status.code(), status.message().to_owned())),
        other => {
            Err(format!("a call of a client that is not let in was answered {other:?}").into())
        }
    }
}

const TOKEN_LIFETIME: Duration = Duration::from_secs(2);
/// How long before now the token that is still honoured expired: the node honours a token for 30 s past its
/// expiry, so a machine that stalls for 29 s between signing and using it is needed to spend it.
const EXPIRED_WITHIN_THE_SKEW: Duration = Duration::from_secs(1);
/// How long before now the token that is not honoured expired: out of reach of the 30 s the node honours it for.
const EXPIRED_LONG_AGO: Duration = Duration::from_hours(1);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_token_that_expired_beyond_the_clock_skew_or_is_no_token_is_refused_unauthenticated_and_writes_nothing()
-> Test {
    let config = ConfigOptions {
        token_ttl: Some(TOKEN_LIFETIME),
        ..ConfigOptions::default()
    };
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: config.clone(),
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;
    let issuer = TokenIssuer::of(&cluster, &config, TOKEN_LIFETIME)?;
    let endpoint = cluster.node(0).data_endpoint();
    let in_the_skew = RawClient::with_token(
        &endpoint,
        issuer
            .expired(CLIENT_ID, TOKEN_LIFETIME, EXPIRED_WITHIN_THE_SKEW)?
            .token
            .expose(),
    )?;
    let beyond_the_skew = RawClient::with_token(
        &endpoint,
        issuer
            .expired(CLIENT_ID, TOKEN_LIFETIME, EXPIRED_LONG_AGO)?
            .token
            .expose(),
    )?;
    let garbage = RawClient::with_token(&endpoint, "not-a-token")?;
    let mut honoured = in_the_skew.invoke();
    honoured.send(header_of_a_call()).await?;
    accepted_call_id(&mut honoured).await?;
    final_of(&mut honoured).await?;
    let written_before = crate::support::written(&cluster).await?;

    let expired = refused_with(&beyond_the_skew).await?;
    let not_a_token = refused_with(&garbage).await?;

    let unauthenticated = (
        Code::Unauthenticated,
        "the client access token is not valid".to_owned(),
    );
    assert_eq!(expired, unauthenticated);
    assert_eq!(not_a_token, unauthenticated);
    assert_eq!(
        crate::support::written(&cluster).await?.call_keys,
        written_before.call_keys
    );
    Ok(())
}
