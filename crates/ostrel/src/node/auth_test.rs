use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_auth::client::{
    ClientAssertion, JwksCacheError, JwksFetchError, OAuthError, PrivateKeyJwtError,
    TokenEndpointError, TokenRequest,
};
use ostrel_config::ClusterConfig;
use ostrel_sdk::token::{AskForToken, ClientTokens, EndpointAnswer, TokenForm, TokenSource};
use ostrel_sdk::{Credentials, PrivateKey, Time, TokenError};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::*;
use crate::cli::KeyKind;
use crate::config_check::{CheckedConfig, Secrets};
use crate::keygen::keys_document;

const TOKEN_ENDPOINT: &str = "https://ostrel.test/oauth2/token";
const JWT_BEARER: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// The one moment every test of this module reads from a clock: the assertions, the node and the sdk agree on it.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(500_000)
}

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
    accept_user_auth: false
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
    client_auth(
        &config,
        &secrets,
        checked.federation,
        Arc::new(|_throttled| {}),
    )
    .expect("the client auth builds")
    .expect("the config has an auth.client section")
}

/// The client auth of a node whose token limit is two requests in all, which tells `observer` of each it refuses.
fn authentication_observed_by(observer: ThrottleObserver) -> ClientAuthentication {
    let keys = keys_document(KeyKind::Signing, None).expect("a signing key is generated");
    let secrets = SecretSource {
        env_var: &|name| (name == "OSTREL_SIGNING_KEYS").then(|| keys.clone().into()),
        read_file: &|_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    let text = config_with(&inline_keys()).replace(
        "    issuer: https://ostrel.test\n",
        "    issuer: https://ostrel.test\n    token_rate_per_second: 1\n    token_burst: 2\n",
    );
    let config = ClusterConfig::from_yaml(&text).expect("the fixture parses");
    let checked =
        CheckedConfig::of(config.clone(), Secrets::Skip, &secrets).expect("the fixture checks");
    client_auth(&config, &secrets, checked.federation, observer)
        .expect("the client auth builds")
        .expect("the config has an auth.client section")
}

#[test]
fn the_limits_of_a_nodes_client_auth_tell_the_observer_each_request_they_refuse() {
    let told = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&told);
    let authentication = authentication_observed_by(Arc::new(move |throttled| {
        sink.lock().unwrap().push(format!("{throttled:?}"));
    }));
    let source: std::net::IpAddr = "192.0.2.7".parse().unwrap();

    let answers: Vec<bool> = (0..4)
        .map(|_| authentication.limits.admit_source(source, now()).is_ok())
        .collect();

    assert_eq!(answers, [true, true, false, false]);
    assert_eq!(*told.lock().unwrap(), ["Source", "Source"]);
}

#[tokio::test]
async fn a_node_issues_a_token_to_a_private_key_jwt_client_that_presents_its_assertion() {
    let node = authentication_for(&inline_keys());
    let now = now();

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
    let now = now();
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
    let now = now();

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

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
const RSA_N: &str = "qx1b-pdAig8QijjcDH8Z0n0CdWgcXcUbKn3T24o-hBxaF52I3o1JyXp40tTFiAfQ1fAXbhRo5IyuHTAMY2nuEJ1eeSau4cSzfxsT9hwfmlRwD4ikpcpfSEdP6_il0lRHy7_nZ2-5vLF2sTXxQJeoHESCv98uE9z5_0JrwRJux9uGC8m60KI498H2RjVMnGPQARv2RaSPHdK7K-e84OBdZMPQTcwcVMGczYugD0PFr4-Vo-VkEMkKKlqLRAHzHNQYzeEZUadtdDJi5YsW8XcRqeSTAlIQvz1EYUrwXvAUznOtWZN27SwYYBA0gq5srdz_OX90CSX5SyVGZkJRNVPfoQ";
const RSA_D: &str = "Ou5FD6QIp6NxjFDxw-IAGCRSdPHSlx67cOJd1MWjKyeChZCNIyxgpaFmvCFoGCWs8AkcYJ5p05B5pHa4RYKlaRZxg2Llpr5yHQvLz5426hU7dLYYEjsEnqVkqn17SlkZUtv4C4EIZCpwGK7ds-OnE3kq2H655UBc3uLWrms1OOHa3M7oX-7y8AvTU1n_sPVB34h9m6oFBE5PXWNp-GYzFRaLY8gBjow59sLIvAjgpQz5KL_KArAhBeGoXEZmPPVof_ro0g8iDX9miokFClRuAPsmouWg1qZMRFhQGW04Zvy3iPT2g6sJ_O9PTHmPsqKmJ7AjeV9xQuQ2BBUf6CiUyw";
const RSA_P: &str = "2c8MJB-9ZDp8It4BVWcG6GcHyvuCW3xahsC8G1pUUKf9ZbHKpyOPFBILbumStCqVtlXly2Tn_t_7suk3Ovb6CcfreeGTuWnLC0YppiSdhuuBrkq7nVz7pr99jFGbGcwdEb0Ub7LpBPcHkA2-_89aVzK8J-7l7SR1qynmcjDGQL8";
const RSA_Q: &str = "yR5RUETSQ-YlrvCSnbxWDNuavMwjC2yq78jU29gENasUaV6Q401ROGyBQhmq6cnT6cEIMNsstK5Zq5rIJnD_hccc9zLf8RPRehHXE2d8CdcVD8h3teiXnRGol3DoUuRh0cS-gWHLdueapf2MZl-e7eQKfCjTbsMuSfWqsbU_l58";
const RSA_DP: &str = "gxcOY5-GyZA5rnKXsuLzUWTRV-XQK2fIxFmz3XKcVH8HD_HV2oqYTqgdoX-LAEyxFrDUQXpV9xyvzJp411BWZRSiMRUHaAy4W-y6nHhlJxMPVes8yBVykIWn9pAXHYuv40E9z4yKmqZjMtxTHHucD-dFP3OVhwjumTn6rLeWWtk";
const RSA_DQ: &str = "qlUcBwCSmGEGT1h-xErrEi63qei2UYmyaCzOYndccVu4iNlHmssz27bB7oqwnxqJeLM8zawC---iEF2h4DTZpKKTXKVg1tuzEVCkuFFv0yGvO9PL12vrZGK9R62fhfzZAAFCW2_JE6Zp6uWHkHixsMbvPmKRV4DE5mzDKYjZF_8";
const RSA_QI: &str = "azO9nK7cF6mleKDOMaItigmJDwkCw6qUW0CG1hn8dcvnuYZIakJHm9FfGPyOolRt6NuVXvvjhWbNoJezk4IfYOL_1W7_gzUSW2PqUKfpoMnZlEzx9SQbyC_1du8N3yn7sk650dtL0MQbfgojGfAoABNOT96VBNQnmycXOpeRSOw";

/// A private JWK of each algorithm the sdk signs with, and the public half a Client registers for it.
fn keys_of_every_algorithm() -> [(&'static str, Value, Value); 3] {
    let ed25519_public = URL_SAFE_NO_PAD.encode(signing_key().public_key().as_ref());
    [
        (
            "EdDSA",
            json!({"kty": "OKP", "crv": "Ed25519", "kid": "pk-1", "x": ed25519_public,
                   "d": URL_SAFE_NO_PAD.encode([7u8; 32])}),
            json!({"kty": "OKP", "crv": "Ed25519", "kid": "pk-1", "x": ed25519_public}),
        ),
        (
            "ES256",
            json!({"kty": "EC", "crv": "P-256", "kid": "pk-1", "x": P256_X, "y": P256_Y, "d": P256_D}),
            json!({"kty": "EC", "crv": "P-256", "kid": "pk-1", "x": P256_X, "y": P256_Y}),
        ),
        (
            "RS256",
            json!({"kty": "RSA", "kid": "pk-1", "n": RSA_N, "e": "AQAB", "d": RSA_D, "p": RSA_P,
                   "q": RSA_Q, "dp": RSA_DP, "dq": RSA_DQ, "qi": RSA_QI}),
            json!({"kty": "RSA", "kid": "pk-1", "n": RSA_N, "e": "AQAB"}),
        ),
    ]
}

fn registering(public: &Value) -> Arc<ClientAuthentication> {
    Arc::new(authentication_for(&format!(
        "{{ jwks: {} }}",
        json!({"keys": [public]})
    )))
}

/// The token endpoint of a node, as the sdk reaches it: the grant it posts is the request the node's client auth
/// takes, and what the node issues or refuses is what the sdk reads back.
fn asking(node: &Arc<ClientAuthentication>) -> AskForToken {
    let node = Arc::clone(node);
    Arc::new(move |form: TokenForm| {
        let node = Arc::clone(&node);
        Box::pin(async move {
            let field = |name: &str| {
                form.fields()
                    .iter()
                    .find(|(field, _value)| *field == name)
                    .map(|(_field, value)| value.clone())
            };
            let request = TokenRequest {
                grant_type: field("grant_type"),
                client_id: field("client_id"),
                client_assertion_type: field("client_assertion_type"),
                client_assertion: field("client_assertion").map(ClientAssertion::new),
                ..TokenRequest::default()
            };
            Ok(
                match node.auth.issue_token(&request, &node.limits, now()).await {
                    Ok(issued) => EndpointAnswer {
                        status: 200,
                        body: json!({
                            "access_token": issued.token.expose(),
                            "expires_in": issued.expires_in.as_secs(),
                        })
                        .to_string()
                        .into_bytes(),
                    },
                    Err(refused) => EndpointAnswer {
                        status: 401,
                        body: json!({"error": refused.oauth_error().code()})
                            .to_string()
                            .into_bytes(),
                    },
                },
            )
        })
    })
}

fn sdk_tokens(key: &Value, node: &Arc<ClientAuthentication>) -> ClientTokens {
    let credentials = Credentials::PrivateKeyJwt {
        client_id: "partner".parse().expect("a client id"),
        key: PrivateKey::from_jwk(&key.to_string()).expect("the test's own key is usable"),
    };
    let source = TokenSource {
        read_file: Arc::new(|_path| {
            Box::pin(async { Err(std::io::Error::from(std::io::ErrorKind::NotFound)) })
        }),
        ask: asking(node),
    };
    ClientTokens::new(credentials, source, &Time::runtime().with_wall(now))
        .with_token_endpoint(TOKEN_ENDPOINT.parse().expect("an endpoint"))
}

#[tokio::test]
async fn the_sdk_obtains_a_token_from_a_node_with_a_key_of_each_algorithm() {
    for (algorithm, private, public) in keys_of_every_algorithm() {
        let node = registering(&public);

        let token = sdk_tokens(&private, &node)
            .token()
            .await
            .unwrap_or_else(|error| panic!("{algorithm}: {error}"));

        let client = node
            .auth
            .validate_access_token(token.expose(), now())
            .unwrap_or_else(|error| panic!("{algorithm}: {error}"));
        assert_eq!(client.identity.id, "partner", "{algorithm}");
    }
}

#[tokio::test]
async fn two_token_requests_of_the_sdk_are_two_assertions_the_node_accepts() {
    for (algorithm, private, public) in keys_of_every_algorithm() {
        let node = registering(&public);
        let tokens = sdk_tokens(&private, &node);

        tokens
            .token()
            .await
            .unwrap_or_else(|error| panic!("{algorithm}: {error}"));
        tokens.renew();
        let second = tokens.token().await;

        assert!(second.is_ok(), "{algorithm}: {second:?}");
    }
}

#[tokio::test]
async fn the_sdk_signing_with_a_key_the_node_does_not_know_is_refused_as_an_invalid_client() {
    let [(_, _, public), (_, stranger, _), _] = keys_of_every_algorithm();
    let node = registering(&public);

    let refused = sdk_tokens(&stranger, &node)
        .token()
        .await
        .expect_err("a signature by another key is refused");

    assert_eq!(
        refused,
        TokenError::Refused {
            detail: "invalid_client".to_owned()
        }
    );
}
