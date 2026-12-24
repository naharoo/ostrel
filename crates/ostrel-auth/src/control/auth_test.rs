use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, ControlRoles, SigningAlgorithm, TokenIssuer};
use serde_json::{Value, json};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits, CompileError};
use crate::client::JwksRefreshPolicy;
use crate::jwt::{ClaimError, JwsError, JwsMalformation};
use crate::test_support::{FakeFetcher, TestKey, at};
use crate::token_issuers::{BearerToken, IdToken, IssuedTokenError, TokenIssuers};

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
            role: Some(ControlRole::Operator),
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
async fn a_valid_token_that_matches_no_role_is_a_principal_with_no_role() {
    let principal = authenticate(&token(&claims(&json!({"sub": "sam", "groups": []})))).await;

    assert_eq!(
        principal.map(|principal| (principal.subject, principal.role)),
        Ok(("sam".to_owned(), None))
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
                role: Some(ControlRole::Admin),
            })
        );
    }
}

#[test]
fn only_an_open_control_auth_asks_no_token() {
    assert!(ControlAuth::open_to_anyone().asks_no_token());
    assert!(!control_auth().asks_no_token());
}

fn attributes_of(
    subject: Option<&str>,
    groups: Option<&[&str]>,
    email: Option<&str>,
) -> Attributes {
    let mut attributes = Attributes::default();
    if let Some(subject) = subject {
        attributes.insert(
            "subject".to_owned(),
            AttributeValue::String(subject.to_owned()),
        );
    }
    if let Some(groups) = groups {
        attributes.insert(
            "groups".to_owned(),
            AttributeValue::StringList(groups.iter().map(|group| (*group).to_owned()).collect()),
        );
    }
    if let Some(email) = email {
        attributes.insert("email".to_owned(), AttributeValue::String(email.to_owned()));
    }
    attributes
}

#[test]
fn a_session_of_stored_attributes_holds_the_role_the_rules_give_them_now() {
    let auth = control_auth();

    let principal = auth.principal_of(
        &attributes_of(Some("ann"), Some(&["ostrel-admins"]), Some("ann@acme.com")),
        at(NOW),
    );

    assert_eq!(
        principal.map(|principal| (principal.subject, principal.role)),
        Ok(("ann".to_owned(), Some(ControlRole::Admin)))
    );
    assert_eq!(
        auth.principal_of(
            &attributes_of(
                Some("olga"),
                Some(&["ostrel-operators"]),
                Some("o@acme.com")
            ),
            at(NOW)
        )
        .map(|principal| principal.role),
        Ok(Some(ControlRole::Operator))
    );
    assert_eq!(
        auth.principal_of(
            &attributes_of(Some("vic"), Some(&[]), Some("v@acme.com")),
            at(NOW)
        )
        .map(|principal| principal.role),
        Ok(Some(ControlRole::Viewer))
    );
}

#[test]
fn stored_attributes_that_give_no_role_are_refused_with_their_subject() {
    assert_eq!(
        control_auth().principal_of(&attributes_of(Some("sam"), Some(&[]), None), at(NOW)),
        Err(ControlAuthError::NoRole {
            subject: "sam".to_owned()
        })
    );
}

#[test]
fn stored_attributes_without_a_string_subject_are_refused() {
    assert_eq!(
        control_auth().principal_of(
            &attributes_of(None, Some(&["ostrel-admins"]), Some("a@b")),
            at(NOW)
        ),
        Err(ControlAuthError::MissingSubject)
    );
    let mut not_a_string = attributes_of(None, Some(&["ostrel-admins"]), Some("a@b"));
    not_a_string.insert("subject".to_owned(), AttributeValue::Int(4));
    assert_eq!(
        control_auth().principal_of(&not_a_string, at(NOW)),
        Err(ControlAuthError::MissingSubject)
    );
}

#[test]
fn an_open_control_auth_makes_the_dev_admin_of_any_stored_attributes() {
    assert_eq!(
        ControlAuth::open_to_anyone().principal_of(&Attributes::default(), at(NOW)),
        Ok(ControlPrincipal {
            subject: "dev".to_owned(),
            control: Attributes::default(),
            role: Some(ControlRole::Admin),
        })
    );
}

fn id_token(extra: &Value) -> BearerToken {
    let mut claims = json!({"iss": CORP, "aud": "ostrel-ui", "exp": NOW + 600, "iat": NOW});
    for (name, value) in extra.as_object().unwrap() {
        claims[name] = value.clone();
    }
    token(&claims)
}

async fn verify_id_token(token: &BearerToken) -> Result<IdToken, ControlAuthError> {
    control_auth()
        .verify_id_token("corp", token, "ostrel-ui", at(NOW))
        .await
}

#[tokio::test]
async fn an_id_token_for_the_client_gives_its_mapped_attributes_and_its_nonce() {
    let verified = verify_id_token(&id_token(&json!({
        "sub": "ann", "email": "ann@acme.com", "groups": ["ostrel-operators"], "nonce": "n-1"
    })))
    .await
    .unwrap();

    assert_eq!(verified.nonce, Some("n-1".to_owned()));
    assert_eq!(
        verified.attributes.get("subject"),
        Some(&AttributeValue::String("ann".to_owned()))
    );
    assert_eq!(
        verified.attributes.get("groups"),
        Some(&AttributeValue::StringList(vec![
            "ostrel-operators".to_owned()
        ]))
    );
    assert_eq!(
        verified.attributes.get("issuer_name"),
        Some(&AttributeValue::String("corp".to_owned()))
    );
}

#[tokio::test]
async fn an_id_token_without_a_nonce_gives_none() {
    let verified = verify_id_token(&id_token(&json!({"sub": "ann"})))
        .await
        .unwrap();

    assert_eq!(verified.nonce, None);
}

#[tokio::test]
async fn an_id_token_for_another_audience_is_refused() {
    assert_eq!(
        verify_id_token(&id_token(&json!({"sub": "ann", "aud": "ostrel-control"}))).await,
        Err(ControlAuthError::Token(IssuedTokenError::Claims(
            ClaimError::AudienceMismatch
        )))
    );
}

#[tokio::test]
async fn an_id_token_is_not_accepted_for_the_audiences_the_issuer_lists() {
    let listed = control_auth()
        .verify_id_token(
            "corp",
            &id_token(&json!({"sub": "ann", "aud": "ostrel-control"})),
            "ostrel-ui",
            at(NOW),
        )
        .await;

    assert!(listed.is_err());
}

#[tokio::test]
async fn an_expired_id_token_is_refused_at_its_expiry_plus_the_skew_and_not_a_second_before() {
    let expiring = id_token(&json!({"sub": "ann", "exp": NOW}));
    let auth = control_auth();

    assert!(
        auth.verify_id_token("corp", &expiring, "ostrel-ui", at(NOW + 29))
            .await
            .is_ok()
    );
    assert_eq!(
        auth.verify_id_token("corp", &expiring, "ostrel-ui", at(NOW + 30))
            .await,
        Err(ControlAuthError::Token(IssuedTokenError::Claims(
            ClaimError::Expired
        )))
    );
}

#[tokio::test]
async fn an_id_token_of_another_issuer_than_the_named_one_is_refused() {
    assert_eq!(
        verify_id_token(&id_token(
            &json!({"sub": "ann", "iss": "https://login.other.example"})
        ))
        .await,
        Err(ControlAuthError::Token(IssuedTokenError::Claims(
            ClaimError::IssuerMismatch {
                found: "https://login.other.example".to_owned()
            }
        )))
    );
}

#[tokio::test]
async fn an_issuer_name_the_config_does_not_have_verifies_nothing() {
    assert_eq!(
        control_auth()
            .verify_id_token(
                "nobody",
                &id_token(&json!({"sub": "ann"})),
                "ostrel-ui",
                at(NOW)
            )
            .await,
        Err(ControlAuthError::Token(IssuedTokenError::UnknownIssuer {
            issuer: "nobody".to_owned()
        }))
    );
}

#[tokio::test]
async fn an_id_token_signed_by_another_key_is_refused() {
    let forged = BearerToken::new(TestKey::ed25519(9).sign(
        &json!({"alg": "EdDSA", "kid": "corp-1"}),
        &json!({"iss": CORP, "aud": "ostrel-ui", "exp": NOW + 600, "sub": "ann"}),
    ));

    assert!(matches!(
        verify_id_token(&forged).await,
        Err(ControlAuthError::Token(IssuedTokenError::Jws(_)))
    ));
}

#[tokio::test]
async fn an_open_control_auth_verifies_no_id_token() {
    assert_eq!(
        ControlAuth::open_to_anyone()
            .verify_id_token(
                "corp",
                &id_token(&json!({"sub": "ann"})),
                "ostrel-ui",
                at(NOW)
            )
            .await,
        Err(ControlAuthError::Token(IssuedTokenError::UnknownIssuer {
            issuer: "corp".to_owned()
        }))
    );
}
