//! What the review of the UI's login and session found: the callback path, secrets in `Debug`, a session whose
//! issuer left the config, the trace of the UI's own audit records and signing out without a role.

use axum::http::{Method, StatusCode};
use ostrel_config::{CelExpression, ControlRoles};

use super::test_support::*;
use super::{SignInParams, UiAccess};

fn refused(path: &str) -> bool {
    let mut params = sign_in_params("https://login.acme.example");
    path.clone_into(&mut params.redirect_path);
    UiAccess::sign_in(params).is_err()
}

#[test]
fn a_callback_path_that_a_page_serves_or_that_is_a_route_pattern_is_refused_not_a_panic() {
    for path in [
        "/ui/calls",
        "/ui/contracts/check",
        "/ui/",
        "/ui/signin",
        "/ui/{id}",
        "/ui/a*",
        "/ui/assets/x",
        "/elsewhere",
    ] {
        assert!(refused(path), "{path}");
    }
    assert!(!refused("/ui/auth/callback"));
}

#[test]
fn the_secrets_of_a_login_are_not_in_the_debug_output_of_the_types_that_hold_them() {
    let params: SignInParams = sign_in_params("https://login.acme.example");

    let shown = format!("{params:?}");

    assert!(!shown.contains(CLIENT_SECRET), "{shown}");
    assert!(shown.contains(CLIENT_ID), "{shown}");
}

#[tokio::test]
async fn a_session_whose_issuer_is_no_longer_the_one_the_ui_signs_in_with_ends() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let moved = h.app_signing_in_at("https://another-login.acme.example");

    let before = browser.get(&h.app, "/ui/").await;
    let after = browser.get(&moved, "/ui/").await;

    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(after.status, StatusCode::SEE_OTHER);
    assert!(
        after
            .location()
            .is_some_and(|to| to.starts_with("/ui/signin")),
        "{:?}",
        after.location()
    );
    assert!(
        browser.cookie(SESSION_COOKIE).is_none(),
        "the cookie is cleared"
    );
}

#[tokio::test]
async fn the_audit_records_of_the_ui_carry_the_trace_of_the_request() {
    let h = harness().await;
    let guard = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;

    browser
        .send_with(
            &h.app,
            Method::POST,
            "/ui/logout",
            &[],
            Some(PUBLIC_URL),
            &[(
                "traceparent",
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            )],
        )
        .await;

    drop(guard);
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("no denial in {log}"));
    assert!(
        line.contains("trace_id=4bf92f3577b34da6a3ce929d0e0e4736 span_id=00f067aa0ba902b7"),
        "{line}"
    );
}

#[tokio::test]
async fn a_person_whose_role_was_removed_can_still_sign_out() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, "/ui/").await.body);
    let nobody = h.app_with_roles(&ControlRoles {
        viewer: None,
        operator: None,
        admin: Some(CelExpression::new("false")),
    });

    let page = browser.get(&nobody, "/ui/").await;
    let out = browser
        .post_form(
            &nobody,
            "/ui/logout",
            Some(PUBLIC_URL),
            &[("csrf_token", &token)],
        )
        .await;

    assert_eq!(page.status, StatusCode::FORBIDDEN);
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert_eq!(out.location(), Some("/ui/signin"));
    assert!(browser.cookie(SESSION_COOKIE).is_none());
}

#[tokio::test]
async fn a_person_without_a_role_who_signs_out_without_the_token_is_refused_and_keeps_the_cookie() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let nobody = h.app_with_roles(&ControlRoles {
        viewer: None,
        operator: None,
        admin: Some(CelExpression::new("false")),
    });

    let out = browser
        .post_form(&nobody, "/ui/logout", Some(PUBLIC_URL), &[])
        .await;

    assert_eq!(out.status, StatusCode::FORBIDDEN);
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}
