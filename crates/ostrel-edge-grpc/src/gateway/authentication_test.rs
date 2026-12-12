use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue};
use ostrel_auth::jwt::{JwsError, JwsMalformation};
use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_core::admission::rejection::Rejection;
use tonic::Code;
use tonic::metadata::MetadataMap;

use super::*;
use crate::gateway::test_support::{CLIENT, access_token, caller_auth, fixed_clock, listener, now};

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

async fn bearer() -> MetadataMap {
    metadata(&format!("Bearer {}", access_token().await))
}

#[tokio::test]
async fn the_client_an_rpc_authenticates_as_is_its_caller() {
    let authenticated = authentication()
        .authenticate(&bearer().await)
        .expect("a valid token authenticates");

    assert_eq!(authenticated.caller().client.id, CLIENT);
    assert_eq!(authenticated.caller().tenant, "");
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

    assert_eq!(authenticated.caller().client.id, CLIENT);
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
fn a_listener_that_requires_no_client_auth_needs_a_user_token() {
    let anonymous = CallerAuthentication::new(
        ListenerConfig {
            require_client_auth: false,
            ..listener()
        },
        caller_auth(),
        fixed_clock(),
    );

    let refusal = anonymous
        .authenticate(&MetadataMap::new())
        .expect_err("a listener without client auth needs a user token");

    assert_eq!(refusal.code(), Code::Unauthenticated);
    assert_eq!(refusal.message(), "a user token is required");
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

    assert_eq!(&party, authenticated.caller());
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
