use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_auth::client::{
    ClientAssertion, JwksCacheError, JwksFetchError, OAuthError, PrivateKeyJwtError,
    TokenEndpointError, TokenRequest,
};
use ostrel_config::ClusterConfig;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::*;
use crate::cli::KeyKind;
use crate::config_check::{CheckedConfig, Secrets};
use crate::keygen::keys_document;

const TOKEN_ENDPOINT: &str = "https://ostrel.test/oauth2/token";
const JWT_BEARER: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

fn signing_key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).expect("a seed of 32 bytes is a key")
}

fn encoded(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

fn assertion_of(client: &str, jti: &str, now: SystemTime) -> ClientAssertion {
    let seconds = now
        .duration_since(UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs();
    let header = encoded(&json!({"alg": "EdDSA", "kid": "pk-1"}));
    let claims = encoded(&json!({
        "iss": client, "sub": client, "aud": TOKEN_ENDPOINT, "exp": seconds + 60, "jti": jti,
    }));
    let input = format!("{header}.{claims}");
    let signature = URL_SAFE_NO_PAD.encode(signing_key().sign(input.as_bytes()).as_ref());
    ClientAssertion::new(format!("{input}.{signature}"))
}

fn request_with(assertion: ClientAssertion) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_assertion_type: Some(JWT_BEARER.to_owned()),
        client_assertion: Some(assertion),
        ..TokenRequest::default()
    }
}

fn config_with(method: &str) -> String {
    format!(
        "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
    require_client_auth: false
auth:
  client:
    issuer: https://ostrel.test
    signing_keys_env: OSTREL_SIGNING_KEYS
    clients:
      - id: partner
        methods:
          private_key_jwt: {method}
"
    )
}

fn inline_keys() -> String {
    let jwk = json!({
        "kty": "OKP", "crv": "Ed25519", "kid": "pk-1",
        "x": URL_SAFE_NO_PAD.encode(signing_key().public_key().as_ref()),
    });
    format!("{{ jwks: {} }}", json!({"keys": [jwk]}))
}

fn authentication_for(method: &str) -> ClientAuthentication {
    let keys = keys_document(KeyKind::Signing, None).expect("a signing key is generated");
    let secrets = SecretSource {
        env_var: &|name| (name == "OSTREL_SIGNING_KEYS").then(|| keys.clone().into()),
        read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    let config = ClusterConfig::from_yaml(&config_with(method)).expect("the fixture parses");
    let checked =
        CheckedConfig::of(config.clone(), Secrets::Skip, &secrets).expect("the fixture checks");
    client_auth(&config, &secrets, checked.federation)
        .expect("the client auth builds")
        .expect("the config has an auth.client section")
}

#[tokio::test]
async fn a_node_issues_a_token_to_a_private_key_jwt_client_that_presents_its_assertion() {
    let node = authentication_for(&inline_keys());
    let now = SystemTime::now();

    let issued = node
        .auth
        .issue_token(
            &request_with(assertion_of("partner", "jti-1", now)),
            &node.limits,
            now,
        )
        .await
        .expect("the assertion of a registered Client is accepted");

    let client = node
        .auth
        .validate_access_token(issued.token.expose(), now)
        .expect("the token it issued validates");
    assert_eq!(client.identity.id, "partner");
}

#[tokio::test]
async fn a_node_refuses_an_assertion_it_has_seen_before() {
    let node = authentication_for(&inline_keys());
    let now = SystemTime::now();
    let request = request_with(assertion_of("partner", "jti-1", now));
    node.auth
        .issue_token(&request, &node.limits, now)
        .await
        .expect("the first presentation is accepted");

    let replayed = node
        .auth
        .issue_token(&request, &node.limits, now + Duration::from_secs(1))
        .await
        .expect_err("the second presentation is refused");

    assert_eq!(
        replayed,
        TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::Replayed)
    );
    assert_eq!(replayed.oauth_error(), OAuthError::InvalidClient);
}

/// A TLS endpoint that is nothing of the kind: it accepts a connection and closes it, so that the fetch fails
/// the same way every time.
async fn endpoint_that_hangs_up() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let address = listener.local_addr().expect("a bound address");
    let serving = tokio::spawn(async move {
        while let Ok((connection, _peer)) = listener.accept().await {
            drop(connection);
        }
    });
    (address, serving)
}

#[tokio::test]
async fn a_node_fetches_the_keys_of_a_jwks_uri_client_from_that_uri() {
    let (address, serving) = endpoint_that_hangs_up().await;
    let uri = format!("https://{address}/jwks.json");
    let node = authentication_for(&format!("{{ jwks_uri: \"{uri}\" }}"));
    let now = SystemTime::now();

    let refused = node
        .auth
        .issue_token(
            &request_with(assertion_of("partner", "jti-1", now)),
            &node.limits,
            now,
        )
        .await
        .expect_err("keys that cannot be fetched verify nothing");

    serving.abort();
    assert!(
        matches!(
            refused,
            TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::Keys(JwksCacheError::Fetch(
                JwksFetchError::Request { .. } | JwksFetchError::Unreachable { .. }
            )))
        ),
        "{refused:?}"
    );
    assert_eq!(refused.oauth_error(), OAuthError::InvalidClient);
}

#[test]
fn the_key_sets_of_the_jwks_uri_clients_are_warmed_by_the_client_id() {
    let node = authentication_for("{ jwks_uri: \"https://partner.example.com/jwks.json\" }");

    let names: Vec<String> = node
        .warmup_targets()
        .into_iter()
        .map(|(name, _keys)| name)
        .collect();

    assert_eq!(names, ["partner".to_owned()]);
}

#[test]
fn an_inline_key_client_has_nothing_to_warm() {
    assert!(
        authentication_for(&inline_keys())
            .warmup_targets()
            .is_empty()
    );
}
