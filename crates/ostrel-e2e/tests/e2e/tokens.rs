//! The access token of a responder's Session: renewed before it expires, or the Session is closed when it does.

use std::time::{Duration, SystemTime};

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions};
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::RawError;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_proto::ostrel::gateway::v1::{
    Heartbeat, ReAuth, SessionClientFrame, session_client_frame, session_server_frame,
};
use tonic::Code;

use crate::session::{Session, frame, next_frame, open_with_welcome};
use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call, options};

/// The SDK renews at a heartbeat once two thirds of the lifetime it was told have passed. The renewal is left
/// a third of the lifetime less one heartbeat to arrive in, however slow the machine that runs the scenario.
pub(crate) const TOKEN_LIFETIME: Duration = Duration::from_secs(12);
const HEARTBEAT: Duration = Duration::from_millis(250);
const OTHER_CLIENT: &str = "e2e-other";

pub(crate) fn short_lived_tokens(
    nodes: usize,
) -> Result<ClusterOptions, Box<dyn std::error::Error>> {
    Ok(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                token_ttl: Some(TOKEN_LIFETIME),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            heartbeat_interval: HEARTBEAT,
            ..Timing::default()
        },
        ..options(nodes)
    })
}

fn reauth(token: &str) -> SessionClientFrame {
    frame(session_client_frame::Frame::Reauth(ReAuth {
        access_token: token.to_owned(),
    }))
}

fn heartbeat() -> SessionClientFrame {
    frame(session_client_frame::Frame::Heartbeat(Heartbeat::default()))
}

fn expiry_of(
    welcome: &ostrel_proto::ostrel::gateway::v1::Welcome,
) -> Result<SystemTime, Box<dyn std::error::Error>> {
    let expires_at = welcome
        .token_expires_at
        .ok_or("the welcome names no expiry of the token")?;
    Ok(SystemTime::try_from(expires_at)?)
}

fn step(what: &str, error: &RawError) -> Box<dyn std::error::Error> {
    format!("{what}: {error}").into()
}

fn at<T>(what: &str, result: Result<T, RawError>) -> Result<T, Box<dyn std::error::Error>> {
    result.map_err(|error| step(what, &error))
}

async fn closed_unauthenticated(
    session: &mut Session,
) -> Result<(Code, String), Box<dyn std::error::Error>> {
    loop {
        match session.next(GRACE).await {
            Ok(Some(_frame)) => {}
            Ok(None) => return Err("the session ended without a status".into()),
            Err(RawError::Status(status)) => {
                return Ok((status.code(), status.message().to_owned()));
            }
            Err(other) => return Err(other.into()),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_renewed_before_its_token_expires_outlives_it_and_one_that_was_not_is_closed_unauthenticated()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let (mut renewed, welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let (mut forgotten, _welcome) = open_with_welcome(&cluster.raw_client(1).await?).await?;
    let expires_at = expiry_of(&welcome)?;
    let opened = SystemTime::now();
    until(
        "a token issued half a lifetime after the first",
        TOKEN_LIFETIME,
        || async { (SystemTime::now() > opened + TOKEN_LIFETIME / 2).then_some(()) },
    )
    .await?;
    let fresh = cluster.raw_client(0).await?;

    at("the renewal", renewed.send(reauth(fresh.token())).await)?;
    let renewal = next_frame(&mut renewed).await?;
    let session_server_frame::Frame::ReauthOk(ok) = renewal else {
        return Err(format!("the renewal was answered {renewal:?}").into());
    };
    let renewed_until = SystemTime::try_from(ok.expires_at.ok_or("the answer names no expiry")?)?;
    until(
        "the first token expired",
        TOKEN_LIFETIME + GRACE,
        || async { (SystemTime::now() > expires_at).then_some(()) },
    )
    .await?;
    at(
        "the heartbeat of the renewed session",
        renewed.send(heartbeat()).await,
    )?;
    match forgotten.send(heartbeat()).await {
        Ok(()) | Err(RawError::Closed) => {}
        Err(other) => return Err(step("the heartbeat of the forgotten session", &other)),
    }
    let alive = at(
        "the answer of the renewed session",
        renewed.next(GRACE).await,
    )?;
    let closed = closed_unauthenticated(&mut forgotten).await?;

    assert!(
        renewed_until > expires_at,
        "{renewed_until:?} is not after {expires_at:?}"
    );
    assert!(
        matches!(
            alive.and_then(|answered| answered.frame),
            Some(session_server_frame::Frame::HeartbeatAck(_))
        ),
        "the renewed session answers"
    );
    assert_eq!(
        closed,
        (
            Code::Unauthenticated,
            "the session is no longer authenticated".to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_token_expires_is_closed_unauthenticated_though_its_responder_sends_nothing()
-> Test {
    let cluster = cluster_with(short_lived_tokens(1)?).await?;
    let (mut silent, welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let expires_at = expiry_of(&welcome)?;
    until("the token expired", TOKEN_LIFETIME + GRACE, || async {
        (SystemTime::now() > expires_at).then_some(())
    })
    .await?;

    let closed = closed_unauthenticated(&mut silent).await?;

    assert_eq!(
        closed,
        (
            Code::Unauthenticated,
            "the session is no longer authenticated".to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renewal_with_a_token_that_is_not_valid_or_is_another_clients_closes_the_session_unauthenticated()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let mut with_garbage = open_with_welcome(&cluster.raw_client(0).await?).await?.0;
    let mut with_another_client = open_with_welcome(&cluster.raw_client(1).await?).await?.0;
    let other = cluster.raw_client_as(0, OTHER_CLIENT).await?;

    with_garbage.send(reauth("not-a-token")).await?;
    with_another_client.send(reauth(other.token())).await?;
    let garbage = closed_unauthenticated(&mut with_garbage).await?;
    let another = closed_unauthenticated(&mut with_another_client).await?;

    let expected = (
        Code::Unauthenticated,
        "the session is no longer authenticated".to_owned(),
    );
    assert_eq!(garbage, expected);
    assert_eq!(another, expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_renews_its_token_through_the_session_and_keeps_serving_past_the_life_of_the_first()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    let renewals = relay
        .until_count(
            "two renewals of the token",
            Rpc::Session,
            Direction::ToNode,
            "Reauth",
            2,
            TOKEN_LIFETIME * 3 + GRACE,
        )
        .await?;
    let answered = relay
        .until_count(
            "the node answering them",
            Rpc::Session,
            Direction::ToClient,
            "ReauthOk",
            renewals.min(2),
            GRACE,
        )
        .await?;
    let served = caller
        .call(issue_call("after-two-renewals", LONG_CALL)?)
        .await;

    assert!(answered >= 2);
    assert_eq!(
        invoice_of(served)?,
        ostrel_e2e::warehouse::invoice_number("after-two-renewals")
    );
    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Hello")?,
        1,
        "one Session served throughout"
    );
    assert_eq!(responder.count("started after-two-renewals"), 1);
    Ok(())
}
