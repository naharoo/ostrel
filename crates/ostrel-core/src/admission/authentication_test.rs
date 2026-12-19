use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{AttributeValue, ClientIdentity};
use ostrel_auth::user_auth::{REFUSAL_LOG_INTERVAL, RefusalLog};
use ostrel_gateway_proto::identifiers::Ts;
use ostrel_gateway_proto::ostrel::gateway::v1::RejectReason;

use super::*;
use crate::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use crate::test_support::{
    LOCAL_START_MICROS, access_token, authz_defaults, client_auth, listener, logging, system_time,
    tenant_expression, user_auth,
};

const CLIENT: &str = "orders-app";

fn now() -> SystemTime {
    system_time(Ts::try_from(LOCAL_START_MICROS).expect("a timestamp"))
}

fn caller_auth() -> CallerAuth {
    CallerAuth::new(
        client_auth(),
        tenant_expression(),
        authz_defaults(),
        RefusalLog::silent(),
    )
}

fn authentication_on(listener_name: &str) -> CallerAuthentication {
    CallerAuthentication::new(
        listener(listener_name),
        caller_auth().with_user_auth(user_auth()),
        Arc::new(now),
    )
}

fn authentication() -> CallerAuthentication {
    authentication_on("internal")
}

fn bearer() -> String {
    format!("Bearer {}", access_token(CLIENT, now()))
}

fn identified(authenticated: &AuthenticatedCaller) -> &Caller {
    authenticated
        .caller()
        .expect("the client its token names identifies the caller")
}

#[test]
fn the_client_a_bearer_token_names_is_the_caller() {
    let token = access_token(CLIENT, now());

    let authenticated = authentication()
        .authenticate(Some(&format!("Bearer {token}")))
        .expect("a valid token authenticates");

    assert_eq!(identified(&authenticated).client.id, CLIENT);
    assert_eq!(authenticated.client_token(), Some(token.as_str()));
}

#[test]
fn a_request_without_authorization_is_refused_for_the_missing_client_token() {
    let refusal = authentication()
        .authenticate(None)
        .expect_err("a listener that requires client auth refuses a request with no token");

    assert_eq!(refusal, Rejection::ClientTokenMissing);
}

#[test]
fn a_token_that_does_not_verify_is_refused() {
    let refusal = authentication()
        .authenticate(Some("Bearer not.a.token"))
        .expect_err("a forged token is refused");

    assert_eq!(refusal.reason(), RejectReason::Unauthenticated);
    assert_eq!(refusal.detail(), "the client access token is not valid");
}

#[test]
fn a_scheme_other_than_bearer_is_refused_with_no_detail_code() {
    let refusal = authentication()
        .authenticate(Some("Basic bGVnYWN5LWJhdGNoOnMzY3IzdA=="))
        .expect_err("only bearer tokens authenticate");

    assert_eq!(refusal, Rejection::AuthorizationNotABearerToken);
    assert_eq!(refusal.reason(), RejectReason::Unauthenticated);
    assert_eq!(
        refusal.detail(),
        "the authorization metadata carries no bearer token"
    );
    assert_eq!(refusal.detail_code(), "");
}

#[test]
fn a_credential_naming_no_scheme_is_refused_as_no_bearer_token() {
    let refusal = authentication()
        .authenticate(Some("an.opaque.credential"))
        .expect_err("a credential without a scheme is no bearer token");

    assert_eq!(refusal, Rejection::AuthorizationNotABearerToken);
}

#[test]
fn an_empty_bearer_token_is_refused_as_no_bearer_token() {
    let refusal = authentication()
        .authenticate(Some("Bearer    "))
        .expect_err("an empty token is no token");

    assert_eq!(refusal, Rejection::AuthorizationNotABearerToken);
}

#[test]
fn an_authorization_that_is_not_text_is_refused_with_no_detail_code() {
    let refusal = Rejection::AuthorizationNotText;

    assert_eq!(refusal.reason(), RejectReason::Unauthenticated);
    assert_eq!(refusal.detail(), "the authorization metadata is not text");
    assert_eq!(refusal.detail_code(), "");
}

#[test]
fn the_bearer_scheme_matches_in_any_letter_case() {
    let token = access_token(CLIENT, now());

    let authenticated = authentication()
        .authenticate(Some(&format!("bEaReR {token}")))
        .expect("the scheme is case insensitive");

    assert_eq!(identified(&authenticated).client.id, CLIENT);
}

#[test]
fn an_expired_token_is_refused() {
    let token = access_token(CLIENT, now());
    let an_hour_later = CallerAuthentication::new(
        listener("internal"),
        caller_auth(),
        Arc::new(|| now() + Duration::from_hours(1)),
    );

    let refusal = an_hour_later
        .authenticate(Some(&format!("Bearer {token}")))
        .expect_err("an expired token is refused");

    assert_eq!(refusal.detail(), "the client access token is not valid");
}

#[test]
fn the_token_of_an_authenticated_caller_stays_out_of_its_debug_output() {
    let token = access_token(CLIENT, now());

    let authenticated = authentication()
        .authenticate(Some(&format!("Bearer {token}")))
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
fn a_request_without_a_token_on_a_listener_that_requires_no_client_auth_is_judged_by_its_party() {
    let authenticated = authentication_on("anonymous")
        .authenticate(None)
        .expect("what the request names as its user is not known yet");

    assert_eq!(authenticated.caller(), None);
    assert_eq!(authenticated.client_token(), None);
}

#[test]
fn a_token_that_is_offered_is_judged_whatever_the_listener_requires() {
    let refusal = authentication_on("anonymous")
        .authenticate(Some("Bearer not.a.token"))
        .expect_err("a token that is offered is judged");

    assert_eq!(refusal.detail(), "the client access token is not valid");
}

#[tokio::test]
async fn a_deferred_request_that_names_no_user_is_refused_for_the_user_token_it_lacks() {
    let authentication = authentication_on("anonymous");
    let authenticated = authentication.authenticate(None).expect("deferred");

    let refusal = authentication
        .party(&authenticated, "")
        .await
        .expect_err("neither a client nor a user identifies the caller");

    assert_eq!(refusal, Rejection::UserTokenRequired);
}

#[tokio::test]
async fn a_deferred_request_that_names_a_user_acts_as_that_user_alone() {
    let authentication = authentication_on("anonymous");
    let authenticated = authentication.authenticate(None).expect("deferred");

    let party = authentication
        .party(&authenticated, &access_token(CLIENT, now()))
        .await
        .expect("a user token identifies the caller");

    assert_eq!(party.client, ClientIdentity::default());
    assert_eq!(
        party.user.get("subject"),
        Some(&AttributeValue::String(CLIENT.to_owned()))
    );
}

#[tokio::test]
async fn a_request_that_names_no_user_acts_as_its_client_alone() {
    let authentication = authentication();
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    let party = authentication
        .party(&authenticated, "")
        .await
        .expect("the Client is the party");

    assert_eq!(&party, identified(&authenticated));
}

#[tokio::test]
async fn a_user_the_listener_does_not_accept_is_refused_before_its_token_is_read() {
    let mut not_accepting = listener("internal");
    not_accepting.accept_user_auth = false;
    let authentication = CallerAuthentication::new(not_accepting, caller_auth(), Arc::new(now));
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    let refusal = authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("the listener accepts no user auth");

    assert_eq!(refusal, Rejection::UserAuthNotAccepted);
}

#[tokio::test]
async fn a_user_the_node_cannot_verify_is_refused() {
    let authentication = authentication();
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    let refusal = authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("a forged user token identifies nobody");

    assert_eq!(refusal.reason(), RejectReason::Unauthenticated);
    assert_eq!(refusal.detail(), "the user token is not valid");
}

/// A refusal log on a clock the test moves, in microseconds.
fn refusal_log_on(clock: &Arc<std::sync::atomic::AtomicU64>) -> RefusalLog {
    let clock = Arc::clone(clock);
    RefusalLog::new(
        REFUSAL_LOG_INTERVAL,
        Arc::new(move || Duration::from_micros(clock.load(std::sync::atomic::Ordering::SeqCst))),
    )
}

#[tokio::test]
async fn a_user_token_the_node_refuses_is_said_through_the_refusal_log_the_auth_was_given() {
    let (logs, _logging) = logging();
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let authentication = CallerAuthentication::new(
        listener("internal"),
        CallerAuth::new(
            client_auth(),
            tenant_expression(),
            authz_defaults(),
            refusal_log_on(&clock),
        ),
        Arc::new(now),
    );
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    for _ in 0..2 {
        authentication
            .party(&authenticated, "not-a-jwt")
            .await
            .expect_err("a node with no user issuer refuses every user token");
    }
    clock.store(
        u64::try_from(REFUSAL_LOG_INTERVAL.as_micros()).expect("fits"),
        std::sync::atomic::Ordering::SeqCst,
    );
    authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("a node with no user issuer refuses every user token");

    let said = logs.lines_with("the user token was refused");
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("refusals_not_said=0"), "{said:?}");
    assert!(said[1].contains("refusals_not_said=1"), "{said:?}");
}

#[tokio::test]
async fn a_silent_refusal_log_says_no_refusal() {
    let (logs, _logging) = logging();
    let authentication =
        CallerAuthentication::new(listener("internal"), caller_auth(), Arc::new(now));
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    authentication
        .party(&authenticated, "not-a-jwt")
        .await
        .expect_err("a node with no user issuer refuses every user token");

    assert_eq!(
        logs.lines_with("the user token was refused"),
        Vec::<String>::new()
    );
}

#[test]
fn a_session_on_a_listener_that_requires_no_client_auth_needs_a_client_token() {
    let refusal = authentication_on("anonymous")
        .authenticate_session(None)
        .expect_err("a Session carries no call header, so no user can stand for it");

    assert_eq!(refusal, Rejection::ClientTokenMissing);
}

#[test]
fn a_session_on_a_listener_that_requires_no_client_auth_opens_with_a_client_token() {
    let authenticated = authentication_on("anonymous")
        .authenticate_session(Some(&bearer()))
        .expect("a valid client token authenticates a Session wherever it opens");

    assert!(authenticated.client_token().is_some());
}

#[test]
fn a_session_on_a_listener_that_requires_client_auth_is_refused_without_a_token() {
    let refusal = authentication()
        .authenticate_session(None)
        .expect_err("a Session needs a client token");

    assert_eq!(refusal, Rejection::ClientTokenMissing);
}

#[test]
fn the_listener_and_the_instant_are_the_ones_it_was_built_with() {
    let authentication = authentication();

    assert_eq!(authentication.listener().name, "internal");
    assert_eq!(authentication.now(), now());
}

/// Every surface and reason that has counted at least one refusal, with how many.
fn counted(failures: &AuthFailures) -> Vec<(AuthSurface, AuthFailureReason, u64)> {
    let mut found = Vec::new();
    for surface in AuthSurface::ALL {
        for reason in AuthFailureReason::ALL {
            let total = failures.total(surface, reason);
            if total > 0 {
                found.push((surface, reason, total));
            }
        }
    }
    found
}

fn counting(listener_name: &str) -> (CallerAuthentication, AuthFailures) {
    let failures = AuthFailures::default();
    (
        authentication_on(listener_name).counting(failures.clone()),
        failures,
    )
}

#[test]
fn a_request_with_no_token_is_counted_once_as_missing_on_the_surface_of_its_listener() {
    let (authentication, failures) = counting("internal");

    drop(authentication.authenticate(None));

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Missing, 1)]
    );
}

#[test]
fn a_listener_of_the_http_kind_counts_on_the_http_surface() {
    let mut http = listener("internal");
    http.kind = ostrel_config::ListenerKind::Http;
    let failures = AuthFailures::default();
    let authentication =
        CallerAuthentication::new(http, caller_auth(), Arc::new(now)).counting(failures.clone());

    drop(authentication.authenticate(None));

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Http, AuthFailureReason::Missing, 1)]
    );
}

#[test]
fn each_refusal_of_a_header_is_counted_under_its_own_reason() {
    let (authentication, failures) = counting("internal");

    drop(authentication.authenticate(Some("Basic bGVnYWN5LWJhdGNoOnMzY3IzdA==")));
    drop(authentication.authenticate(Some("Bearer not.a.token")));
    drop(authentication.authenticate(Some("Bearer not.a.token")));

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Malformed, 3),]
    );
}

#[test]
fn an_expired_token_is_counted_as_expired() {
    let token = access_token(CLIENT, now());
    let failures = AuthFailures::default();
    let an_hour_later = CallerAuthentication::new(
        listener("internal"),
        caller_auth(),
        Arc::new(|| now() + Duration::from_hours(1)),
    )
    .counting(failures.clone());

    drop(an_hour_later.authenticate(Some(&format!("Bearer {token}"))));

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Expired, 1)]
    );
}

#[test]
fn a_token_that_authenticates_counts_nothing() {
    let (authentication, failures) = counting("internal");

    let authenticated = authentication.authenticate(Some(&bearer()));

    assert!(authenticated.is_ok());
    assert_eq!(counted(&failures), Vec::new());
}

#[test]
fn a_request_that_needs_no_client_token_and_has_none_counts_nothing_until_a_session_asks_for_it() {
    let (authentication, failures) = counting("anonymous");

    assert!(authentication.authenticate(None).is_ok());
    assert_eq!(counted(&failures), Vec::new());

    drop(authentication.authenticate_session(None));
    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Missing, 1)]
    );
}

#[tokio::test]
async fn a_user_the_node_cannot_verify_is_counted_once_and_a_user_it_verifies_counts_nothing() {
    let (authentication, failures) = counting("internal");
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    drop(authentication.party(&authenticated, "not-a-jwt").await);
    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Malformed, 1)]
    );

    drop(
        authentication
            .party(&authenticated, &access_token(CLIENT, now()))
            .await,
    );
    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Malformed, 1)]
    );
}

#[tokio::test]
async fn a_deferred_request_that_names_no_user_is_counted_as_missing() {
    let (authentication, failures) = counting("anonymous");
    let authenticated = authentication.authenticate(None).expect("deferred");

    drop(authentication.party(&authenticated, "").await);

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Missing, 1)]
    );
}

#[tokio::test]
async fn a_user_the_listener_does_not_accept_is_counted_as_not_accepted() {
    let mut not_accepting = listener("internal");
    not_accepting.accept_user_auth = false;
    let failures = AuthFailures::default();
    let authentication = CallerAuthentication::new(not_accepting, caller_auth(), Arc::new(now))
        .counting(failures.clone());
    let authenticated = authentication
        .authenticate(Some(&bearer()))
        .expect("a valid token authenticates");

    drop(authentication.party(&authenticated, "not-a-jwt").await);

    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::NotAccepted, 1)]
    );
}

#[test]
fn a_refusal_an_edge_decides_is_counted_where_the_core_counts_its_own() {
    let (authentication, failures) = counting("internal");

    let answered = authentication.counted_refusal(Rejection::AuthorizationNotText);

    assert_eq!(answered, Rejection::AuthorizationNotText);
    assert_eq!(
        counted(&failures),
        vec![(AuthSurface::Grpc, AuthFailureReason::Malformed, 1)]
    );
    assert_eq!(
        authentication.counted_refusal(Rejection::UnknownOp),
        Rejection::UnknownOp
    );
    assert_eq!(counted(&failures).len(), 1);
}
