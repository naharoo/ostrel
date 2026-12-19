use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{AttributeValue, Attributes, ClientIdentity};
use ostrel_auth::client::{AccessTokenError, ClientLookupError, JwksCacheError};
use ostrel_auth::jwt::{AlgorithmError, ClaimError, JwsError, JwsMalformation, SignatureError};
use ostrel_auth::tenancy::TenantExpression;
use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_auth::user_auth::UserAuth;
use ostrel_config::{CelExpression, ListenerConfig, TenancyConfig};

use ostrel_gateway_proto::frame_bounds::{
    MAX_IDENTITY_BYTES, MAX_TENANT_BYTES, MAX_USER_TOKEN_BYTES,
};

use super::*;
use crate::admission::CallerAuth;
use crate::admission::field_bounds::{BoundedField, FieldTooLarge};
use crate::test_support::{
    LOCAL_START_MICROS, access_token, authz_defaults, cel_compiler, client_auth, fetching,
    listener, logging, no_user_auth, open_client_auth, system_time, tenant_expression,
    test_key_set, unreachable_keys, user_auth, user_auth_of, user_issuer,
};

fn now() -> SystemTime {
    system_time(ostrel_gateway_proto::identifiers::Ts::try_from(LOCAL_START_MICROS).unwrap())
}

fn auth() -> CallerAuth {
    CallerAuth {
        client_auth: client_auth(),
        user_auth: no_user_auth(),
        tenant: tenant_expression(),
        authz_defaults: authz_defaults(),
    }
}

fn open_auth() -> CallerAuth {
    CallerAuth {
        client_auth: open_client_auth(),
        user_auth: no_user_auth(),
        tenant: tenant_expression(),
        authz_defaults: authz_defaults(),
    }
}

fn token(client_id: &str) -> String {
    access_token(client_id, now())
}

fn token_of_client() -> String {
    token("orders-app")
}

fn orders_app() -> ClientIdentity {
    ClientIdentity {
        id: "orders-app".to_owned(),
        labels: BTreeMap::from([("tenant".to_owned(), "acme".to_owned())]),
    }
}

#[tokio::test]
async fn a_valid_client_token_identifies_the_client_and_its_tenant() {
    let caller = identify_caller(
        &listener("internal"),
        Some(&token("orders-app")),
        None,
        &auth(),
        now(),
    )
    .await;

    assert_eq!(
        caller,
        Ok(Caller {
            client: orders_app(),
            user: Attributes::default(),
            tenant: "acme".to_owned(),
            anonymous: false,
        })
    );
}

#[tokio::test]
async fn a_client_without_a_tenant_label_has_the_empty_tenant() {
    let caller = identify_caller(
        &listener("internal"),
        Some(&token("billing-app")),
        None,
        &auth(),
        now(),
    )
    .await;

    assert_eq!(caller.map(|caller| caller.tenant), Ok(String::new()));
}

#[tokio::test]
async fn a_listener_requiring_client_auth_rejects_a_call_without_a_client_token() {
    assert_eq!(
        identify_caller(&listener("internal"), None, None, &auth(), now()).await,
        Err(Rejection::ClientTokenMissing)
    );
}

#[tokio::test]
async fn a_client_token_that_does_not_verify_is_rejected_with_the_reason() {
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        )
        .await,
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[tokio::test]
async fn a_token_of_a_disabled_client_is_rejected() {
    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some(&token("retired-app")),
            None,
            &auth(),
            now()
        )
        .await,
        Err(Rejection::ClientTokenInvalid(AccessTokenError::Client(
            ClientLookupError::ClientDisabled {
                client_id: "retired-app".to_owned()
            }
        )))
    );
}

#[tokio::test]
async fn an_expired_client_token_is_rejected() {
    let issued = now() - Duration::from_secs(3600);
    let expired = access_token("orders-app", issued);
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token(&expired, now())
        .unwrap_err();

    assert_eq!(
        identify_caller(&listener("internal"), Some(&expired), None, &auth, now()).await,
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[tokio::test]
async fn a_client_token_is_checked_before_the_user_token() {
    assert_eq!(
        identify_caller(
            &listener("internal"),
            None,
            Some("user.jwt"),
            &auth(),
            now()
        )
        .await,
        Err(Rejection::ClientTokenMissing)
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_requires_a_user_token() {
    assert_eq!(
        identify_caller(&listener("anonymous"), None, None, &auth(), now()).await,
        Err(Rejection::UserTokenRequired)
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_still_requires_a_user_token_from_an_authenticated_client() {
    assert_eq!(
        identify_caller(
            &listener("anonymous"),
            Some(&token("orders-app")),
            None,
            &auth(),
            now()
        )
        .await,
        Err(Rejection::UserTokenRequired)
    );
}

#[test]
fn the_metadata_of_an_rpc_on_a_listener_without_client_auth_identifies_nobody_yet() {
    assert_eq!(
        identify_client_caller(&listener("anonymous"), None, &auth(), now()),
        Ok(None)
    );
}

#[test]
fn a_client_token_on_a_listener_without_client_auth_identifies_its_client() {
    assert_eq!(
        identify_client_caller(
            &listener("anonymous"),
            Some(&token("orders-app")),
            &auth(),
            now()
        ),
        Ok(Some(Caller {
            client: orders_app(),
            user: Attributes::default(),
            tenant: "acme".to_owned(),
            anonymous: false,
        }))
    );
}

#[test]
fn the_metadata_of_an_rpc_on_a_listener_without_client_auth_judges_a_client_token_that_does_not_verify()
 {
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_client_caller(&listener("anonymous"), Some("not-a-token"), &auth, now()),
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[test]
fn the_metadata_of_an_rpc_on_a_listener_that_requires_client_auth_identifies_its_client() {
    assert_eq!(
        identify_client_caller(
            &listener("internal"),
            Some(&token("orders-app")),
            &auth(),
            now()
        ),
        Ok(Some(Caller {
            client: orders_app(),
            user: Attributes::default(),
            tenant: "acme".to_owned(),
            anonymous: false,
        }))
    );
}

#[test]
fn the_metadata_of_an_rpc_on_a_listener_that_requires_client_auth_needs_a_client_token() {
    assert_eq!(
        identify_client_caller(&listener("internal"), None, &auth(), now()),
        Err(Rejection::ClientTokenMissing)
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_still_rejects_a_client_token_that_does_not_verify() {
    let auth = auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("anonymous"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        )
        .await,
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[tokio::test]
async fn a_tenant_expression_that_fails_rejects_the_call() {
    let strict = TenantExpression::compile(
        &cel_compiler(),
        &TenancyConfig {
            tenant: CelExpression::new("client.labels['tenant']"),
        },
    )
    .unwrap();
    let billing = ClientIdentity {
        id: "billing-app".to_owned(),
        labels: BTreeMap::new(),
    };
    let reason = strict
        .resolve(&billing, &Attributes::default())
        .unwrap_err();
    let auth = CallerAuth {
        tenant: strict,
        ..auth()
    };

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some(&token("billing-app")),
            None,
            &auth,
            now()
        )
        .await,
        Err(Rejection::TenantUnresolved(reason))
    );
}

#[tokio::test]
async fn an_open_auth_admits_a_call_without_a_client_token_as_the_client_dev() {
    assert_eq!(
        identify_caller(&listener("internal"), None, None, &open_auth(), now()).await,
        Ok(Caller {
            client: ClientIdentity {
                id: "dev".to_owned(),
                labels: BTreeMap::new(),
            },
            user: Attributes::default(),
            tenant: String::new(),
            anonymous: false,
        })
    );
}

#[tokio::test]
async fn an_open_auth_identifies_the_client_of_a_token_it_signed_without_a_registry() {
    let auth = open_auth();
    let issued = access_token("orders-app", now());

    assert_eq!(
        identify_caller(&listener("internal"), Some(&issued), None, &auth, now())
            .await
            .map(|caller| caller.client.id),
        Ok("orders-app".to_owned())
    );
}

#[tokio::test]
async fn an_open_auth_still_rejects_a_client_token_that_does_not_verify() {
    let auth = open_auth();
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        identify_caller(
            &listener("internal"),
            Some("not-a-token"),
            None,
            &auth,
            now()
        )
        .await,
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

#[tokio::test]
async fn an_open_auth_does_not_excuse_a_listener_without_client_auth_from_the_user_token() {
    assert_eq!(
        identify_caller(&listener("anonymous"), None, None, &open_auth(), now()).await,
        Err(Rejection::UserTokenRequired)
    );
}

// User tokens.

fn auth_with_users(user_auth: Arc<UserAuth>) -> CallerAuth {
    CallerAuth {
        user_auth,
        ..auth()
    }
}

fn not_accepting_users(name: &str) -> ListenerConfig {
    ListenerConfig {
        accept_user_auth: false,
        ..listener(name)
    }
}

fn string(text: &str) -> AttributeValue {
    AttributeValue::String(text.to_owned())
}

/// The attributes of a user token issued for `client_id`, whose `tenant` label the issuer maps.
fn attributes_of(subject: &str, tenant: Option<&str>) -> Attributes {
    let mut attributes: Attributes = [
        ("subject".to_owned(), string(subject)),
        (
            "issuer".to_owned(),
            string("https://ostrel.internal.acme.com"),
        ),
        ("issuer_name".to_owned(), string("idp")),
    ]
    .into_iter()
    .collect();
    if let Some(tenant) = tenant {
        attributes.insert("tenant".to_owned(), string(tenant));
    }
    attributes
}

fn anonymous_client() -> ClientIdentity {
    ClientIdentity::default()
}

async fn caller_on(
    listener: &ListenerConfig,
    client_token: Option<&str>,
    user_token: Option<&str>,
    auth: &CallerAuth,
) -> Result<Caller, Rejection> {
    identify_caller(listener, client_token, user_token, auth, now()).await
}

fn too_large(field: BoundedField, bytes: usize, max: usize) -> Rejection {
    Rejection::FieldTooLarge(FieldTooLarge { field, bytes, max })
}

#[tokio::test]
async fn a_user_token_over_its_bound_is_refused_before_it_is_verified() {
    let token = "t".repeat(MAX_USER_TOKEN_BYTES + 1);

    let caller = caller_on(
        &listener("internal"),
        Some(&token_of_client()),
        Some(&token),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(
        caller,
        Err(too_large(
            BoundedField::UserToken,
            MAX_USER_TOKEN_BYTES + 1,
            MAX_USER_TOKEN_BYTES
        ))
    );
}

#[tokio::test]
async fn a_listener_that_accepts_no_user_auth_says_so_of_an_oversized_user_token() {
    let token = "t".repeat(MAX_USER_TOKEN_BYTES + 1);

    let caller = caller_on(
        &not_accepting_users("internal"),
        Some(&token_of_client()),
        Some(&token),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(caller, Err(Rejection::UserAuthNotAccepted));
}

#[test]
fn a_tenant_over_its_bound_refuses_the_call() {
    let user = attributes_of("billing-app", Some(&"a".repeat(MAX_TENANT_BYTES + 1)));

    let caller = caller_of(None, Some(user), &auth());

    assert_eq!(
        caller,
        Err(too_large(
            BoundedField::Tenant,
            MAX_TENANT_BYTES + 1,
            MAX_TENANT_BYTES
        ))
    );
}

#[test]
fn an_identity_over_its_bound_refuses_the_call_whatever_the_tenant() {
    let mut user = attributes_of("billing-app", None);
    user.insert("groups".to_owned(), string(&"g".repeat(MAX_IDENTITY_BYTES)));

    let caller = caller_of(None, Some(user), &auth());

    assert!(
        matches!(
            caller,
            Err(Rejection::FieldTooLarge(FieldTooLarge {
                field: BoundedField::Identity,
                ..
            }))
        ),
        "{caller:?}"
    );
}

#[tokio::test]
async fn a_valid_user_token_gives_the_caller_the_attributes_of_the_user() {
    let caller = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(&token("billing-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(
        caller,
        Ok(Caller {
            client: orders_app(),
            user: attributes_of("billing-app", None),
            tenant: "acme".to_owned(),
            anonymous: false,
        })
    );
}

#[tokio::test]
async fn a_user_attribute_decides_the_tenant_before_the_label_of_the_client() {
    let mut issuer = user_issuer();
    issuer
        .attributes
        .insert("tenant".to_owned(), CelExpression::new("claims.sub"));
    let users = user_auth_of(vec![(issuer, fetching(Ok(test_key_set()), Arc::default()))]);

    let caller = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(&token("billing-app")),
        &auth_with_users(users),
    )
    .await;

    assert_eq!(
        caller.map(|caller| caller.tenant),
        Ok("billing-app".to_owned()),
        "the client orders-app is labelled tenant `acme`, and the user's attribute is not"
    );
}

#[tokio::test]
async fn the_label_of_the_client_decides_the_tenant_where_the_user_has_no_tenant_attribute() {
    let caller = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(&token("billing-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(caller.map(|caller| caller.tenant), Ok("acme".to_owned()));
}

#[tokio::test]
async fn a_user_attribute_decides_the_tenant_where_the_client_has_no_label() {
    let caller = caller_on(
        &listener("internal"),
        Some(&token("billing-app")),
        Some(&token("orders-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(caller.map(|caller| caller.tenant), Ok("acme".to_owned()));
}

#[tokio::test]
async fn a_caller_with_neither_a_tenant_attribute_nor_a_label_has_the_empty_tenant() {
    let caller = caller_on(
        &listener("internal"),
        Some(&token("billing-app")),
        Some(&token("billing-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(caller.map(|caller| caller.tenant), Ok(String::new()));
}

#[tokio::test]
async fn the_tenant_expression_is_evaluated_over_the_attributes_of_the_user() {
    let by_subject = TenantExpression::compile(
        &cel_compiler(),
        &TenancyConfig {
            tenant: CelExpression::new("user.subject"),
        },
    )
    .unwrap();
    let auth = CallerAuth {
        tenant: by_subject,
        ..auth_with_users(user_auth())
    };

    let with_user = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(&token("billing-app")),
        &auth,
    )
    .await;
    let without_user = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        None,
        &auth,
    )
    .await;

    assert_eq!(
        with_user.map(|caller| caller.tenant),
        Ok("billing-app".to_owned())
    );
    assert!(matches!(without_user, Err(Rejection::TenantUnresolved(_))));
}

// Every defect of a user token.

async fn refused_user_token(
    user_token: &str,
    users: Arc<UserAuth>,
    now: SystemTime,
) -> Result<Caller, Rejection> {
    identify_caller(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(user_token),
        &auth_with_users(users),
        now,
    )
    .await
}

fn invalid(reason: IssuedTokenError) -> Result<Caller, Rejection> {
    Err(Rejection::UserTokenInvalid(reason))
}

#[tokio::test]
async fn an_expired_user_token_is_refused_once_the_clock_skew_has_passed_and_not_before() {
    let issued = access_token("billing-app", now());
    let expires_at = now() + Duration::from_mins(15);
    let skew = Duration::from_secs(30);
    let judged_at = |instant: SystemTime| {
        let issued = issued.clone();
        async move {
            identify_caller(
                &listener("internal"),
                Some(&access_token("orders-app", instant)),
                Some(&issued),
                &auth_with_users(user_auth()),
                instant,
            )
            .await
        }
    };

    let within_skew = judged_at(expires_at + skew - Duration::from_secs(1)).await;
    let past_skew = judged_at(expires_at + skew).await;

    assert!(within_skew.is_ok(), "{within_skew:?}");
    assert_eq!(
        past_skew,
        invalid(IssuedTokenError::Claims(ClaimError::Expired))
    );
}

#[tokio::test]
async fn a_user_token_that_is_not_valid_yet_is_refused() {
    let future = access_token("billing-app", now() + Duration::from_hours(1));

    assert_eq!(
        refused_user_token(&future, user_auth(), now()).await,
        invalid(IssuedTokenError::Claims(ClaimError::NotYetValid))
    );
}

#[tokio::test]
async fn a_user_token_from_an_unknown_issuer_is_refused() {
    let mut elsewhere = user_issuer();
    elsewhere.issuer = "https://idp.elsewhere.example".to_owned();
    let users = user_auth_of(vec![(
        elsewhere,
        fetching(Ok(test_key_set()), Arc::default()),
    )]);

    assert_eq!(
        refused_user_token(&token("billing-app"), users, now()).await,
        invalid(IssuedTokenError::UnknownIssuer {
            issuer: "https://ostrel.internal.acme.com".to_owned()
        })
    );
}

#[tokio::test]
async fn a_user_token_when_the_node_trusts_no_user_issuer_is_refused_as_from_an_unknown_issuer() {
    assert_eq!(
        refused_user_token(&token("billing-app"), no_user_auth(), now()).await,
        invalid(IssuedTokenError::UnknownIssuer {
            issuer: "https://ostrel.internal.acme.com".to_owned()
        })
    );
}

#[tokio::test]
async fn a_user_token_whose_signature_does_not_verify_is_refused() {
    let genuine = token("billing-app");
    let (signing_input, _signature) = genuine.rsplit_once('.').unwrap();
    let forged = format!("{signing_input}.{}", "A".repeat(86));

    let refused = refused_user_token(&forged, user_auth(), now()).await;

    assert_eq!(
        refused,
        invalid(IssuedTokenError::Jws(JwsError::Signature(
            SignatureError::Invalid
        )))
    );
}

#[tokio::test]
async fn a_user_token_without_a_signature_is_refused() {
    let genuine = token("billing-app");
    let (signing_input, _signature) = genuine.rsplit_once('.').unwrap();

    let refused = refused_user_token(&format!("{signing_input}."), user_auth(), now()).await;

    assert!(
        matches!(
            refused,
            Err(Rejection::UserTokenInvalid(IssuedTokenError::Jws(_)))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_user_token_signed_with_an_algorithm_the_issuer_does_not_accept_is_refused() {
    let mut rsa_only = user_issuer();
    rsa_only.algorithms = vec![ostrel_config::SigningAlgorithm::Rs256];
    let users = user_auth_of(vec![(
        rsa_only,
        fetching(Ok(test_key_set()), Arc::default()),
    )]);

    let refused = refused_user_token(&token("billing-app"), users, now()).await;

    assert!(
        matches!(
            refused,
            Err(Rejection::UserTokenInvalid(IssuedTokenError::Jws(
                JwsError::AlgorithmNotAccepted { .. }
            )))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_user_token_for_another_audience_is_refused() {
    let mut other = user_issuer();
    other.audiences = vec!["another-audience".to_owned()];
    let users = user_auth_of(vec![(other, fetching(Ok(test_key_set()), Arc::default()))]);

    assert_eq!(
        refused_user_token(&token("billing-app"), users, now()).await,
        invalid(IssuedTokenError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn a_user_token_missing_a_required_attribute_is_refused() {
    let mut needs_tenant = user_issuer();
    needs_tenant.required_attributes = vec!["subject".to_owned(), "tenant".to_owned()];
    let users = user_auth_of(vec![(
        needs_tenant,
        fetching(Ok(test_key_set()), Arc::default()),
    )]);

    let without = refused_user_token(&token("billing-app"), Arc::clone(&users), now()).await;
    let with = refused_user_token(&token("orders-app"), users, now()).await;

    assert_eq!(
        without,
        invalid(IssuedTokenError::MissingRequiredAttribute {
            attribute: "tenant".to_owned()
        })
    );
    assert!(with.is_ok(), "{with:?}");
}

#[tokio::test]
async fn a_user_token_that_is_not_a_jwt_is_refused() {
    assert_eq!(
        refused_user_token("not-a-jwt", user_auth(), now()).await,
        invalid(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[tokio::test]
async fn a_user_token_with_a_forbidden_algorithm_is_refused() {
    let header = ostrel_auth_test_header("none");
    let refused = refused_user_token(&header, user_auth(), now()).await;

    assert_eq!(
        refused,
        invalid(IssuedTokenError::Jws(JwsError::Algorithm(
            AlgorithmError::None
        )))
    );
}

/// A three-part token whose header names `alg` and whose claims name the test issuer.
fn ostrel_auth_test_header(alg: &str) -> String {
    use base64::Engine as _;
    let encode = |text: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text);
    format!(
        "{}.{}.",
        encode(&format!(r#"{{"alg":"{alg}"}}"#)),
        encode(r#"{"iss":"https://ostrel.internal.acme.com","sub":"x"}"#)
    )
}

#[tokio::test]
async fn a_user_token_whose_issuer_keys_cannot_be_fetched_is_refused() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let users = user_auth_of(vec![(
        user_issuer(),
        fetching(Err(unreachable_keys()), Arc::clone(&fetches)),
    )]);

    let refused = refused_user_token(&token("billing-app"), users, now()).await;

    assert_eq!(
        refused,
        invalid(IssuedTokenError::Keys(JwksCacheError::Fetch(
            unreachable_keys()
        )))
    );
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
}

// The node's log says why a user token was refused; the caller's detail never does.

const TRUSTED_ISSUER: &str = "https://ostrel.internal.acme.com";

fn forged(token: &str) -> String {
    let (signing_input, _signature) = token.rsplit_once('.').unwrap();
    format!("{signing_input}.{}", "A".repeat(86))
}

fn users_whose_keys_are_down() -> Arc<UserAuth> {
    user_auth_of(vec![(
        user_issuer(),
        fetching(Err(unreachable_keys()), Arc::default()),
    )])
}

/// The line the node logged for the user token refused, and what the caller is told.
async fn refusal_logged(
    user_token: &str,
    users: Arc<UserAuth>,
    now: SystemTime,
) -> (String, String) {
    let (logs, _logger) = logging();
    let refused = refused_user_token(user_token, users, now).await;
    let Err(rejection) = refused else {
        panic!("the user token was admitted: {refused:?}");
    };
    let line = logs
        .line_with("the user token was refused")
        .expect("the refusal of a user token is logged");
    (line, rejection.to_string())
}

#[tokio::test]
async fn the_reason_a_user_token_was_refused_is_logged_with_its_issuer_and_the_caller_is_told_none_of_it()
 {
    let valid = token("billing-app");
    let not_yet_valid = access_token("billing-app", now() + Duration::from_hours(1));
    let early = (&not_yet_valid, user_auth(), now());
    let unknown_issuer = (&valid, no_user_auth(), now());
    let signature = (&forged(&valid), user_auth(), now());
    let keys_down = (&valid, users_whose_keys_are_down(), now());
    let refusals = [
        (
            early,
            IssuedTokenError::Claims(ClaimError::NotYetValid),
            Some(TRUSTED_ISSUER),
            "INFO",
        ),
        (
            unknown_issuer,
            IssuedTokenError::UnknownIssuer {
                issuer: TRUSTED_ISSUER.to_owned(),
            },
            None,
            "INFO",
        ),
        (
            signature,
            IssuedTokenError::Jws(JwsError::Signature(SignatureError::Invalid)),
            Some(TRUSTED_ISSUER),
            "INFO",
        ),
        (
            keys_down,
            IssuedTokenError::Keys(JwksCacheError::Fetch(unreachable_keys())),
            Some(TRUSTED_ISSUER),
            "WARN",
        ),
    ];

    let mut told = Vec::new();
    for ((offered, users, at), reason, trusted, level) in refusals {
        let (line, detail) = refusal_logged(offered, users, at).await;

        assert!(
            line.contains(&format!("reason={reason}")),
            "{reason}: {line}"
        );
        assert!(line.contains(level), "{reason}: {line}");
        if let Some(issuer) = trusted {
            assert!(
                line.contains(&format!("issuer={issuer}")),
                "{reason}: {line}"
            );
        }
        for part in offered.split('.') {
            assert!(
                !line.contains(part),
                "the log line carries a part of the token: {line}"
            );
        }
        told.push(detail);
    }
    assert_eq!(
        told,
        vec!["the user token is not valid"; 4],
        "the caller is told the same of every refusal"
    );
}

// The key-set cache of an issuer.

#[tokio::test]
async fn the_keys_of_an_issuer_are_fetched_by_the_first_token_and_kept_for_the_next() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let users = user_auth_of(vec![(
        user_issuer(),
        fetching(Ok(test_key_set()), Arc::clone(&fetches)),
    )]);
    assert_eq!(
        fetches.load(Ordering::SeqCst),
        0,
        "a cold cache has fetched nothing"
    );

    let first = refused_user_token(&token("billing-app"), Arc::clone(&users), now()).await;
    let second = refused_user_token(&token("orders-app"), users, now()).await;

    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    assert_eq!(
        fetches.load(Ordering::SeqCst),
        1,
        "a warm cache is not fetched again"
    );
}

#[tokio::test]
async fn the_keys_of_an_issuer_are_fetched_again_once_the_refresh_interval_has_passed_on_the_clock()
{
    let fetches = Arc::new(AtomicUsize::new(0));
    let users = user_auth_of(vec![(
        user_issuer(),
        fetching(Ok(test_key_set()), Arc::clone(&fetches)),
    )]);
    let valid_still = now() + Duration::from_mins(11);

    let at_start = refused_user_token(&token("billing-app"), Arc::clone(&users), now()).await;
    let later = refused_user_token(&token("billing-app"), users, valid_still).await;

    assert!(at_start.is_ok() && later.is_ok(), "{at_start:?} {later:?}");
    assert_eq!(fetches.load(Ordering::SeqCst), 2);
}

// A listener that accepts no user auth.

#[tokio::test]
async fn a_listener_that_accepts_no_user_auth_refuses_any_user_token_without_reading_it() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let users = user_auth_of(vec![(
        user_issuer(),
        fetching(Ok(test_key_set()), Arc::clone(&fetches)),
    )]);
    let auth = auth_with_users(users);

    let outcomes = [
        token("billing-app"),
        "not-a-jwt".to_owned(),
        access_token("billing-app", now() - Duration::from_hours(2)),
    ]
    .map(|user_token| {
        let auth = auth.clone();
        async move {
            caller_on(
                &not_accepting_users("internal"),
                Some(&token("orders-app")),
                Some(&user_token),
                &auth,
            )
            .await
        }
    });
    let mut refused = Vec::new();
    for outcome in outcomes {
        refused.push(outcome.await);
    }

    assert_eq!(refused, vec![Err(Rejection::UserAuthNotAccepted); 3]);
    assert_eq!(
        fetches.load(Ordering::SeqCst),
        0,
        "no key was read for them"
    );
}

#[tokio::test]
async fn a_listener_that_accepts_no_user_auth_serves_a_call_that_carries_no_user_token() {
    let caller = caller_on(
        &not_accepting_users("internal"),
        Some(&token("orders-app")),
        None,
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(caller.map(|caller| caller.client), Ok(orders_app()));
}

#[tokio::test]
async fn a_client_token_that_does_not_verify_is_refused_before_a_user_token_is_judged_not_accepted()
{
    let auth = auth_with_users(user_auth());
    let reason = auth
        .client_auth
        .validate_access_token("not-a-token", now())
        .unwrap_err();

    assert_eq!(
        caller_on(
            &not_accepting_users("internal"),
            Some("not-a-token"),
            Some(&token("billing-app")),
            &auth,
        )
        .await,
        Err(Rejection::ClientTokenInvalid(reason))
    );
}

// A listener without client auth.

#[tokio::test]
async fn a_listener_without_client_auth_serves_a_caller_that_holds_a_user_token_alone() {
    let caller = caller_on(
        &listener("anonymous"),
        None,
        Some(&token("orders-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(
        caller,
        Ok(Caller {
            client: anonymous_client(),
            user: attributes_of("orders-app", Some("acme")),
            tenant: "acme".to_owned(),
            anonymous: false,
        })
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_still_refuses_a_caller_with_neither_token() {
    assert_eq!(
        caller_on(
            &listener("anonymous"),
            None,
            None,
            &auth_with_users(user_auth())
        )
        .await,
        Err(Rejection::UserTokenRequired)
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_judges_a_user_token_like_any_other() {
    assert_eq!(
        caller_on(
            &listener("anonymous"),
            None,
            Some("not-a-jwt"),
            &auth_with_users(user_auth()),
        )
        .await,
        invalid(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_serves_a_client_that_also_holds_a_user_token() {
    let caller = caller_on(
        &listener("anonymous"),
        Some(&token("billing-app")),
        Some(&token("orders-app")),
        &auth_with_users(user_auth()),
    )
    .await;

    assert_eq!(
        caller.map(|caller| (caller.client.id, caller.tenant)),
        Ok(("billing-app".to_owned(), "acme".to_owned()))
    );
}

#[tokio::test]
async fn a_listener_without_client_auth_that_accepts_no_user_auth_serves_nobody() {
    let users = auth_with_users(user_auth());
    let public = ListenerConfig {
        accept_user_auth: false,
        ..listener("anonymous")
    };

    let with_user = caller_on(&public, None, Some(&token("orders-app")), &users).await;
    let without = caller_on(&public, None, None, &users).await;

    assert_eq!(with_user, Err(Rejection::UserAuthNotAccepted));
    assert_eq!(without, Err(Rejection::UserTokenRequired));
}

// The user token of a dev node.

#[tokio::test]
async fn a_dev_node_takes_the_subject_of_a_token_it_cannot_verify_as_the_user() {
    let dev = auth_with_users(Arc::new(UserAuth::unverified_claims(None)));

    let caller = caller_on(
        &listener("internal"),
        Some(&token("orders-app")),
        Some(&ostrel_auth_test_header("none")),
        &dev,
    )
    .await;

    assert_eq!(
        caller.map(|caller| caller.user),
        Ok([
            ("subject".to_owned(), string("x")),
            ("issuer".to_owned(), string("ostrel:unverified-claims")),
        ]
        .into_iter()
        .collect())
    );
}

// Who is anonymous.

#[test]
fn a_caller_that_neither_a_client_nor_a_user_identified_is_anonymous() {
    let caller = caller_of(None, None, &auth()).unwrap();

    assert_eq!(
        caller,
        Caller {
            client: ClientIdentity::default(),
            user: Attributes::default(),
            tenant: String::new(),
            anonymous: true,
        }
    );
}

#[test]
fn a_caller_that_only_a_client_identified_is_not_anonymous() {
    let caller = caller_of(Some(orders_app()), None, &auth()).unwrap();

    assert!(!caller.anonymous);
}

#[test]
fn a_caller_that_only_a_user_identified_is_not_anonymous_even_where_the_user_has_no_attribute() {
    let caller = caller_of(None, Some(Attributes::default()), &auth()).unwrap();

    assert!(!caller.anonymous);
}

#[tokio::test]
async fn a_caller_holding_a_client_token_is_not_anonymous_whatever_the_client_id() {
    let caller = identify_caller(
        &listener("internal"),
        Some(&token("orders-app")),
        None,
        &auth(),
        now(),
    )
    .await
    .unwrap();

    assert!(!caller.anonymous);
}

#[tokio::test]
async fn a_caller_holding_a_user_token_alone_is_not_anonymous() {
    let caller = caller_on(
        &listener("anonymous"),
        None,
        Some(&token("orders-app")),
        &auth_with_users(user_auth()),
    )
    .await
    .unwrap();

    assert!(!caller.anonymous);
}

#[tokio::test]
async fn a_caller_the_tokenless_client_of_an_open_auth_stands_for_is_not_anonymous() {
    let caller = identify_caller(&listener("internal"), None, None, &open_auth(), now())
        .await
        .unwrap();

    assert!(!caller.anonymous);
}

#[test]
fn the_metadata_of_an_rpc_identifies_a_client_that_is_not_anonymous() {
    let caller = identify_client_caller(
        &listener("internal"),
        Some(&token("orders-app")),
        &auth(),
        now(),
    )
    .unwrap()
    .unwrap();

    assert!(!caller.anonymous);
}
