use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, SigningAlgorithm, TokenIssuer};
use serde_json::{Value, json};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits};
use crate::client::JwksRefreshPolicy;
use crate::jwt::{JwsError, JwsMalformation};
use crate::test_support::{FakeFetcher, TestKey, at, unsigned_token};

const NOW: u64 = 1_800_000_000;
const IDP: &str = "https://idp.acme.com";

fn issuer() -> TokenIssuer {
    TokenIssuer {
        name: "idp".to_owned(),
        issuer: IDP.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-api".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            ("subject".to_owned(), CelExpression::new("claims.sub")),
            ("tenant".to_owned(), CelExpression::new("claims.tenant")),
        ]
        .into(),
        required_attributes: vec!["subject".to_owned()],
    }
}

fn trusted() -> TokenIssuers {
    let keys = FakeFetcher::answering(vec![Ok(TestKey::ed25519(7).key_set("idp-1"))]);
    TokenIssuers::new(
        vec![(issuer(), keys.fetch_key_set())],
        &CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap()),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap()
}

fn claims() -> Value {
    json!({
        "iss": IDP, "sub": "ann", "aud": "ostrel-api", "tenant": "globex",
        "iat": NOW, "exp": NOW + 600,
    })
}

fn signed(claims: &Value) -> BearerToken {
    BearerToken::new(TestKey::ed25519(7).sign(&json!({"alg": "EdDSA", "kid": "idp-1"}), claims))
}

fn unsigned(claims: &Value) -> BearerToken {
    BearerToken::new(unsigned_token(&json!({"alg": "none"}), claims))
}

fn dev_user(subject: &str) -> Attributes {
    [
        (
            "subject".to_owned(),
            AttributeValue::String(subject.to_owned()),
        ),
        (
            "issuer".to_owned(),
            AttributeValue::String(UNVERIFIED_ISSUER.to_owned()),
        ),
    ]
    .into_iter()
    .collect()
}

// A verified user auth.

#[tokio::test]
async fn a_verified_user_auth_maps_a_valid_token_as_its_issuers_do() {
    let issuers = trusted();
    let auth = UserAuth::verified(Some(trusted()), RefusalLog::silent());
    let token = signed(&claims());

    assert_eq!(
        auth.attributes(&token, at(NOW)).await,
        issuers.verify(&token, at(NOW)).await
    );
    assert_eq!(
        auth.attributes(&token, at(NOW))
            .await
            .unwrap()
            .get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
}

#[tokio::test]
async fn a_verified_user_auth_without_issuers_refuses_every_token_as_from_an_unknown_issuer() {
    let auth = UserAuth::verified(None, RefusalLog::silent());

    assert_eq!(
        auth.attributes(&signed(&claims()), at(NOW)).await,
        Err(IssuedTokenError::UnknownIssuer {
            issuer: IDP.to_owned()
        })
    );
}

#[tokio::test]
async fn a_verified_user_auth_refuses_a_token_that_carries_no_signature() {
    let auth = UserAuth::verified(Some(trusted()), RefusalLog::silent());

    let refused = auth.attributes(&unsigned(&claims()), at(NOW)).await;

    assert!(
        matches!(refused, Err(IssuedTokenError::Jws(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_verified_user_auth_refuses_an_expired_token() {
    let auth = UserAuth::verified(Some(trusted()), RefusalLog::silent());
    let expired = signed(&json!({
        "iss": IDP, "sub": "ann", "aud": "ostrel-api", "iat": NOW - 3600, "exp": NOW - 1800,
    }));

    assert_eq!(
        auth.attributes(&expired, at(NOW)).await,
        Err(IssuedTokenError::Claims(crate::jwt::ClaimError::Expired))
    );
}

#[test]
fn a_verified_user_auth_names_the_key_sets_of_its_issuers_for_the_warmup() {
    let names: Vec<String> = UserAuth::verified(Some(trusted()), RefusalLog::silent())
        .warmup_targets()
        .into_iter()
        .map(|(name, _keys)| name)
        .collect();

    assert_eq!(names, [IDP.to_owned()]);
}

#[test]
fn a_verified_user_auth_without_issuers_warms_nothing() {
    assert_eq!(
        UserAuth::verified(None, RefusalLog::silent())
            .warmup_targets()
            .len(),
        0
    );
}

// The unverified path of a dev node.

#[tokio::test]
async fn an_unverified_path_takes_the_subject_from_sub_of_a_token_nobody_signed() {
    let auth = UserAuth::unverified_claims(None);

    assert_eq!(
        auth.attributes(&unsigned(&claims()), at(NOW)).await,
        Ok(dev_user("ann"))
    );
}

#[tokio::test]
async fn an_unverified_path_reads_a_token_whose_signature_is_wrong() {
    let auth = UserAuth::unverified_claims(None);
    let genuine = signed(&claims());
    let (signing_input, _signature) = genuine.expose().rsplit_once('.').unwrap();
    let token = BearerToken::new(format!("{signing_input}.AAAA"));

    assert_eq!(auth.attributes(&token, at(NOW)).await, Ok(dev_user("ann")));
}

#[tokio::test]
async fn an_unverified_path_reads_an_expired_token_from_an_issuer_nobody_trusts() {
    let auth = UserAuth::unverified_claims(None);
    let old = unsigned(&json!({"iss": "https://nobody", "sub": "bob", "exp": 1}));

    assert_eq!(auth.attributes(&old, at(NOW)).await, Ok(dev_user("bob")));
}

#[tokio::test]
async fn an_unverified_path_maps_the_subject_and_the_fixed_issuer_and_nothing_else() {
    let auth = UserAuth::unverified_claims(None);

    let attributes = auth
        .attributes(&unsigned(&claims()), at(NOW))
        .await
        .unwrap();

    assert_eq!(attributes.iter().count(), 2);
    assert_eq!(attributes.get("tenant"), None);
    assert_eq!(
        attributes.get("issuer"),
        Some(&AttributeValue::String(UNVERIFIED_ISSUER.to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_gives_the_fixed_issuer_whatever_issuer_the_token_names() {
    let auth = UserAuth::unverified_claims(None);

    for iss in [json!(IDP), json!("https://nobody"), json!(7)] {
        let attributes = auth
            .attributes(&unsigned(&json!({"iss": iss, "sub": "ann"})), at(NOW))
            .await
            .unwrap();

        assert_eq!(attributes, dev_user("ann"), "{iss}");
    }
}

#[tokio::test]
async fn an_unverified_path_gives_no_subject_to_a_token_without_a_string_sub() {
    let auth = UserAuth::unverified_claims(None);

    for claims in [json!({"iss": IDP}), json!({"iss": IDP, "sub": 42})] {
        assert_eq!(
            auth.attributes(&unsigned(&claims), at(NOW)).await,
            Ok(Attributes::default()),
            "{claims}"
        );
    }
}

#[tokio::test]
async fn an_unverified_path_still_refuses_what_is_not_a_token() {
    let auth = UserAuth::unverified_claims(None);

    assert_eq!(
        auth.attributes(&BearerToken::new("not-a-jwt".to_owned()), at(NOW))
            .await,
        Err(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[test]
fn an_unverified_path_warms_nothing() {
    assert_eq!(UserAuth::unverified_claims(None).warmup_targets().len(), 0);
}

// The unverified path of a dev node whose config names issuers: their mappings apply, their checks do not.

fn configured_dev_user_auth() -> UserAuth {
    UserAuth::unverified_claims(Some(trusted()))
}

#[tokio::test]
async fn an_unverified_path_applies_the_mapping_of_the_configured_issuer_the_token_names() {
    let issuers = trusted();

    let attributes = configured_dev_user_auth()
        .attributes(&unsigned(&claims()), at(NOW))
        .await;

    assert_eq!(
        attributes,
        issuers.verify(&signed(&claims()), at(NOW)).await,
        "the user a dev node reads is the one production verifies"
    );
    assert_eq!(
        attributes.unwrap().get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_maps_an_expired_token_of_a_configured_issuer_whose_audience_is_not_its_own()
 {
    let old = unsigned(&json!({
        "iss": IDP, "sub": "ann", "aud": "someone-else", "tenant": "globex", "exp": 1,
    }));

    let attributes = configured_dev_user_auth()
        .attributes(&old, at(NOW))
        .await
        .unwrap();

    assert_eq!(
        attributes.get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
    assert_eq!(
        attributes.get("issuer_name"),
        Some(&AttributeValue::String("idp".to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_refuses_a_token_of_a_configured_issuer_that_maps_no_required_attribute()
{
    let without_subject = unsigned(&json!({"iss": IDP, "tenant": "globex"}));

    assert_eq!(
        configured_dev_user_auth()
            .attributes(&without_subject, at(NOW))
            .await,
        Err(IssuedTokenError::MissingRequiredAttribute {
            attribute: "subject".to_owned()
        })
    );
}

#[tokio::test]
async fn an_unverified_path_with_configured_issuers_gives_the_fixed_mapping_to_a_token_none_of_them_names()
 {
    let auth = configured_dev_user_auth();

    for claims in [
        json!({"iss": "https://nobody", "sub": "bob"}),
        json!({"sub": "bob"}),
        json!({"iss": 7, "sub": "bob"}),
    ] {
        assert_eq!(
            auth.attributes(&unsigned(&claims), at(NOW)).await,
            Ok(dev_user("bob")),
            "{claims}"
        );
    }
}

#[test]
fn an_unverified_path_with_configured_issuers_still_warms_nothing() {
    assert_eq!(configured_dev_user_auth().warmup_targets().len(), 0);
}

// The line that says why a user token was refused is throttled for each kind of refusal.

#[derive(Clone, Default)]
struct Said(Arc<Mutex<Vec<String>>>);

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{}{value:?}", self.0);
        } else if field.name() == "refusals_not_said" {
            self.0 = format!("{} [not said: {value:?}]", self.0);
        } else if field.name() == "issuer" {
            self.0 = format!("{} [issuer: {value:?}]", self.0);
        }
    }
}

impl tracing::Subscriber for Said {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {}", event.metadata().level(), fields.0));
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A clock a test moves, in microseconds.
#[derive(Clone, Default)]
struct Moved(Arc<std::sync::atomic::AtomicU64>);

impl Moved {
    fn forward(&self, by: Duration) {
        self.0.fetch_add(
            u64::try_from(by.as_micros()).unwrap(),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    fn log(&self) -> RefusalLog {
        let clock = Arc::clone(&self.0);
        RefusalLog::new(
            REFUSAL_LOG_INTERVAL,
            Arc::new(move || {
                Duration::from_micros(clock.load(std::sync::atomic::Ordering::SeqCst))
            }),
        )
    }
}

fn throttled(clock: &Moved) -> UserAuth {
    UserAuth::verified(Some(trusted()), clock.log())
}

async fn refuse_forged(auth: &UserAuth) -> IssuedTokenError {
    let forged = BearerToken::new(unsigned_token(&json!({"alg": "none"}), &claims()));
    auth.attributes(&forged, at(NOW)).await.unwrap_err()
}

#[tokio::test]
async fn a_refusal_is_said_at_once_and_the_ones_that_follow_within_the_interval_are_counted_not_said()
 {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let auth = throttled(&clock);

    let first = refuse_forged(&auth).await;
    clock.forward(Duration::from_secs(1));
    let second = refuse_forged(&auth).await;
    clock.forward(Duration::from_micros(8_999_999));
    let third = refuse_forged(&auth).await;

    assert_eq!(first, second);
    assert_eq!(second, third);
    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
}

#[tokio::test]
async fn the_refusal_that_follows_the_interval_is_said_with_how_many_were_left_unsaid() {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let auth = throttled(&clock);
    refuse_forged(&auth).await;
    refuse_forged(&auth).await;
    refuse_forged(&auth).await;
    clock.forward(REFUSAL_LOG_INTERVAL);

    refuse_forged(&auth).await;
    clock.forward(REFUSAL_LOG_INTERVAL);
    refuse_forged(&auth).await;

    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("[not said: 0]"), "{lines:?}");
    assert!(lines[1].contains("[not said: 2]"), "{lines:?}");
    assert!(lines[2].contains("[not said: 0]"), "{lines:?}");
}

#[tokio::test]
async fn a_failure_of_the_issuers_keys_is_said_though_a_refusal_of_another_kind_was_said_just_now()
{
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let down = FakeFetcher::answering(vec![Err(crate::test_support::not_found())]);
    let issuers = TokenIssuers::new(
        vec![(issuer(), down.fetch_key_set())],
        &CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap()),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    let auth = UserAuth::verified(Some(issuers), clock.log());

    refuse_forged(&auth).await;
    let keys_down = auth.attributes(&signed(&claims()), at(NOW)).await;

    assert!(
        matches!(keys_down, Err(IssuedTokenError::Keys(_))),
        "{keys_down:?}"
    );
    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("INFO "), "{lines:?}");
    assert!(lines[1].starts_with("WARN "), "{lines:?}");
}

const OTHER_IDP: &str = "https://other-idp.acme.com";

fn issuers_whose_keys_are_both_down() -> TokenIssuers {
    let other = TokenIssuer {
        name: "other-idp".to_owned(),
        issuer: OTHER_IDP.to_owned(),
        ..issuer()
    };
    let down = || FakeFetcher::answering(vec![Err(crate::test_support::not_found())]);
    TokenIssuers::new(
        vec![
            (issuer(), down().fetch_key_set()),
            (other, down().fetch_key_set()),
        ],
        &CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap()),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn the_keys_of_one_issuer_being_down_does_not_hide_those_of_another_being_down() {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let auth = UserAuth::verified(Some(issuers_whose_keys_are_both_down()), clock.log());
    let of_issuer = |iss: &str| {
        signed(
            &json!({"iss": iss, "sub": "ann", "aud": "ostrel-api", "iat": NOW, "exp": NOW + 600}),
        )
    };

    auth.attributes(&of_issuer(IDP), at(NOW)).await.unwrap_err();
    clock.forward(Duration::from_secs(1));
    auth.attributes(&of_issuer(OTHER_IDP), at(NOW))
        .await
        .unwrap_err();
    clock.forward(Duration::from_secs(1));
    auth.attributes(&of_issuer(IDP), at(NOW)).await.unwrap_err();

    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains(&format!("[issuer: {IDP}]")), "{lines:?}");
    assert!(lines[0].contains("[not said: 0]"), "{lines:?}");
    assert!(
        lines[1].contains(&format!("[issuer: {OTHER_IDP}]")),
        "{lines:?}"
    );
    assert!(lines[1].contains("[not said: 0]"), "{lines:?}");
}

#[tokio::test]
async fn a_refusal_right_after_the_one_said_for_the_second_interval_is_not_said() {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let auth = throttled(&clock);
    refuse_forged(&auth).await;
    clock.forward(REFUSAL_LOG_INTERVAL);
    refuse_forged(&auth).await;

    clock.forward(Duration::from_secs(1));
    refuse_forged(&auth).await;

    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
}

#[tokio::test]
async fn an_auth_that_says_nothing_refuses_as_the_one_it_came_from_and_ticks_nothing_in_its_log() {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let auth = throttled(&clock);
    let silent = auth.saying_nothing();

    let refused_silently = refuse_forged(&silent).await;
    let refused = refuse_forged(&auth).await;
    clock.forward(REFUSAL_LOG_INTERVAL);
    refuse_forged(&auth).await;

    assert_eq!(refused_silently, refused);
    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines.iter().all(|line| line.contains("[not said: 0]")),
        "the refusals of the silent auth were not counted into the log of the other: {lines:?}"
    );
}

#[tokio::test]
async fn an_auth_that_says_nothing_says_nothing_however_often_it_refuses() {
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let silent = throttled(&clock).saying_nothing();

    refuse_forged(&silent).await;
    clock.forward(REFUSAL_LOG_INTERVAL);
    refuse_forged(&silent).await;

    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines, Vec::<String>::new());
}

#[test]
fn an_admission_the_backend_did_not_confirm_is_said_once_in_the_interval_with_how_many_were_left_unsaid()
 {
    let clock = Moved::default();
    let log = clock.log();

    let first = log.backend_unconfirmed();
    let second = log.backend_unconfirmed();
    let third = log.backend_unconfirmed();
    clock.forward(REFUSAL_LOG_INTERVAL);
    let fourth = log.backend_unconfirmed();
    let fifth = log.backend_unconfirmed();

    assert_eq!(
        [first, second, third, fourth, fifth],
        [Some(0), None, None, Some(2), None]
    );
}

#[test]
fn a_clone_of_the_log_shares_what_was_said_with_the_log_it_was_made_from() {
    let clock = Moved::default();
    let log = clock.log();
    let clone = log.clone();

    let said = log.backend_unconfirmed();
    let by_the_clone = clone.backend_unconfirmed();

    assert_eq!((said, by_the_clone), (Some(0), None));
}

#[tokio::test]
async fn the_admissions_the_backend_did_not_confirm_share_no_line_with_the_refusals_of_user_tokens()
{
    let said = Said::default();
    let _logging = tracing::subscriber::set_default(said.clone());
    let clock = Moved::default();
    let log = clock.log();
    let auth = UserAuth::verified(Some(trusted()), log.clone());
    refuse_forged(&auth).await;

    let unconfirmed = log.backend_unconfirmed();
    refuse_forged(&auth).await;

    assert_eq!(unconfirmed, Some(0));
    let lines = said.0.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
}
