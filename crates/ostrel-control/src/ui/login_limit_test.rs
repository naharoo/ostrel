//! A source that sends refused sign-ins is limited, and one that signs in is not.

use axum::http::{Method, StatusCode};

use super::test_support::*;

/// A callback of a login begun in `browser`, with its state changed: an answer that does not match.
async fn mismatched(h: &Harness, browser: &mut Browser, forwarded: Option<&str>) -> Reply {
    h.issuer.sign_in_as(&operator());
    let started = browser.get(&h.app, "/ui/auth/login").await;
    let back = h.issuer.sign_in(started.location().unwrap());
    let path = back
        .strip_prefix(PUBLIC_URL)
        .unwrap()
        .replace("state=", "stat=");
    let headers: Vec<(&str, &str)> = forwarded
        .map(|client| ("x-forwarded-for", client))
        .into_iter()
        .collect();
    browser
        .send_with(&h.app, Method::GET, &path, &[], None, &headers)
        .await
}

#[tokio::test]
async fn a_source_may_send_its_burst_of_refused_sign_ins_and_is_told_to_wait_for_the_next() {
    let h = harness_limited(2, &[]).await;
    let _log = h.log.guard();

    let first = mismatched(&h, &mut Browser::default(), None).await;
    let second = mismatched(&h, &mut Browser::default(), None).await;
    let third = mismatched(&h, &mut Browser::default(), None).await;

    assert_eq!(
        [first.status, second.status, third.status],
        [
            StatusCode::SEE_OTHER,
            StatusCode::SEE_OTHER,
            StatusCode::TOO_MANY_REQUESTS
        ]
    );
    assert_eq!(third.header("retry-after"), Some("1"));
    assert!(
        third
            .body
            .contains("Too many refused sign-ins came from your address. Wait 1 s and try again."),
        "{}",
        third.body
    );
    assert_eq!(
        third.header("content-security-policy"),
        Some("default-src 'self'; frame-ancestors 'none'")
    );
    assert!(third.cookie(SESSION_COOKIE).is_none());
}

#[tokio::test]
async fn sign_ins_that_succeed_and_logins_that_only_expired_cost_nothing() {
    let h = harness_limited(1, &[]).await;
    let _log = h.log.guard();
    for _ in 0..3 {
        let callback = h.sign_in(&mut Browser::default(), operator(), None).await;
        assert_eq!(callback.status, StatusCode::SEE_OTHER);
        assert_eq!(callback.location(), Some("/ui/"));
    }
    let expired = Browser::default()
        .get(&h.app, "/ui/auth/callback?code=x&state=y")
        .await;
    assert_eq!(expired.location(), Some("/ui/signin?error=login_expired"));

    let first_refusal = mismatched(&h, &mut Browser::default(), None).await;

    assert_eq!(first_refusal.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn behind_a_trusted_proxy_the_limited_source_is_the_client_it_names() {
    let h = harness_limited(1, &["10.0.0.0/8"]).await;
    let _log = h.log.guard();

    let first = mismatched(&h, &mut Browser::default(), Some("203.0.113.9")).await;
    let second = mismatched(&h, &mut Browser::default(), Some("203.0.113.9")).await;
    let other = mismatched(&h, &mut Browser::default(), Some("203.0.113.10")).await;

    assert_eq!(
        [first.status, second.status, other.status],
        [
            StatusCode::SEE_OTHER,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SEE_OTHER
        ]
    );
}

#[tokio::test]
async fn a_refused_sign_in_is_audited_with_the_source_the_proxy_names() {
    let h = harness_limited(100, &["10.0.0.0/8"]).await;
    let guard = h.log.guard();
    h.issuer.sign_in_as(&without_role());
    let mut browser = Browser::default();
    let started = browser.get(&h.app, "/ui/auth/login").await;
    let back = h.issuer.sign_in(started.location().unwrap());
    let path = back.strip_prefix(PUBLIC_URL).unwrap();

    let reply = browser
        .send_with(
            &h.app,
            Method::GET,
            path,
            &[],
            None,
            &[("x-forwarded-for", "203.0.113.9")],
        )
        .await;

    drop(guard);
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("{log}"));
    assert!(line.contains("ip=203.0.113.9 "), "{line}");
}
