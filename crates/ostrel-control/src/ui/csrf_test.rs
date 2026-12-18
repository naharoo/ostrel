//! A request that changes state needs a token bound to the session and the origin of the control port.

use axum::http::{Method, StatusCode};

use super::test_support::*;

async fn signed_in(h: &Harness) -> (Browser, String) {
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, "/ui/").await.body);
    (browser, token)
}

fn denial(log: &str) -> &str {
    log.lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("no denial in {log}"))
}

#[tokio::test]
async fn a_logout_with_the_token_of_its_session_and_the_origin_of_the_control_port_ends_the_session()
 {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    let reply = browser
        .post_form(
            &h.app,
            "/ui/logout",
            Some(PUBLIC_URL),
            &[("csrf_token", &token)],
        )
        .await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location(), Some("/ui/signin"));
    assert!(browser.cookie(SESSION_COOKIE).is_none());
    let after = browser.get(&h.app, "/ui/").await;
    assert_eq!(after.location(), Some("/ui/signin?return=%2Fui%2F"));
}

#[tokio::test]
async fn the_token_may_come_in_a_header_as_htmx_sends_it() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    let reply = browser
        .send_with(
            &h.app,
            Method::POST,
            "/ui/logout",
            &[],
            Some(PUBLIC_URL),
            &[("x-csrf-token", &token)],
        )
        .await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert!(browser.cookie(SESSION_COOKIE).is_none());
}

#[tokio::test]
async fn a_post_without_the_token_is_refused_audited_and_changes_nothing() {
    let h = harness().await;
    let guard = h.log.guard();
    let (mut browser, _token) = signed_in(&h).await;

    let reply = browser
        .post_form(&h.app, "/ui/logout", Some(PUBLIC_URL), &[])
        .await;

    drop(guard);
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(
        browser.cookie(SESSION_COOKIE).is_some(),
        "a refused logout leaves the session"
    );
    let line = denial(&h.log.text()).to_owned();
    for expected in [
        "surface=ui ",
        "subject=ann ",
        "outcome=denied ",
        "csrf token",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

#[tokio::test]
async fn the_token_of_another_session_is_refused() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, _mine) = signed_in(&h).await;
    let (_other, theirs) = signed_in(&h).await;

    let reply = browser
        .post_form(
            &h.app,
            "/ui/logout",
            Some(PUBLIC_URL),
            &[("csrf_token", &theirs)],
        )
        .await;

    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn a_changed_or_empty_token_is_refused() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;
    let mut changed = token.clone();
    changed.pop();
    changed.push(if token.ends_with('A') { 'B' } else { 'A' });

    for bad in [changed.as_str(), "", "not-base64!!"] {
        let reply = browser
            .post_form(
                &h.app,
                "/ui/logout",
                Some(PUBLIC_URL),
                &[("csrf_token", bad)],
            )
            .await;

        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{bad:?}");
    }
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn a_valid_token_from_another_origin_or_from_none_is_refused() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    for origin in [
        None,
        Some("https://evil.example"),
        Some("http://ostrel.acme.example"),
        Some("https://ostrel.acme.example:8443"),
        Some("https://ostrel.acme.example.evil.example"),
        Some("null"),
    ] {
        let reply = browser
            .post_form(&h.app, "/ui/logout", origin, &[("csrf_token", &token)])
            .await;

        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{origin:?}");
    }
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn the_origin_refusal_is_audited_with_its_reason() {
    let h = harness().await;
    let guard = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    browser
        .post_form(
            &h.app,
            "/ui/logout",
            Some("https://evil.example"),
            &[("csrf_token", &token)],
        )
        .await;

    drop(guard);
    let log = h.log.text();
    let line = denial(&log);
    assert!(
        line.contains("subject=ann ") && line.contains("origin"),
        "{line}"
    );
}

#[tokio::test]
async fn a_logout_without_a_session_is_not_a_logout_and_asks_to_sign_in() {
    let h = harness().await;
    let _log = h.log.guard();

    let reply = Browser::default()
        .post_form(
            &h.app,
            "/ui/logout",
            Some(PUBLIC_URL),
            &[("csrf_token", "x")],
        )
        .await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location(), Some("/ui/signin"));
}

#[tokio::test]
async fn a_get_never_changes_state() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    let reply = browser
        .get(&h.app, &format!("/ui/logout?csrf_token={token}"))
        .await;

    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn every_page_carries_the_token_of_its_session_where_a_form_or_htmx_will_send_it() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, token) = signed_in(&h).await;

    let home = browser.get(&h.app, "/ui/").await;

    assert!(
        home.body
            .contains(&format!("hx-headers='{{\"X-CSRF-Token\": \"{token}\"}}'")),
        "{}",
        home.body
    );
    assert!(
        home.body
            .contains("<form class=\"menu-form\" method=\"post\" action=\"/ui/logout\">"),
        "{}",
        home.body
    );
}
