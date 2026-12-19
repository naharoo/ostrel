use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, PRAGMA, RETRY_AFTER, WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ostrel_auth::client::{
    AuthorizationServerMetadata, ClientAuth, TokenEndpointLimits, TrustedProxies,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};

use crate::http_calls_support::Gate;
use crate::test_support::stalled_after;
use ostrel_auth::oauth_fixture::{
    NOW, PARTNER, PARTNER_SEED, at, client_auth, client_auth_config, client_auth_replaying,
    expected_jwks, partner_assertion, partner_assertion_for,
};

const FORM: &str = "application/x-www-form-urlencoded";

struct Node {
    router: Router,
    client_auth: Arc<ClientAuth>,
    clock: Arc<Mutex<SystemTime>>,
    failures: AuthFailures,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Node {
    fn new() -> Self {
        Self::trusting(TrustedProxies::default())
    }

    fn trusting(trusted_proxies: TrustedProxies) -> Self {
        Self::limited_by(trusted_proxies, |routes| routes)
    }

    /// A node whose routes are given `limit` to decide their limits on a clock of their own.
    fn limited_by(
        trusted_proxies: TrustedProxies,
        limit: impl FnOnce(OAuthRoutes) -> OAuthRoutes,
    ) -> Self {
        Self::over(client_auth(), trusted_proxies, limit)
    }

    /// A node that remembers `capacity` live assertions of its `private_key_jwt` Clients and no more.
    fn replaying(capacity: usize) -> Self {
        Self::over(
            client_auth_replaying(capacity),
            TrustedProxies::default(),
            |routes| routes,
        )
    }

    /// A node whose token endpoint tells `limits` to the observer it has.
    fn observing(limits: TokenEndpointLimits) -> Self {
        Self::over_limits(
            client_auth(),
            TrustedProxies::default(),
            Arc::new(limits),
            |routes| routes,
        )
    }

    fn over(
        client_auth: ClientAuth,
        trusted_proxies: TrustedProxies,
        limit: impl FnOnce(OAuthRoutes) -> OAuthRoutes,
    ) -> Self {
        Self::over_limits(
            client_auth,
            trusted_proxies,
            Arc::new(TokenEndpointLimits::default()),
            limit,
        )
    }

    fn over_limits(
        client_auth: ClientAuth,
        trusted_proxies: TrustedProxies,
        limits: Arc<TokenEndpointLimits>,
        limit: impl FnOnce(OAuthRoutes) -> OAuthRoutes,
    ) -> Self {
        let client_auth = Arc::new(client_auth);
        let clock = Arc::new(Mutex::new(at(NOW)));
        let reading = Arc::clone(&clock);
        let failures = AuthFailures::default();
        let routes = limit(OAuthRoutes::new(
            Arc::clone(&client_auth),
            limits,
            &AuthorizationServerMetadata::from_config(&client_auth_config()),
            trusted_proxies,
            Arc::new(move || *reading.lock().unwrap()),
        ))
        .counting(failures.clone());
        Self {
            router: routes.into_router(),
            client_auth,
            clock,
            failures,
        }
    }

    /// The credentials the token endpoint refused for `reason`.
    fn refused(&self, reason: AuthFailureReason) -> u64 {
        self.failures.total(AuthSurface::Token, reason)
    }

    fn advance(&self, by: Duration) {
        *self.clock.lock().unwrap() += by;
    }

    async fn send(&self, request: Request<Body>, source: IpAddr) -> Answer {
        let mut request = request;
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(source, 40_000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, usize::MAX).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            },
        }
    }

    async fn post_form(&self, form: &str, source: IpAddr) -> Answer {
        self.send(
            token_post().body(Body::from(form.to_owned())).unwrap(),
            source,
        )
        .await
    }

    async fn post_basic(&self, credentials: &str, form: &str, source: IpAddr) -> Answer {
        let request = token_post()
            .header(
                AUTHORIZATION,
                format!("Basic {}", STANDARD.encode(credentials)),
            )
            .body(Body::from(form.to_owned()))
            .unwrap();
        self.send(request, source).await
    }

    async fn get(&self, path: &str, source: IpAddr) -> Answer {
        self.send(Request::get(path).body(Body::empty()).unwrap(), source)
            .await
    }
}

fn token_post() -> axum::http::request::Builder {
    Request::post("/oauth2/token").header(CONTENT_TYPE, FORM)
}

fn source(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(10, 0, 0, last))
}

const CLIENT_CREDENTIALS: &str = "grant_type=client_credentials";

#[tokio::test]
async fn basic_credentials_buy_an_access_token_of_their_client() {
    let node = Node::new();
    let answer = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.headers[CONTENT_TYPE], "application/json");
    assert_eq!(answer.headers[CACHE_CONTROL], "no-store");
    assert_eq!(answer.headers[PRAGMA], "no-cache");
    assert_eq!(answer.body["token_type"], "Bearer");
    assert_eq!(answer.body["expires_in"], 900);
    assert_eq!(answer.body.as_object().unwrap().len(), 3);
    let client = node
        .client_auth
        .validate_access_token(answer.body["access_token"].as_str().unwrap(), at(NOW))
        .unwrap();
    assert_eq!(client.identity.id, "legacy-batch");
}

#[tokio::test]
async fn a_posted_secret_buys_an_access_token_of_its_client() {
    let node = Node::new();
    let answer = node
        .post_form(
            "grant_type=client_credentials&client_id=legacy-batch&client_secret=s3cr3t",
            source(1),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    let client = node
        .client_auth
        .validate_access_token(answer.body["access_token"].as_str().unwrap(), at(NOW))
        .unwrap();
    assert_eq!(client.identity.id, "legacy-batch");
}

#[tokio::test]
async fn a_wrong_secret_is_an_undescribed_invalid_client_with_a_basic_challenge() {
    let answer = Node::new()
        .post_basic("legacy-batch:guess", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers[WWW_AUTHENTICATE], r#"Basic realm="ostrel""#);
    assert_eq!(answer.headers[CACHE_CONTROL], "no-store");
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
}

#[tokio::test]
async fn an_unknown_client_is_an_invalid_client() {
    let answer = Node::new()
        .post_basic("nobody:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
}

#[tokio::test]
async fn a_disabled_client_is_an_invalid_client() {
    let answer = Node::new()
        .post_basic("retired-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
}

#[tokio::test]
async fn an_assertion_from_an_untrusted_issuer_is_an_invalid_client() {
    let answer = Node::new()
        .post_form(
            "grant_type=client_credentials\
             &client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer\
             &client_assertion=eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJodHRwczovL2V2aWwifQ.c2ln",
            source(1),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
}

fn assertion_form(assertion: &str) -> String {
    format!(
        "{CLIENT_CREDENTIALS}\
         &client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer\
         &client_assertion={assertion}"
    )
}

#[tokio::test]
async fn a_private_key_jwt_assertion_buys_an_access_token_of_its_client() {
    let node = Node::new();
    let form = assertion_form(&partner_assertion("jti-1", PARTNER_SEED));
    let answer = node.post_form(&form, source(1)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["token_type"], "Bearer");
    let client = node
        .client_auth
        .validate_access_token(answer.body["access_token"].as_str().unwrap(), at(NOW))
        .unwrap();
    assert_eq!(client.identity.id, PARTNER);
}

const SERVED_AT: &str = "https://ostrel.acme.com:8443/oauth2/token";

#[tokio::test]
async fn an_assertion_addressed_to_the_url_the_listener_serves_the_endpoint_at_is_served() {
    let node = Node::limited_by(TrustedProxies::default(), |routes| {
        routes.arriving_at(SERVED_AT)
    });
    let form = assertion_form(&partner_assertion_for(SERVED_AT, "jti-1", PARTNER_SEED));
    let answer = node.post_form(&form, source(1)).await;
    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn an_assertion_addressed_to_a_url_a_listener_never_told_of_is_an_invalid_client() {
    let node = Node::new();
    let form = assertion_form(&partner_assertion_for(SERVED_AT, "jti-1", PARTNER_SEED));
    let answer = node.post_form(&form, source(1)).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
}

#[tokio::test]
async fn a_replayed_private_key_jwt_assertion_is_an_undescribed_invalid_client() {
    let node = Node::new();
    let form = assertion_form(&partner_assertion("jti-1", PARTNER_SEED));
    assert_eq!(
        node.post_form(&form, source(1)).await.status,
        StatusCode::OK
    );
    let answer = node.post_form(&form, source(2)).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
    assert_eq!(node.refused(AuthFailureReason::Invalid), 1);
}

#[tokio::test]
async fn an_assertion_refused_for_a_full_cache_is_counted_once_under_its_own_reason() {
    let node = Node::replaying(2);
    for (jti, from) in [("jti-1", 1), ("jti-2", 2)] {
        let form = assertion_form(&partner_assertion(jti, PARTNER_SEED));
        let answer = node.post_form(&form, source(from)).await;
        assert_eq!(answer.status, StatusCode::OK, "{jti}");
    }
    assert_eq!(node.refused(AuthFailureReason::AssertionCacheFull), 0);

    let form = assertion_form(&partner_assertion("jti-3", PARTNER_SEED));
    let answer = node.post_form(&form, source(3)).await;

    assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(answer.body, json!({"error": "temporarily_unavailable"}));
    assert_eq!(node.refused(AuthFailureReason::AssertionCacheFull), 1);
    assert_eq!(node.refused(AuthFailureReason::Invalid), 0);
}

#[tokio::test]
async fn a_private_key_jwt_assertion_signed_by_another_key_is_an_invalid_client() {
    let node = Node::new();
    let form = assertion_form(&partner_assertion("jti-1", PARTNER_SEED + 1));
    let answer = node.post_form(&form, source(1)).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body, json!({"error": "invalid_client"}));
    assert_eq!(node.refused(AuthFailureReason::Invalid), 1);
}

#[tokio::test]
async fn another_grant_type_is_unsupported() {
    let answer = Node::new()
        .post_basic("legacy-batch:s3cr3t", "grant_type=password", source(1))
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE), None);
    assert_eq!(
        answer.body,
        json!({
            "error": "unsupported_grant_type",
            "error_description": "grant type `password` is not supported; only client_credentials is",
        })
    );
}

#[tokio::test]
async fn a_scope_is_an_invalid_scope() {
    let answer = Node::new()
        .post_basic(
            "legacy-batch:s3cr3t",
            "grant_type=client_credentials&scope=admin",
            source(1),
        )
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({"error": "invalid_scope", "error_description": "no scopes are defined"})
    );
}

#[tokio::test]
async fn a_missing_grant_type_is_an_invalid_request() {
    let answer = Node::new()
        .post_basic("legacy-batch:s3cr3t", "", source(1))
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({"error": "invalid_request", "error_description": "grant_type is missing"})
    );
}

#[tokio::test]
async fn a_request_without_client_authentication_is_an_invalid_client() {
    let answer = Node::new()
        .post_form(
            "grant_type=client_credentials&client_id=legacy-batch",
            source(1),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_client",
            "error_description": "the request does not authenticate a client",
        })
    );
}

#[tokio::test]
async fn a_json_body_is_an_invalid_request() {
    let request = Request::post("/oauth2/token")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"grant_type":"client_credentials"}"#))
        .unwrap();
    let answer = Node::new().send(request, source(1)).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_request",
            "error_description": "the request body must be application/x-www-form-urlencoded",
        })
    );
}

#[tokio::test]
async fn a_repeated_parameter_is_an_invalid_request() {
    let answer = Node::new()
        .post_form(
            "grant_type=client_credentials&grant_type=client_credentials",
            source(1),
        )
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_request",
            "error_description": "parameter `grant_type` is repeated",
        })
    );
}

#[tokio::test]
async fn a_bearer_authorization_is_an_invalid_client() {
    let request = token_post()
        .header(AUTHORIZATION, "Bearer abc")
        .body(Body::from(CLIENT_CREDENTIALS))
        .unwrap();
    let answer = Node::new().send(request, source(1)).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers[WWW_AUTHENTICATE], r#"Basic realm="ostrel""#);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_client",
            "error_description": "the Authorization header must use the Basic scheme",
        })
    );
}

#[tokio::test]
async fn a_body_over_the_limit_is_an_invalid_request() {
    let form = format!(
        "grant_type=client_credentials&pad={}",
        "x".repeat(64 * 1024)
    );
    let answer = Node::new().post_form(&form, source(1)).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_request",
            "error_description": "the request body could not be read within 65536 bytes",
        })
    );
}

const BODY_BOUND: Duration = Duration::from_secs(7);

fn reading_bodies_on(gate: &Gate) -> Node {
    let wait = gate.wait();
    Node::limited_by(TrustedProxies::default(), move |routes| {
        routes.reading_bodies_within(BODY_BOUND, wait)
    })
}

#[tokio::test]
async fn a_token_request_body_that_stalls_is_cut_as_an_invalid_request_and_frees_its_place() {
    let gate = Gate::default();
    let node = Arc::new(reading_bodies_on(&gate));
    let request = stalled_after(
        "/oauth2/token",
        &[("content-type", FORM)],
        vec![b"grant_type=client_cred"],
    );
    let sent = {
        let node = Arc::clone(&node);
        tokio::spawn(async move { node.send(request, source(1)).await })
    };

    gate.asked(1).await;
    assert_eq!(gate.durations(), vec![BODY_BOUND]);
    gate.end(0);
    let answer = tokio::time::timeout(Duration::from_secs(30), sent)
        .await
        .expect("the stalled request is answered once its time ran out")
        .unwrap();

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.body,
        json!({
            "error": "invalid_request",
            "error_description": "the request body did not arrive within the body read timeout of the listener",
        })
    );
    let served = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(served.status, StatusCode::OK);
}

#[tokio::test]
async fn a_token_request_body_that_arrives_whole_is_read_under_a_bound_that_is_not_spent() {
    let gate = Gate::default();
    let node = reading_bodies_on(&gate);

    let answer = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(gate.durations(), vec![BODY_BOUND]);
    gate.dropped(1).await;
}

#[tokio::test]
async fn a_body_at_the_limit_is_read() {
    let prefix = "grant_type=password&pad=";
    let form = format!("{prefix}{}", "x".repeat(64 * 1024 - prefix.len()));
    let answer = Node::new()
        .post_basic("legacy-batch:s3cr3t", &form, source(1))
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["error"], "unsupported_grant_type");
}

#[tokio::test]
async fn the_token_endpoint_answers_post_only() {
    let answer = Node::new().get("/oauth2/token", source(1)).await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn both_well_known_paths_serve_the_same_authorization_server_metadata() {
    let node = Node::new();
    let expected = json!({
        "issuer": "https://ostrel.internal.acme.com",
        "token_endpoint": "https://ostrel.internal.acme.com/oauth2/token",
        "jwks_uri": "https://ostrel.internal.acme.com/.well-known/jwks.json",
        "response_types_supported": [],
        "grant_types_supported": ["client_credentials"],
        "token_endpoint_auth_methods_supported": [
            "client_secret_basic",
            "client_secret_post",
            "private_key_jwt"
        ],
        "token_endpoint_auth_signing_alg_values_supported": ["RS256", "PS256", "ES256", "EdDSA"],
    });
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    ] {
        let answer = node.get(path, source(1)).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}");
        assert_eq!(answer.headers[CONTENT_TYPE], "application/json", "{path}");
        assert_eq!(answer.body, expected, "{path}");
    }
}

#[tokio::test]
async fn the_jwks_publishes_the_public_signing_keys_only() {
    let answer = Node::new().get("/.well-known/jwks.json", source(1)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.headers[CONTENT_TYPE], "application/json");
    assert_eq!(answer.body, expected_jwks());
}

#[tokio::test]
async fn the_well_known_documents_answer_get_only() {
    let node = Node::new();
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
        "/.well-known/jwks.json",
    ] {
        let request = Request::builder()
            .method(Method::POST)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        let answer = node.send(request, source(1)).await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
    }
}

#[tokio::test]
async fn a_source_over_its_limit_is_refused_until_it_may_retry() {
    let node = Node::new();
    for attempt in 0..40 {
        let answer = node.post_form("", source(1)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "attempt {attempt}");
    }
    let refused = node.post_form("", source(1)).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.headers[RETRY_AFTER], "1");
    assert_eq!(refused.headers[CACHE_CONTROL], "no-store");
    assert_eq!(refused.body, json!({"error": "temporarily_unavailable"}));
    node.advance(Duration::from_millis(50));
    assert_eq!(
        node.post_form("", source(1)).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_source_is_limited_before_its_request_is_read() {
    let node = Node::new();
    for _ in 0..40 {
        node.post_form("", source(1)).await;
    }
    let request = Request::post("/oauth2/token")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        node.send(request, source(1)).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn other_sources_are_not_limited_by_a_busy_one() {
    let node = Node::new();
    for _ in 0..40 {
        node.post_form("", source(1)).await;
    }
    assert_eq!(
        node.post_form("", source(2)).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_client_that_authenticated_over_its_limit_is_refused_from_any_source() {
    let node = Node::new();
    for last in 1..=40 {
        let answer = node
            .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(last))
            .await;
        assert_eq!(answer.status, StatusCode::OK, "source {last}");
    }
    let refused = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(41))
        .await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.headers[RETRY_AFTER], "1");
    assert_eq!(refused.body, json!({"error": "temporarily_unavailable"}));
}

#[tokio::test]
async fn the_well_known_documents_are_not_rate_limited() {
    let node = Node::new();
    for _ in 0..41 {
        node.post_form("", source(1)).await;
    }
    assert_eq!(
        node.get("/.well-known/jwks.json", source(1)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        node.get("/.well-known/openid-configuration", source(1))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_request_without_the_peer_address_is_refused_as_a_server_error() {
    let node = Node::new();
    let request = token_post().body(Body::from(CLIENT_CREDENTIALS)).unwrap();
    let response = node.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

fn behind_loopback() -> Node {
    Node::trusting(TrustedProxies::new(vec!["127.0.0.0/8".parse().unwrap()]))
}

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn forwarded(forwarded_for: &str) -> Request<Body> {
    token_post()
        .header("x-forwarded-for", forwarded_for)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn a_spoofed_forwarded_address_from_an_untrusted_peer_is_ignored() {
    let node = behind_loopback();
    for hop in 0..40 {
        let answer = node
            .send(forwarded(&format!("203.0.113.{hop}")), source(1))
            .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "hop {hop}");
    }
    let refused = node.send(forwarded("203.0.113.200"), source(1)).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_trusted_peer_has_each_forwarded_client_limited_separately() {
    let node = behind_loopback();
    for attempt in 0..40 {
        let answer = node.send(forwarded("10.0.0.7"), LOOPBACK).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "attempt {attempt}");
    }
    assert_eq!(
        node.send(forwarded("10.0.0.7"), LOOPBACK).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        node.send(forwarded("10.0.0.8"), LOOPBACK).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        node.post_form("", LOOPBACK).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn hops_left_of_the_right_most_untrusted_one_cannot_dodge_the_limit() {
    let node = behind_loopback();
    for hop in 0..40 {
        let chain = format!("198.51.100.{hop}, 10.0.0.7");
        assert_eq!(
            node.send(forwarded(&chain), LOOPBACK).await.status,
            StatusCode::BAD_REQUEST,
            "hop {hop}"
        );
    }
    assert_eq!(
        node.send(forwarded("198.51.100.250, 10.0.0.7"), LOOPBACK)
            .await
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_malformed_forwarded_header_from_a_trusted_peer_counts_against_the_peer() {
    let node = behind_loopback();
    for attempt in 0..40 {
        let answer = node.send(forwarded("unknown"), LOOPBACK).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "attempt {attempt}");
    }
    assert_eq!(
        node.post_form("", LOOPBACK).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        node.send(forwarded("10.0.0.7"), LOOPBACK).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn the_limits_refill_on_the_clock_they_are_given_when_the_wall_clock_steps_back() {
    let limiter_clock = Arc::new(Mutex::new(at(NOW)));
    let reading = Arc::clone(&limiter_clock);
    let node = Node::limited_by(TrustedProxies::default(), |routes| {
        routes.limited_at(Arc::new(move || *reading.lock().unwrap()))
    });
    for attempt in 0..40 {
        let answer = node.post_form("", source(1)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "attempt {attempt}");
    }
    assert_eq!(
        node.post_form("", source(1)).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );

    *node.clock.lock().unwrap() = at(NOW - 3600);
    *limiter_clock.lock().unwrap() += Duration::from_millis(50);

    assert_eq!(
        node.post_form("", source(1)).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_refused_client_is_counted_as_invalid_once_and_a_served_one_counts_nothing() {
    let node = Node::new();

    let served = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(served.status, StatusCode::OK);
    for reason in AuthFailureReason::ALL {
        assert_eq!(node.refused(reason), 0, "{reason:?}");
    }

    node.post_basic("legacy-batch:guess", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(node.refused(AuthFailureReason::Invalid), 1);
    node.post_basic("nobody:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    node.post_basic("retired-batch:s3cr3t", CLIENT_CREDENTIALS, source(1))
        .await;
    assert_eq!(node.refused(AuthFailureReason::Invalid), 3);
    assert_eq!(node.refused(AuthFailureReason::Missing), 0);
}

#[tokio::test]
async fn a_request_that_authenticates_no_client_is_counted_as_missing() {
    let node = Node::new();

    node.post_form(
        "grant_type=client_credentials&client_id=legacy-batch",
        source(1),
    )
    .await;

    assert_eq!(node.refused(AuthFailureReason::Missing), 1);
    assert_eq!(node.refused(AuthFailureReason::Invalid), 0);
}

#[tokio::test]
async fn a_request_refused_for_no_credential_counts_no_failure() {
    let node = Node::new();

    let unsupported = node
        .post_basic("legacy-batch:s3cr3t", "grant_type=password", source(1))
        .await;
    let missing_grant = node.post_form("client_id=legacy-batch", source(2)).await;
    let json = node
        .send(
            Request::post("/oauth2/token")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
            source(3),
        )
        .await;

    assert_eq!(unsupported.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_grant.status, StatusCode::BAD_REQUEST);
    assert_eq!(json.status, StatusCode::BAD_REQUEST);
    for reason in AuthFailureReason::ALL {
        assert_eq!(node.refused(reason), 0, "{reason:?}");
    }
}

fn told_to(seen: &Arc<Mutex<Vec<String>>>) -> TokenEndpointLimits {
    let told = Arc::clone(seen);
    TokenEndpointLimits::default().observed_by(Arc::new(move |throttled| {
        told.lock().unwrap().push(format!("{throttled:?}"));
    }))
}

#[tokio::test]
async fn a_token_request_over_the_limit_of_its_source_is_told_to_the_observer_once() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let node = Node::observing(told_to(&seen));
    for attempt in 0..40 {
        let answer = node.post_form("", source(1)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "attempt {attempt}");
    }
    assert!(seen.lock().unwrap().is_empty());

    let refused = node.post_form("", source(1)).await;

    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(*seen.lock().unwrap(), ["Source"]);
}

#[tokio::test]
async fn a_token_request_over_the_limit_of_its_client_is_told_to_the_observer_once() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let node = Node::observing(told_to(&seen));
    for from in 1..=40 {
        let answer = node
            .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(from))
            .await;
        assert_eq!(answer.status, StatusCode::OK, "request {from}");
    }
    assert!(seen.lock().unwrap().is_empty());

    let refused = node
        .post_basic("legacy-batch:s3cr3t", CLIENT_CREDENTIALS, source(41))
        .await;

    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(*seen.lock().unwrap(), [r#"Client("legacy-batch")"#]);
}
