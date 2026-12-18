use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue};
use ostrel_auth::cel::{AttributeValue, Attributes, ClientIdentity};
use ostrel_auth::jwt::{JwsError, JwsMalformation};
use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_core::admission::rejection::Rejection;
use tonic::Code;
use tonic::metadata::MetadataMap;

use super::*;
use crate::gateway::test_support::{
    CLIENT, USER, access_token, authentication_saying_refusals_by, authentication_trusting_users,
    caller_auth, capturing_logs, fixed_clock, listener, now, public_authentication,
};

fn authentication() -> CallerAuthentication {
    CallerAuthentication::new(listener(), caller_auth(), fixed_clock())
}

fn metadata(authorization: &str) -> MetadataMap {
    let mut metadata = MetadataMap::new();
    metadata.insert(
        "authorization",
        authorization.parse().expect("a metadata value"),
    );
    metadata
}

fn identified(authenticated: &AuthenticatedCaller) -> &Caller {
    authenticated
        .caller()
        .expect("the client its token names identifies the caller")
}

async fn bearer() -> MetadataMap {
    metadata(&format!("Bearer {}", access_token().await))
}

#[tokio::test]
async fn the_client_an_rpc_authenticates_as_is_its_caller() {
    let authenticated = authentication()
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    assert_eq!(identified(&authenticated).client.id, CLIENT);
    assert_eq!(identified(&authenticated).tenant, "");
}

#[tokio::test]
async fn an_rpc_keeps_the_token_the_admission_of_its_call_reads() {
    let token = access_token().await;

    let authenticated = authentication()
        .authenticate(&metadata(&format!("Bearer {token}")))
        .expect("a valid token authenticates");

    assert_eq!(authenticated.client_token(), Some(token.as_str()));
}

#[test]
fn an_rpc_without_authorization_metadata_is_unauthenticated() {
    let refusal = authentication()
        .authenticate(&MetadataMap::new())
        .expect_err("an RPC without a token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is missing");
}

#[test]
fn an_rpc_whose_token_does_not_verify_is_unauthenticated() {
    let refusal = authentication()
        .authenticate(&metadata("Bearer not.a.token"))
        .expect_err("an RPC with a forged token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is not valid");
}

#[test]
fn an_rpc_with_another_authorization_scheme_is_unauthenticated() {
    let refusal = authentication()
        .authenticate(&metadata("Basic bGVnYWN5LWJhdGNoOnMzY3IzdA=="))
        .expect_err("only bearer tokens authenticate an RPC");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(
        refusal.message(),
        "the authorization metadata carries no bearer token"
    );
}

#[test]
fn an_rpc_whose_authorization_metadata_names_no_scheme_is_unauthenticated() {
    let refusal = authentication()
        .authenticate(&metadata("an.opaque.credential"))
        .expect_err("a credential without a scheme is no bearer token");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(
        refusal.message(),
        "the authorization metadata carries no bearer token"
    );
}

#[tokio::test]
async fn the_access_token_of_an_authenticated_caller_stays_out_of_its_debug_output() {
    let token = access_token().await;

    let authenticated = authentication()
        .authenticate(&metadata(&format!("Bearer {token}")))
        .expect("a valid token authenticates");

    let described = format!("{authenticated:?}");
    assert!(
        !described.contains(&token),
        "an access token is a credential until it expires, got {described}"
    );
    assert!(
        described.contains(CLIENT),
        "the client it authenticated as is described, got {described}"
    );
}

#[test]
fn an_rpc_with_an_empty_bearer_token_is_unauthenticated() {
    let refusal = authentication()
        .authenticate(&metadata("Bearer    "))
        .expect_err("an empty token is no token");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(
        refusal.message(),
        "the authorization metadata carries no bearer token"
    );
}

#[test]
fn an_rpc_whose_authorization_metadata_is_not_text_is_unauthenticated() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_bytes(b"Bearer \xff\xfe").expect("a header value"),
    );

    let refusal = authentication()
        .authenticate(&MetadataMap::from_headers(headers))
        .expect_err("metadata that is not text carries no token");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the authorization metadata is not text");
}

#[tokio::test]
async fn the_bearer_scheme_matches_in_any_letter_case() {
    let token = access_token().await;

    let authenticated = authentication()
        .authenticate(&metadata(&format!("bEaReR {token}")))
        .expect("the scheme is case insensitive");

    assert_eq!(identified(&authenticated).client.id, CLIENT);
}

#[tokio::test]
async fn an_expired_access_token_is_unauthenticated() {
    let token = access_token().await;
    let an_hour_later = CallerAuthentication::new(
        listener(),
        caller_auth(),
        Arc::new(|| now() + Duration::from_secs(3_600)),
    );

    let refusal = an_hour_later
        .authenticate(&metadata(&format!("Bearer {token}")))
        .expect_err("an expired token is refused");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is not valid");
}

#[test]
fn an_rpc_without_a_token_on_a_listener_that_requires_no_client_auth_is_judged_by_its_party() {
    let authenticated = public_authentication()
        .authenticate(&MetadataMap::new())
        .expect("what the RPC names as its user is not known before its header is read");

    assert_eq!(authenticated.caller(), None);
    assert_eq!(authenticated.client_token(), None);
}

#[tokio::test]
async fn a_deferred_rpc_that_names_no_user_is_refused_for_the_user_token_it_lacks() {
    let authentication = public_authentication();
    let authenticated = authentication
        .authenticate(&MetadataMap::new())
        .expect("the judgement is deferred");

    let refusal = authentication
        .party(&authenticated, "")
        .await
        .expect_err("neither a client nor a user identifies the caller");

    assert_eq!(refusal, Rejection::UserTokenRequired);
}

#[tokio::test]
async fn a_deferred_rpc_that_names_a_user_acts_as_that_user_alone() {
    let authentication = public_authentication();
    let authenticated = authentication
        .authenticate(&MetadataMap::new())
        .expect("the judgement is deferred");

    let party = authentication
        .party(&authenticated, &access_token().await)
        .await
        .expect("a user token identifies the caller");

    assert_eq!(party.client, ClientIdentity::default());
    assert_eq!(
        party.user.get("subject"),
        Some(&AttributeValue::String(USER.to_owned()))
    );
}

#[tokio::test]
async fn a_request_that_names_no_user_acts_as_its_client_on_a_listener_that_requires_no_client_auth()
 {
    let authentication = public_authentication();
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    let party = authentication
        .party(&authenticated, "")
        .await
        .expect("a client token alone re-attaches, gets and cancels");

    assert_eq!(party.client.id, CLIENT);
    assert_eq!(party.user, Attributes::default());
}

#[tokio::test]
async fn a_deferred_rpc_that_names_a_user_the_node_cannot_verify_is_refused() {
    let authentication = public_authentication();
    let authenticated = authentication
        .authenticate(&MetadataMap::new())
        .expect("the judgement is deferred");

    let refusal = authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("a forged user token identifies nobody");

    assert_eq!(
        refusal,
        Rejection::UserTokenInvalid(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[test]
fn an_rpc_on_a_listener_that_requires_no_client_auth_still_refuses_a_client_token_that_does_not_verify()
 {
    let refusal = public_authentication()
        .authenticate(&metadata("Bearer not.a.token"))
        .expect_err("a token that is offered is judged whatever the listener requires");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is not valid");
}

#[tokio::test]
async fn a_user_token_on_a_listener_that_requires_a_client_adds_its_user_to_the_client() {
    let authentication = authentication_trusting_users();
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    let party = authentication
        .party(&authenticated, &access_token().await)
        .await
        .expect("both identify the caller");

    assert_eq!(party.client.id, CLIENT);
    assert_eq!(
        party.user.get("subject"),
        Some(&AttributeValue::String(USER.to_owned()))
    );
}

#[test]
fn a_session_on_a_listener_that_requires_no_client_auth_needs_a_client_token() {
    let refusal = public_authentication()
        .authenticate_session(&MetadataMap::new())
        .expect_err("a Session carries no call header, so no user can stand for it");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is missing");
}

#[tokio::test]
async fn a_session_on_a_listener_that_requires_no_client_auth_opens_with_a_client_token() {
    let authenticated = public_authentication()
        .authenticate_session(&bearer().await)
        .expect("a valid client token authenticates a Session wherever it opens");

    assert!(authenticated.client_token().is_some());
}

#[test]
fn a_session_on_a_listener_that_requires_client_auth_is_refused_without_a_token_as_an_rpc_is() {
    let refusal = authentication()
        .authenticate_session(&MetadataMap::new())
        .expect_err("a Session needs a client token");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "the client access token is missing");
}

#[tokio::test]
async fn a_request_that_names_no_user_acts_as_its_client_alone() {
    let authentication = authentication();
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    let party = authentication
        .party(&authenticated, "")
        .await
        .expect("the Client is the party");

    assert_eq!(&party, identified(&authenticated));
}

#[tokio::test]
async fn a_request_that_names_a_user_the_node_cannot_verify_is_refused_unauthenticated() {
    let authentication = authentication();
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    let refusal = authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("the node trusts no issuer of user tokens");

    assert_eq!(
        refusal,
        Rejection::UserTokenInvalid(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[tokio::test]
async fn a_listener_that_accepts_no_user_auth_refuses_a_request_that_names_a_user() {
    let authentication = CallerAuthentication::new(
        ListenerConfig {
            accept_user_auth: false,
            ..listener()
        },
        caller_auth(),
        fixed_clock(),
    );
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    let refusal = authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("the listener accepts no user auth");

    assert_eq!(refusal, Rejection::UserAuthNotAccepted);
}

fn counting() -> (
    CallerAuthentication,
    ostrel_core::auth_failures::AuthFailures,
) {
    let failures = ostrel_core::auth_failures::AuthFailures::default();
    (
        CallerAuthentication::new(listener(), caller_auth(), fixed_clock())
            .counting(failures.clone()),
        failures,
    )
}

fn refused_by_grpc(
    failures: &ostrel_core::auth_failures::AuthFailures,
    reason: ostrel_core::auth_failures::AuthFailureReason,
) -> u64 {
    failures.total(ostrel_core::auth_failures::AuthSurface::Grpc, reason)
}

#[test]
fn an_rpc_whose_authorization_is_not_text_is_counted_as_malformed() {
    use ostrel_core::auth_failures::AuthFailureReason;
    let (authentication, failures) = counting();
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_bytes(b"Bearer \xff\xfe").expect("a header value"),
    );

    drop(authentication.authenticate(&MetadataMap::from_headers(headers)));

    assert_eq!(refused_by_grpc(&failures, AuthFailureReason::Malformed), 1);
    assert_eq!(refused_by_grpc(&failures, AuthFailureReason::Missing), 0);
}

#[tokio::test]
async fn an_rpc_with_no_token_a_session_with_none_and_a_valid_rpc_count_as_they_are_refused() {
    use ostrel_core::auth_failures::AuthFailureReason;
    let (authentication, failures) = counting();

    drop(authentication.authenticate(&MetadataMap::new()));
    drop(authentication.authenticate_session(&MetadataMap::new()));
    assert!(authentication.authenticate(&bearer().await).is_ok());

    assert_eq!(refused_by_grpc(&failures, AuthFailureReason::Missing), 2);
    for reason in [
        AuthFailureReason::Malformed,
        AuthFailureReason::Expired,
        AuthFailureReason::Invalid,
    ] {
        assert_eq!(refused_by_grpc(&failures, reason), 0, "{reason:?}");
    }
}

// ---- the user the edge reads for the cap on streams

fn refusals_by(clock: &Arc<std::sync::atomic::AtomicU64>) -> ostrel_auth::user_auth::RefusalLog {
    let clock = Arc::clone(clock);
    ostrel_auth::user_auth::RefusalLog::new(
        ostrel_auth::user_auth::REFUSAL_LOG_INTERVAL,
        Arc::new(move || Duration::from_secs(clock.load(std::sync::atomic::Ordering::SeqCst))),
    )
}

#[tokio::test]
async fn a_refused_user_token_is_counted_into_the_refusal_log_once_by_the_edge_and_the_admission_together()
 {
    let (logs, _logging) = capturing_logs();
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (authentication, loud) = authentication_saying_refusals_by(refusals_by(&clock));
    let authentication =
        authentication.reading_users_for_stream_caps_by(Arc::new(loud.saying_nothing()));
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("the client token is valid");

    for _request in 0..2 {
        assert!(
            authentication
                .user_of(&authenticated, "not.a.token")
                .await
                .is_none()
        );
        assert!(
            authentication
                .party(&authenticated, "not.a.token")
                .await
                .is_err()
        );
        clock.fetch_add(
            ostrel_auth::user_auth::REFUSAL_LOG_INTERVAL.as_secs(),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    let said = logs.lines_with("the user token was refused");
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter().all(|line| line.contains("refusals_not_said=0")),
        "each refused request was counted once, however many times it was verified: {said:?}"
    );
}

#[tokio::test]
async fn the_edge_reads_a_valid_user_token_as_the_admission_does() {
    let (authentication, loud) = authentication_saying_refusals_by(refusals_by(&Arc::default()));
    let authentication =
        authentication.reading_users_for_stream_caps_by(Arc::new(loud.saying_nothing()));
    let authenticated = authentication
        .authenticate(&bearer().await)
        .expect("the client token is valid");

    let user = authentication
        .user_of(&authenticated, &access_token().await)
        .await
        .expect("the issuer of the token is trusted");

    assert_eq!(
        user.get("subject"),
        Some(&AttributeValue::String(USER.to_owned()))
    );
}
