//! The access token of a responder's Session: renewed before it expires, or the Session is closed when it does.

use std::time::{Duration, SystemTime};

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions};
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::raw_client::{RawClient, RawError, hello};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Heartbeat, ReAuth, SessionClientFrame, session_client_frame, session_server_frame,
};
use tonic::Code;

use crate::issued_tokens::TokenIssuer;
use crate::session::{Session, frame, next_frame, open_with_welcome};
use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call, options};

/// The lifetime of the tokens the node grants on a cluster with no manual clock, whose nodes read the system clock. The SDK renews at a heartbeat
/// once two thirds of it have passed on the clock it is given, which a scenario moves by `advance` on the
/// responder; one that does not is far from any expiry however slow the machine is.
pub(crate) const TOKEN_LIFETIME: Duration = Duration::from_secs(33);
const HEARTBEAT: Duration = Duration::from_millis(250);
/// The lifetime of a token a scenario signs to renew a session with, longer than any token the node granted it.
const RENEWAL_LIFETIME: Duration = Duration::from_hours(1);
/// How long before now the token of a session that is spent expired: past its expiry, within the 30 s the node
/// tolerates when it lets a token in, so that the Session opens and is closed by the first check of its token.
const EXPIRED_WITHIN_THE_SKEW: Duration = Duration::from_secs(1);
/// How far a responder's clock moves to make a token it just fetched due for renewal: two thirds of its lifetime.
const RENEWAL_DUE: Duration = Duration::from_secs(22);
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

/// The lifetime of the tokens a cluster on a manual clock grants: no real time a scenario takes comes near it, and
/// the SDK, which renews at two thirds of it on its own clock, never renews by itself. A token expires when the
/// scenario moves the clock of the nodes past it.
pub(crate) const TOKEN_LIFETIME_ON_A_MANUAL_CLOCK: Duration = Duration::from_hours(1);

/// How far a scenario moves the clock of the nodes to pass the expiry of the token its clients and responders were
/// granted at the start: one second past it, which is within the skew the node tolerates when it lets a token in
/// ([`EXPIRED_WITHIN_THE_SKEW`] is the same second). A caller that holds such a token is let in once after the move,
/// which the first scenario of `token_endpoint` relies on, and a Session is closed by its first check.
pub(crate) const PAST_THE_EXPIRY: Duration = Duration::from_secs(3601);

/// [`short_lived_tokens`] on a manual clock whose tokens live [`TOKEN_LIFETIME_ON_A_MANUAL_CLOCK`].
pub(crate) fn short_lived_tokens_on_a_manual_clock(
    nodes: usize,
) -> Result<ClusterOptions, Box<dyn std::error::Error>> {
    let mut options = short_lived_tokens(nodes)?;
    options.extra.options.manual_clock = true;
    options.extra.options.token_ttl = Some(TOKEN_LIFETIME_ON_A_MANUAL_CLOCK);
    Ok(options)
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
    welcome: &ostrel_gateway_proto::ostrel::gateway::v1::Welcome,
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
async fn a_renewal_is_answered_with_the_expiry_of_the_token_it_carried_and_the_session_answers_after_it()
-> Test {
    let options = short_lived_tokens(1)?;
    let cluster = cluster_with(options.clone()).await?;
    let (mut renewed, welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let first_expiry = expiry_of(&welcome)?;
    let longer = TokenIssuer::of(&cluster, &options.extra.options, RENEWAL_LIFETIME)?
        .issued_at(CLIENT_ID, SystemTime::now())?;

    at(
        "the renewal",
        renewed.send(reauth(longer.token.expose())).await,
    )?;
    let renewal = next_frame(&mut renewed).await?;
    let session_server_frame::Frame::ReauthOk(ok) = renewal else {
        return Err(format!("the renewal was answered {renewal:?}").into());
    };
    let renewed_until = SystemTime::try_from(ok.expires_at.ok_or("the answer names no expiry")?)?;
    at(
        "the heartbeat of the renewed session",
        renewed.send(heartbeat()).await,
    )?;
    let alive = at(
        "the answer of the renewed session",
        renewed.next(GRACE).await,
    )?;

    assert_eq!(
        renewed_until, longer.expires_at,
        "the answer names the expiry of the token it carried"
    );
    assert!(
        renewed_until > first_expiry,
        "{renewed_until:?} is not after {first_expiry:?}"
    );
    assert!(
        matches!(
            alive.and_then(|answered| answered.frame),
            Some(session_server_frame::Frame::HeartbeatAck(_))
        ),
        "the renewed session answers"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_token_has_expired_is_closed_unauthenticated_though_its_responder_sends_nothing()
-> Test {
    let options = short_lived_tokens(1)?;
    let cluster = cluster_with(options.clone()).await?;
    let spent = TokenIssuer::of(&cluster, &options.extra.options, TOKEN_LIFETIME)?.expired(
        CLIENT_ID,
        TOKEN_LIFETIME,
        EXPIRED_WITHIN_THE_SKEW,
    )?;
    let raw = RawClient::with_token(&cluster.node(0).data_endpoint(), spent.token.expose())?;
    let mut silent = raw.session();
    silent.send(hello()).await?;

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
async fn a_responder_whose_clock_sees_its_token_due_renews_it_through_the_session_and_keeps_serving_past_two_renewals()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    for renewal in 1..=2 {
        responder.advance_clock(RENEWAL_DUE).await?;
        relay
            .until_count(
                "the renewal of the token",
                Rpc::Session,
                Direction::ToNode,
                "Reauth",
                renewal,
                GRACE,
            )
            .await?;
        relay
            .until_count(
                "the node answering it",
                Rpc::Session,
                Direction::ToClient,
                "ReauthOk",
                renewal,
                GRACE,
            )
            .await?;
    }
    let served = caller
        .call(issue_call("after-two-renewals", LONG_CALL)?)
        .await;

    assert_eq!(
        invoice_of(served)?,
        ostrel_e2e::warehouse::invoice_number("after-two-renewals")
    );
    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Reauth")?,
        2,
        "a renewal for each time the responder's clock made its token due, and no other"
    );
    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Hello")?,
        1,
        "one Session served throughout"
    );
    responder.exactly("started after-two-renewals", 1).await?;
    Ok(())
}
