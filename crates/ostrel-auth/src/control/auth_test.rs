use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, ControlRoles, SigningAlgorithm, TokenIssuer};
use serde_json::{Value, json};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits, CompileError};
use crate::client::JwksRefreshPolicy;
use crate::jwt::{JwsError, JwsMalformation};
use crate::test_support::{FakeFetcher, TestKey, at};
use crate::token_issuers::{BearerToken, IssuedTokenError, TokenIssuers};

const NOW: u64 = 1_800_000_000;
const CORP: &str = "https://login.acme.com";

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
}

fn issuers() -> TokenIssuers {
    let corp = TokenIssuer {
        name: "corp".to_owned(),
        issuer: CORP.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-control".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            ("subject", "claims.sub"),
            ("email", "claims.email"),
            ("groups", "claims.groups"),
        ]
        .into_iter()
        .map(|(name, expression)| (name.to_owned(), CelExpression::new(expression)))
        .collect::<BTreeMap<_, _>>(),
        required_attributes: Vec::new(),
    };
    let keys = FakeFetcher::answering(vec![Ok(TestKey::ed25519(7).key_set("corp-1"))]);
    TokenIssuers::new(
        vec![(corp, keys.fetch_key_set())],
        &compiler(),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap()
}

fn roles() -> ControlRoles {
    ControlRoles {
        viewer: Some(CelExpression::new("has(control.email)")),
        operator: Some(CelExpression::new("'ostrel-operators' in control.groups")),
        admin: Some(CelExpression::new("'ostrel-admins' in control.groups")),
    }
}

fn control_auth() -> ControlAuth {
    ControlAuth::new(issuers(), &roles(), &compiler()).unwrap()
}

fn token(claims: &Value) -> BearerToken {
    BearerToken::new(TestKey::ed25519(7).sign(&json!({"alg": "EdDSA", "kid": "corp-1"}), claims))
}

fn claims(extra: &Value) -> Value {
    let mut claims = json!({"iss": CORP, "aud": "ostrel-control", "exp": NOW + 600});
    for (name, value) in extra.as_object().unwrap() {
        claims[name] = value.clone();
    }
    claims
}

async fn authenticate(token: &BearerToken) -> Result<ControlPrincipal, ControlAuthError> {
    control_auth().authenticate(token, at(NOW)).await
}

#[tokio::test]
async fn a_valid_token_names_its_subject_attributes_and_highest_role() {
    let principal = authenticate(&token(&claims(&json!({
        "sub": "ann", "email": "ann@acme.com", "groups": ["ostrel-operators"]
    }))))
    .await;

    assert_eq!(
        principal,
        Ok(ControlPrincipal {
            subject: "ann".to_owned(),
            control: [
                ("email", AttributeValue::String("ann@acme.com".to_owned())),
                (
                    "groups",
                    AttributeValue::StringList(vec!["ostrel-operators".to_owned()])
                ),
                ("issuer", AttributeValue::String(CORP.to_owned())),
                ("issuer_name", AttributeValue::String("corp".to_owned())),
                ("subject", AttributeValue::String("ann".to_owned())),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect::<Attributes>(),
            role: ControlRole::Operator,
        })
    );
}

#[tokio::test]
async fn a_token_that_does_not_verify_is_a_token_error() {
    assert_eq!(
        authenticate(&BearerToken::new("garbage".to_owned())).await,
        Err(ControlAuthError::Token(IssuedTokenError::Jws(
            JwsError::Malformed(JwsMalformation::PartCount { found: 1 })
        )))
    );
}

#[tokio::test]
async fn a_token_without_a_subject_attribute_is_refused() {
    assert_eq!(
        authenticate(&token(&claims(&json!({"email": "ann@acme.com"})))).await,
        Err(ControlAuthError::MissingSubject)
    );
}

#[tokio::test]
async fn a_subject_attribute_that_is_not_a_string_is_refused() {
    assert_eq!(
        authenticate(&token(&claims(&json!({"sub": 42, "email": "x@acme.com"})))).await,
        Err(ControlAuthError::MissingSubject)
    );
}

#[tokio::test]
async fn a_principal_without_a_role_is_refused_with_its_subject() {
    assert_eq!(
        authenticate(&token(&claims(&json!({"sub": "sam", "groups": []})))).await,
        Err(ControlAuthError::NoRole {
            subject: "sam".to_owned(),
        })
    );
}

#[test]
fn a_role_that_does_not_compile_fails_the_setup() {
    let roles = ControlRoles {
        viewer: Some(CelExpression::new("nope")),
        ..roles()
    };

    assert_eq!(
        ControlAuth::new(issuers(), &roles, &compiler()).err(),
        Some(ControlRoleError {
            role: ControlRole::Viewer,
            source: CompileError::UnknownVariable {
                name: "nope".to_owned(),
            },
        })
    );
}

#[test]
fn control_auth_error_messages_say_why_the_request_is_refused() {
    assert_eq!(
        [
            ControlAuthError::Token(IssuedTokenError::MissingIssuer).to_string(),
            ControlAuthError::MissingSubject.to_string(),
            ControlAuthError::NoRole {
                subject: "sam".to_owned(),
            }
            .to_string(),
        ],
        [
            "the bearer token is not valid: the token has no `iss`",
            "the bearer token maps to no string `subject` attribute",
            "sam holds no control role",
        ]
    );
}

#[tokio::test]
async fn an_open_control_auth_makes_an_admin_of_any_bearer_token() {
    let open = ControlAuth::open_to_anyone();

    for bearer in ["garbage", "a.b.c", "anything at all"] {
        assert_eq!(
            open.authenticate(&BearerToken::new(bearer.to_owned()), at(NOW))
                .await,
            Ok(ControlPrincipal {
                subject: "dev".to_owned(),
                control: Attributes::default(),
                role: ControlRole::Admin,
            })
        );
    }
}

#[test]
fn only_an_open_control_auth_asks_no_token() {
    assert!(ControlAuth::open_to_anyone().asks_no_token());
    assert!(!control_auth().asks_no_token());
}
