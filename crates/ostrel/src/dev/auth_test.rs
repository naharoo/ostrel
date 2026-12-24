use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use ostrel_auth::cel::{Attributes, ClientIdentity};
use ostrel_auth::client::{
    AccessTokenError, AccessTokenSettingsError, AuthenticatedClient, OAuthError, TokenRequest,
};
use ostrel_auth::control::{ControlPrincipal, ControlRole};
use ostrel_auth::jwt::{JwsError, KeySelectionError};
use ostrel_auth::token_issuers::BearerToken;
use ostrel_config::ConfigDuration;

use super::*;
use crate::dev::settings::DevSettings;

fn client_config() -> ClientAuthConfig {
    DevSettings::built_in()
        .config
        .auth
        .client
        .expect("the dev client auth is configured")
}

fn open() -> ClientAuthentication {
    client_auth(&client_config(), "dev", Arc::new(|_throttled| {}))
        .expect("the dev client auth builds")
}

fn request_for(client_id: &str) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_id: Some(client_id.to_owned()),
        ..TokenRequest::default()
    }
}

#[tokio::test]
async fn the_limits_of_the_dev_client_auth_tell_the_observer_the_client_they_refuse() {
    let told = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&told);
    let dev = client_auth(
        &client_config(),
        "dev",
        Arc::new(move |throttled| sink.lock().unwrap().push(format!("{throttled:?}"))),
    )
    .expect("the dev client auth builds");
    let now = SystemTime::now();
    let burst = client_config().token_burst;

    for _ in 0..burst {
        dev.auth
            .issue_token(&request_for("noisy"), &dev.limits, now)
            .await
            .expect("a request within the burst is granted");
    }
    dev.auth
        .issue_token(&request_for("noisy"), &dev.limits, now)
        .await
        .expect_err("the request past the burst is refused");

    assert_eq!(*told.lock().unwrap(), ["Client(\"noisy\")"]);
}

#[tokio::test]
async fn the_dev_client_auth_issues_a_token_to_any_client_id_and_validates_it() {
    let dev = open();
    let now = SystemTime::now();

    let issued = dev
        .auth
        .issue_token(&request_for("never-registered"), &dev.limits, now)
        .await
        .expect("any client_id obtains a token");

    assert_eq!(
        dev.auth.validate_access_token(issued.token.expose(), now),
        Ok(AuthenticatedClient {
            identity: ClientIdentity {
                id: "never-registered".to_owned(),
                labels: BTreeMap::new(),
            },
            expires_at: issued.expires_at,
        })
    );
}

#[tokio::test]
async fn the_dev_client_auth_still_refuses_a_request_that_names_no_client() {
    let dev = open();
    let request = TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        ..TokenRequest::default()
    };

    let refused = dev
        .auth
        .issue_token(&request, &dev.limits, SystemTime::now())
        .await
        .expect_err("a request with no client_id is refused");

    assert_eq!(refused.oauth_error(), OAuthError::InvalidRequest);
}

#[test]
fn the_dev_client_auth_admits_a_caller_with_no_token_as_the_client_dev() {
    let now = SystemTime::now();

    let admitted = open().auth.tokenless_client(now);

    assert_eq!(
        admitted.map(|client| client.identity.id),
        Some("dev".to_owned())
    );
}

#[tokio::test]
async fn the_dev_client_auth_issues_tokens_for_the_lifetime_the_config_sets() {
    let mut config = client_config();
    config.token_ttl = ConfigDuration::from_mins(5);
    let dev =
        client_auth(&config, "dev", Arc::new(|_throttled| {})).expect("the dev client auth builds");

    let issued = dev
        .auth
        .issue_token(&request_for("short-lived"), &dev.limits, SystemTime::now())
        .await
        .expect("any client_id obtains a token");

    assert_eq!(issued.expires_in, Duration::from_mins(5));
}

#[test]
fn every_start_signs_with_a_key_of_its_own() {
    assert_ne!(open().auth.jwks(), open().auth.jwks());
}

#[tokio::test]
async fn a_token_of_another_start_is_refused() {
    let (first, second) = (open(), open());
    let now = SystemTime::now();
    let issued = first
        .auth
        .issue_token(&request_for("intruder"), &first.limits, now)
        .await
        .expect("any client_id obtains a token");
    let kid = first.auth.jwks()["keys"][0]["kid"]
        .as_str()
        .expect("a key has a kid")
        .to_owned();

    assert_eq!(
        second
            .auth
            .validate_access_token(issued.token.expose(), now),
        Err(AccessTokenError::Jws(JwsError::KeySelection(
            KeySelectionError::UnknownKey { kid: Some(kid) }
        )))
    );
}

#[test]
fn a_token_lifetime_the_token_settings_refuse_makes_the_dev_client_auth_unavailable() {
    let mut config = client_config();
    config.token_ttl = ConfigDuration::from_millis(0);

    let unavailable = client_auth(&config, "dev", Arc::new(|_throttled| {})).err();

    assert_eq!(
        unavailable,
        Some(DevAuthUnavailable::Settings(
            AccessTokenSettingsError::ZeroTokenTtl
        ))
    );
    assert_eq!(
        unavailable.map(|error| error.to_string()),
        Some("auth.client: auth.client.token_ttl must be greater than zero".to_owned())
    );
}

#[tokio::test]
async fn the_dev_control_auth_makes_an_admin_named_dev_of_any_bearer_token() {
    let principal = control_auth()
        .authenticate(&BearerToken::new("whatever".to_owned()), SystemTime::now())
        .await;

    assert_eq!(
        principal,
        Ok(ControlPrincipal {
            subject: "dev".to_owned(),
            control: Attributes::default(),
            role: Some(ControlRole::Admin),
        })
    );
}

#[tokio::test]
async fn the_dev_user_auth_reads_a_token_nobody_signed_as_the_user_its_sub_names() {
    let unsigned = BearerToken::new(
        "eyJhbGciOiJub25lIn0.eyJpc3MiOiJodHRwczovL2lkcC5hY21lLmNvbSIsInN1YiI6ImFubiJ9.".to_owned(),
    );

    let attributes = user_auth(None)
        .attributes(&unsigned, SystemTime::now())
        .await;

    assert_eq!(
        attributes.map(|attributes| attributes.get("subject").cloned()),
        Ok(Some(ostrel_auth::cel::AttributeValue::String(
            "ann".to_owned()
        )))
    );
}
