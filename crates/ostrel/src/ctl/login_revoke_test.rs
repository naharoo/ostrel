//! `ostrel ctl logout`: the refresh token is revoked at the issuer's `revocation_endpoint`, and whatever comes of
//! that the login is forgotten on this machine.

use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient};
use serde_json::json;

use super::*;

const CLIENT: &str = "ostrel-cli";

async fn issuer() -> FakeOidcIssuer {
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: CLIENT.to_owned(),
            client_secret: None,
            redirect_uri: "http://127.0.0.1/callback".to_owned(),
        },
        std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
    )
    .await;
    issuer.sign_in_as(&json!({"sub": "ann"}));
    issuer
}

fn logged_in(
    home: &tempfile::TempDir,
    server: &str,
    issuer: &str,
    refresh: Option<&str>,
) -> CredentialStore {
    let store = CredentialStore::in_environment(&environment(home.path(), None)).unwrap();
    store
        .put(
            server,
            &Credential {
                access: Token::new(ACCESS.to_owned()),
                expires_at_unix: Some(NOW_UNIX + 3600),
                issuer: issuer.to_owned(),
                refresh: refresh.map(|token| RefreshToken::new(token.to_owned())),
            },
        )
        .unwrap();
    store
}

async fn logout(control: &ScriptedControl, home: &tempfile::TempDir) -> Ran {
    ctl(
        &["--server", &control.url, "ctl", "logout"],
        &environment(home.path(), None),
    )
    .await
}

async fn control_naming(issuer: &str) -> ScriptedControl {
    control_of(issuer).await
}

#[tokio::test]
async fn logout_revokes_the_refresh_token_at_the_issuer_and_forgets_the_login() {
    let issuer = issuer().await;
    let control = control_naming(&issuer.issuer()).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(
        &home,
        &control.url,
        &issuer.issuer(),
        Some("fake-refresh-token"),
    );

    let ran = logout(&control, &home).await;

    assert_eq!(
        (ran.exit, ran.out.as_str(), ran.err.as_str()),
        (Exit::Ok, "", "")
    );
    let asked = issuer.revocation_requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].form["token"], "fake-refresh-token");
    assert_eq!(asked[0].form["token_type_hint"], "refresh_token");
    assert_eq!(asked[0].form["client_id"], CLIENT);
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_login_with_no_refresh_token_has_nothing_long_lived_to_revoke_and_asks_nobody() {
    let issuer = issuer().await;
    let control = control_naming(&issuer.issuer()).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, &issuer.issuer(), None);

    let ran = logout(&control, &home).await;

    assert_eq!(
        (ran.exit, ran.out.as_str(), ran.err.as_str()),
        (Exit::Ok, "", "")
    );
    assert_eq!(issuer.revocation_requests().len(), 0);
    assert_eq!(control.seen().len(), 0);
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_revocation_the_issuer_refuses_still_forgets_the_login_says_so_and_fails_the_command() {
    let issuer = issuer().await;
    issuer.refuse_next_revocation(503);
    let control = control_naming(&issuer.issuer()).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(
        &home,
        &control.url,
        &issuer.issuer(),
        Some("fake-refresh-token"),
    );

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        format!(
            "the login to `{}` was forgotten on this machine, but its refresh token was not revoked at the issuer (the issuer answered 503): it stays valid there until it expires or is revoked another way\n",
            control.url
        )
    );
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn an_issuer_that_cannot_be_reached_leaves_the_login_forgotten_and_says_so() {
    let control = control_naming("http://127.0.0.1:1").await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, "http://127.0.0.1:1", Some("r"));

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        format!(
            "the login to `{}` was forgotten on this machine, but its refresh token was not revoked at the issuer (the issuer at `http://127.0.0.1:1/.well-known/openid-configuration` cannot be reached): it stays valid there until it expires or is revoked another way\n",
            control.url
        )
    );
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_control_plane_that_cannot_say_who_the_issuer_is_leaves_the_login_forgotten_and_says_so()
{
    let control = ScriptedControl::start_by_path(|_url| {
        vec![(
            "/api/v1/login",
            Answer::problem(404, "{\"type\":\"urn:ostrel:control:not-found\",\"title\":\"Not found\",\"status\":404,\"detail\":\"this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`\"}"),
        )]
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, "https://idp.example", Some("r"));

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(ran.err.starts_with(&format!(
        "the login to `{}` was forgotten on this machine, but its refresh token was not revoked at the issuer (",
        control.url
    )), "{}", ran.err);
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn an_issuer_the_server_no_longer_names_is_not_sent_the_token_and_the_login_is_forgotten() {
    let issuer = issuer().await;
    let control = control_naming(&issuer.issuer()).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, "https://old-idp.example", Some("r"));

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert_eq!(
        ran.err,
        format!(
            "the login to `{}` was forgotten on this machine, but its refresh token was not revoked at the issuer (the server names `{}`, not `https://old-idp.example` that issued the login): it stays valid there until it expires or is revoked another way\n",
            control.url,
            issuer.issuer()
        )
    );
    assert_eq!(issuer.revocation_requests().len(), 0);
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn an_issuer_with_no_revocation_endpoint_is_said_to_have_none_and_the_login_is_forgotten() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!("{{\"issuer\":\"{url}\",\"token_endpoint\":\"{url}/token\"}}"),
        )]
    })
    .await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, &issuer.url, Some("r"));

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Ok);
    assert_eq!(ran.out, "");
    assert_eq!(
        ran.err,
        format!(
            "the issuer `{}` names no revocation endpoint: the login was forgotten on this machine and its refresh token stays valid there until it expires\n",
            issuer.url
        )
    );
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn a_revocation_endpoint_that_is_plain_http_to_another_machine_is_not_sent_the_token() {
    let issuer = ScriptedControl::start_with(|url| {
        vec![Answer::json(
            200,
            &format!(
                "{{\"issuer\":\"{url}\",\"token_endpoint\":\"{url}/token\",\"revocation_endpoint\":\"http://idp.example/revoke\"}}"
            ),
        )]
    })
    .await;
    let control = control_naming(&issuer.url).await;
    let home = tempfile::tempdir().unwrap();
    let store = logged_in(&home, &control.url, &issuer.url, Some("r"));

    let ran = logout(&control, &home).await;

    assert_eq!(ran.exit, Exit::Failed);
    assert!(
        ran.err
            .contains("the endpoint `http://idp.example/revoke` is not https"),
        "{}",
        ran.err
    );
    assert_eq!(issuer.seen().len(), 1);
    assert!(store.find(&control.url).unwrap().is_none());
}

#[tokio::test]
async fn the_refresh_token_is_never_in_what_logout_prints() {
    let issuer = issuer().await;
    issuer.refuse_next_revocation(500);
    let control = control_naming(&issuer.issuer()).await;
    let home = tempfile::tempdir().unwrap();
    logged_in(
        &home,
        &control.url,
        &issuer.issuer(),
        Some("secret-refresh-value"),
    );

    let ran = logout(&control, &home).await;

    assert!(!ran.err.contains("secret-refresh-value"), "{}", ran.err);
    assert!(!ran.err.contains(ACCESS), "{}", ran.err);
}
