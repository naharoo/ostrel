use std::time::Duration;

use ostrel_config::{CelExpression, FederationEntry};
use serde_json::{Value, json};

use super::*;
use crate::cel::{CelCompiler, CelLimits, CompileError, EvaluationError, ResultType};
use crate::client::{ClientAuthMethod, ClientLookupError, JwksCacheError, JwksRefreshPolicy};
use crate::jwt::{AlgorithmError, ClaimError, JwsError, JwsMalformation, SignatureError};
use crate::test_support::{
    FakeFetcher, K8S_ISSUER, TestKey, at, client, federated_client, hmac_token,
    k8s_federation_entry, registry, unsigned_token,
};

const NOW: u64 = 1_800_000_000;
const WORKER: &str = "system:serviceaccount:payments:billing-worker";

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
}

fn policy() -> JwksRefreshPolicy {
    JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap()
}

fn cluster_keys() -> FakeFetcher {
    FakeFetcher::answering(vec![Ok(TestKey::rsa().key_set("k8s-1"))])
}

fn federation_of(entry: FederationEntry) -> Federation {
    Federation::new(
        vec![(entry, cluster_keys().fetch_key_set())],
        &compiler(),
        policy(),
    )
    .unwrap()
}

fn federation() -> Federation {
    federation_of(k8s_federation_entry())
}

fn claims() -> Value {
    json!({"iss": K8S_ISSUER, "sub": WORKER, "aud": ["ostrel"], "iat": NOW, "nbf": NOW, "exp": NOW + 3600})
}

fn assertion(claims: &Value) -> ClientAssertion {
    ClientAssertion::new(TestKey::rsa().sign(&json!({"alg": "RS256", "kid": "k8s-1"}), claims))
}

fn with(member: &str, value: Value) -> Value {
    let mut claims = claims();
    claims[member] = value;
    claims
}

fn workers() -> ClientRegistry {
    registry(vec![federated_client(WORKER, "k8s")])
}

async fn authenticate(
    federation: &Federation,
    assertion: &ClientAssertion,
    requested_client_id: Option<&str>,
) -> Result<String, FederationError> {
    let registry = workers();
    federation
        .authenticate(assertion, requested_client_id, &registry, at(NOW))
        .await
        .map(|client| client.id().to_owned())
}

#[tokio::test]
async fn authenticate_maps_a_valid_assertion_to_its_registered_client() {
    assert_eq!(
        authenticate(&federation(), &assertion(&claims()), None).await,
        Ok(WORKER.to_owned())
    );
}

#[tokio::test]
async fn authenticate_accepts_a_client_id_parameter_equal_to_the_mapped_client() {
    assert_eq!(
        authenticate(&federation(), &assertion(&claims()), Some(WORKER)).await,
        Ok(WORKER.to_owned())
    );
}

#[tokio::test]
async fn authenticate_rejects_a_client_id_parameter_other_than_the_mapped_client() {
    assert_eq!(
        authenticate(&federation(), &assertion(&claims()), Some("legacy-batch")).await,
        Err(FederationError::ClientIdMismatch {
            requested: "legacy-batch".to_owned(),
            mapped: WORKER.to_owned()
        })
    );
}

#[tokio::test]
async fn authenticate_rejects_an_assertion_whose_condition_is_false() {
    assert_eq!(
        authenticate(
            &federation(),
            &assertion(&with("sub", json!("alice"))),
            None
        )
        .await,
        Err(FederationError::ConditionNotMet {
            entry: "k8s".to_owned()
        })
    );
}

#[tokio::test]
async fn authenticate_refuses_an_assertion_whose_condition_fails_to_evaluate() {
    let mut claims = claims();
    claims.as_object_mut().unwrap().remove("sub");
    assert_eq!(
        authenticate(&federation(), &assertion(&claims), None).await,
        Err(FederationError::ConditionFailed {
            entry: "k8s".to_owned(),
            source: EvaluationError::MissingValue {
                message: "No such key: sub".to_owned()
            }
        })
    );
}

#[tokio::test]
async fn authenticate_refuses_an_assertion_whose_client_id_fails_to_evaluate() {
    let mut entry = k8s_federation_entry();
    entry.condition = None;
    entry.client_id = CelExpression::new("claims.sub + claims.namespace");
    assert_eq!(
        authenticate(&federation_of(entry), &assertion(&claims()), None).await,
        Err(FederationError::ClientIdFailed {
            entry: "k8s".to_owned(),
            source: EvaluationError::MissingValue {
                message: "No such key: namespace".to_owned()
            }
        })
    );
}

#[tokio::test]
async fn authenticate_without_a_condition_maps_every_verified_assertion() {
    let mut entry = k8s_federation_entry();
    entry.condition = None;
    let registry = registry(vec![federated_client("alice", "k8s")]);
    let result = federation_of(entry)
        .authenticate(
            &assertion(&with("sub", json!("alice"))),
            None,
            &registry,
            at(NOW),
        )
        .await
        .map(|client| client.id().to_owned());
    assert_eq!(result, Ok("alice".to_owned()));
}

#[tokio::test]
async fn authenticate_rejects_a_mapped_client_id_that_is_not_registered() {
    let registry = registry(Vec::new());
    assert_eq!(
        federation()
            .authenticate(&assertion(&claims()), None, &registry, at(NOW))
            .await
            .unwrap_err(),
        FederationError::Client(ClientLookupError::UnknownClient {
            client_id: WORKER.to_owned()
        })
    );
}

#[tokio::test]
async fn authenticate_rejects_a_disabled_client() {
    let mut entry = federated_client(WORKER, "k8s");
    entry.enabled = false;
    let registry = registry(vec![entry]);
    assert_eq!(
        federation()
            .authenticate(&assertion(&claims()), None, &registry, at(NOW))
            .await
            .unwrap_err(),
        FederationError::Client(ClientLookupError::ClientDisabled {
            client_id: WORKER.to_owned()
        })
    );
}

#[tokio::test]
async fn authenticate_rejects_a_client_that_does_not_list_the_entry() {
    let registry = registry(vec![client(WORKER)]);
    assert_eq!(
        federation()
            .authenticate(&assertion(&claims()), None, &registry, at(NOW))
            .await
            .unwrap_err(),
        FederationError::Client(ClientLookupError::MethodNotAllowed {
            client_id: WORKER.to_owned(),
            method: ClientAuthMethod::Federation {
                entry: "k8s".to_owned()
            }
        })
    );
}

#[tokio::test]
async fn authenticate_rejects_an_issuer_without_a_federation_entry() {
    assert_eq!(
        authenticate(
            &federation(),
            &assertion(&with(
                "iss",
                json!("https://token.actions.githubusercontent.com")
            )),
            None
        )
        .await,
        Err(FederationError::UnknownIssuer {
            issuer: "https://token.actions.githubusercontent.com".to_owned()
        })
    );
}

#[tokio::test]
async fn authenticate_rejects_an_assertion_without_an_issuer() {
    let mut claims = claims();
    claims.as_object_mut().unwrap().remove("iss");
    assert_eq!(
        authenticate(&federation(), &assertion(&claims), None).await,
        Err(FederationError::MissingIssuer)
    );
}

#[tokio::test]
async fn authenticate_rejects_an_assertion_for_another_audience() {
    assert_eq!(
        authenticate(
            &federation(),
            &assertion(&with("aud", json!(["vault"]))),
            None
        )
        .await,
        Err(FederationError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn authenticate_rejects_an_expired_assertion_using_the_entry_clock_skew() {
    let mut entry = k8s_federation_entry();
    entry.clock_skew = ostrel_config::ConfigDuration::from_secs(5);
    let federation = federation_of(entry);
    assert_eq!(
        authenticate(&federation, &assertion(&with("exp", json!(NOW - 5))), None).await,
        Err(FederationError::Claims(ClaimError::Expired))
    );
    assert_eq!(
        authenticate(&federation, &assertion(&with("exp", json!(NOW - 4))), None).await,
        Ok(WORKER.to_owned())
    );
}

#[tokio::test]
async fn authenticate_rejects_an_unsigned_assertion_without_fetching_keys() {
    let fetcher = cluster_keys();
    let federation = Federation::new(
        vec![(k8s_federation_entry(), fetcher.fetch_key_set())],
        &compiler(),
        policy(),
    )
    .unwrap();
    let token = unsigned_token(&json!({"alg": "none", "kid": "k8s-1"}), &claims());
    assert_eq!(
        authenticate(&federation, &ClientAssertion::new(token), None).await,
        Err(FederationError::Jws(JwsError::Algorithm(
            AlgorithmError::None
        )))
    );
    assert_eq!(fetcher.fetches(), 0);
}

#[tokio::test]
async fn authenticate_rejects_an_hmac_assertion_keyed_with_the_public_key() {
    let public_key = crate::test_support::unb64(crate::test_support::RSA_MODULUS);
    let token = hmac_token(
        &json!({"alg": "HS256", "kid": "k8s-1"}),
        &claims(),
        &public_key,
    );
    assert_eq!(
        authenticate(&federation(), &ClientAssertion::new(token), None).await,
        Err(FederationError::Jws(JwsError::Algorithm(
            AlgorithmError::Hmac {
                name: "HS256".to_owned()
            }
        )))
    );
}

#[tokio::test]
async fn authenticate_rejects_an_assertion_whose_signature_does_not_match_its_claims() {
    let header = json!({"alg": "RS256", "kid": "k8s-1"});
    let genuine = TestKey::rsa().sign(&header, &with("sub", json!("system:serviceaccount:x:y")));
    let forged = TestKey::rsa().sign(&header, &claims());
    let (forged_input, _) = forged.rsplit_once('.').unwrap();
    let (_, genuine_signature) = genuine.rsplit_once('.').unwrap();
    let spliced = ClientAssertion::new(format!("{forged_input}.{genuine_signature}"));
    assert_eq!(
        authenticate(&federation(), &spliced, None).await,
        Err(FederationError::Jws(JwsError::Signature(
            SignatureError::Invalid
        )))
    );
}

#[tokio::test]
async fn authenticate_reports_an_unknown_kid_without_refetching_within_the_interval() {
    let fetcher = cluster_keys();
    let federation = Federation::new(
        vec![(k8s_federation_entry(), fetcher.fetch_key_set())],
        &compiler(),
        policy(),
    )
    .unwrap();
    authenticate(&federation, &assertion(&claims()), None)
        .await
        .unwrap();
    let rotated = ClientAssertion::new(
        TestKey::rsa().sign(&json!({"alg": "RS256", "kid": "k8s-2"}), &claims()),
    );
    assert_eq!(
        authenticate(&federation, &rotated, None).await,
        Err(FederationError::Keys(JwksCacheError::UnknownKey {
            kid: Some("k8s-2".to_owned())
        }))
    );
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn authenticate_rejects_garbage() {
    assert_eq!(
        authenticate(
            &federation(),
            &ClientAssertion::new("garbage".to_owned()),
            None
        )
        .await,
        Err(FederationError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[test]
fn new_rejects_two_entries_for_one_issuer() {
    let mut second = k8s_federation_entry();
    second.name = "k8s-again".to_owned();
    let error = Federation::new(
        vec![
            (k8s_federation_entry(), cluster_keys().fetch_key_set()),
            (second, cluster_keys().fetch_key_set()),
        ],
        &compiler(),
        policy(),
    )
    .unwrap_err();
    assert_eq!(
        error,
        FederationSetupError::DuplicateIssuer {
            issuer: K8S_ISSUER.to_owned()
        }
    );
}

#[test]
fn new_rejects_a_condition_that_does_not_compile_to_a_bool() {
    let mut entry = k8s_federation_entry();
    entry.condition = Some(CelExpression::new("'system:serviceaccount:'"));
    assert_eq!(
        Federation::new(
            vec![(entry, cluster_keys().fetch_key_set())],
            &compiler(),
            policy()
        )
        .unwrap_err(),
        FederationSetupError::InvalidCondition {
            entry: "k8s".to_owned(),
            source: CompileError::ResultTypeMismatch {
                expected: ResultType::Bool,
                found: "string".to_owned()
            }
        }
    );
}

#[test]
fn new_rejects_a_client_id_expression_that_references_an_unknown_variable() {
    let mut entry = k8s_federation_entry();
    entry.client_id = CelExpression::new("request.id");
    assert_eq!(
        Federation::new(
            vec![(entry, cluster_keys().fetch_key_set())],
            &compiler(),
            policy()
        )
        .unwrap_err(),
        FederationSetupError::InvalidClientIdExpression {
            entry: "k8s".to_owned(),
            source: CompileError::UnknownVariable {
                name: "request".to_owned()
            }
        }
    );
}

#[test]
fn client_assertion_debug_output_is_redacted() {
    let token = TestKey::rsa().sign(&json!({"alg": "RS256", "kid": "k8s-1"}), &claims());
    assert_eq!(
        format!("{:?}", ClientAssertion::new(token)),
        "ClientAssertion(<redacted>)"
    );
}

#[test]
fn debug_output_names_the_trusted_issuers_only() {
    assert_eq!(
        format!("{:?}", federation()),
        r#"Federation { entries: [TrustedIssuer { name: "k8s", issuer: "https://kubernetes.default.svc.cluster.local", .. }] }"#
    );
}
