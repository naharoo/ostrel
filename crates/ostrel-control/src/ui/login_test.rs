//! The sign-in page, the code flow with the fake issuer, and every way a callback is refused.

use axum::http::StatusCode;
use ostrel_auth::control::code_challenge;
use serde_json::json;

use super::test_support::*;

const SIGNIN_ERROR: &str = "/ui/signin?error=";

#[tokio::test]
async fn the_sign_in_page_offers_one_button_to_the_issuer_and_names_the_cluster() {
    let h = harness().await;
    let _log = h.log.guard();

    let page = Browser::default().get(&h.app, "/ui/signin").await;

    assert_eq!(page.status, StatusCode::OK);
    let host = h.issuer.issuer().replace("http://", "");
    assert!(
        page.body
            .contains(&format!("Sign in to <span class=\"mono\">{CLUSTER}</span>")),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains(&format!("<span>Sign in with {host}</span>")),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("href=\"/ui/auth/login\""),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("<code class=\"mono\">ostrel ctl login</code>"),
        "{}",
        page.body
    );
    assert_no_inline_code_and_no_series(&page.body, "the sign-in page");
}

#[tokio::test]
async fn the_sign_in_page_holds_no_field_no_form_no_node_and_no_version() {
    let h = harness().await;
    let _log = h.log.guard();

    let page = Browser::default().get(&h.app, "/ui/signin").await;

    let (before, after) = page
        .body
        .split_once("<svg width=\"0\"")
        .expect("the page carries the icon sprite");
    let (_sprite, after) = after.split_once("</svg>\n").expect("the sprite ends");
    let shown = format!("{before}{after}");
    let lower = shown.to_ascii_lowercase();
    for forbidden in [
        "<input",
        "<textarea",
        "<select",
        "<form",
        "password",
        "node",
        "version",
    ] {
        assert!(
            !lower.contains(forbidden),
            "the sign-in page holds `{forbidden}`"
        );
    }
    assert!(!page.body.contains(env!("CARGO_PKG_VERSION")));
}

#[tokio::test]
async fn the_sign_in_page_tells_why_the_last_attempt_failed_in_the_words_of_each_cause() {
    let h = harness().await;
    let _log = h.log.guard();
    let causes = [
        (
            "issuer_refused",
            "The identity provider refused the sign-in.",
        ),
        (
            "mismatch",
            "The response of the identity provider did not match this sign-in, so it was not accepted. Try again.",
        ),
        ("session_ended", "Your session ended. Sign in again."),
        (
            "login_expired",
            "The sign-in took too long, or it was begun in another browser. Try again.",
        ),
        (
            "issuer_unavailable",
            "The identity provider cannot be reached right now. Try again in a moment.",
        ),
    ];

    for (cause, sentence) in causes {
        let page = Browser::default()
            .get(&h.app, &format!("/ui/signin?error={cause}"))
            .await;

        assert_eq!(page.status, StatusCode::OK, "{cause}");
        assert!(
            page.body.contains(&format!(
                "<p class=\"callout callout-bad\" role=\"alert\">{sentence}</p>"
            )),
            "{cause}: {}",
            page.body
        );
        for (other, other_sentence) in causes {
            assert_eq!(
                page.body.contains(other_sentence),
                other == cause,
                "{cause} / {other}"
            );
        }
    }
}

#[tokio::test]
async fn a_cause_the_page_does_not_know_shows_no_failure_and_is_never_echoed() {
    let h = harness().await;
    let _log = h.log.guard();

    let page = Browser::default()
        .get(
            &h.app,
            "/ui/signin?error=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        )
        .await;

    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("callout-bad"), "{}", page.body);
    assert!(!page.body.contains("alert(1)"), "{}", page.body);
}

#[tokio::test]
async fn the_button_carries_the_place_to_return_to_only_when_it_is_a_path_of_the_ui() {
    let h = harness().await;
    let _log = h.log.guard();

    let kept = Browser::default()
        .get(&h.app, "/ui/signin?return=%2Fui%2Fcalls%3Fstate%3DRUNNING")
        .await;
    let dropped = Browser::default()
        .get(&h.app, "/ui/signin?return=https%3A%2F%2Fevil.example%2F")
        .await;

    assert!(
        kept.body
            .contains("href=\"/ui/auth/login?return=%2Fui%2Fcalls%3Fstate%3DRUNNING\""),
        "{}",
        kept.body
    );
    assert!(
        dropped.body.contains("href=\"/ui/auth/login\""),
        "{}",
        dropped.body
    );
    assert!(!dropped.body.contains("evil.example"), "{}", dropped.body);
}

#[tokio::test]
async fn starting_the_login_sends_the_browser_to_the_issuer_with_pkce_state_and_nonce() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();

    let started = browser
        .get(&h.app, "/ui/auth/login?return=%2Fui%2Fcalls")
        .await;
    h.issuer.sign_in_as(&operator());
    h.issuer.sign_in(started.location().unwrap());

    assert_eq!(started.status, StatusCode::SEE_OTHER);
    assert!(
        started
            .location()
            .unwrap()
            .starts_with(&format!("{}/authorize?", h.issuer.issuer()))
    );
    let asked = &h.issuer.authorization_requests()[0].query;
    assert_eq!(asked["response_type"], "code");
    assert_eq!(asked["client_id"], CLIENT_ID);
    assert_eq!(
        asked["redirect_uri"],
        format!("{PUBLIC_URL}{CALLBACK_PATH}")
    );
    assert_eq!(asked["scope"], "openid email groups");
    assert_eq!(asked["code_challenge_method"], "S256");
    for name in ["state", "nonce", "code_challenge"] {
        assert!(!asked[name].is_empty(), "{name}");
    }
    assert_eq!(asked.len(), 8, "{asked:?}");
}

#[tokio::test]
async fn the_login_in_progress_is_kept_in_one_cookie_that_the_script_cannot_read_and_that_ends_in_ten_minutes()
 {
    let h = harness().await;
    let _log = h.log.guard();

    let started = Browser::default().get(&h.app, "/ui/auth/login").await;

    let cookies = started.cookies();
    assert_eq!(cookies.len(), 1, "{cookies:?}");
    assert_eq!(cookies[0].name, LOGIN_COOKIE);
    assert_eq!(
        cookies[0].attributes,
        "Path=/; Max-Age=600; HttpOnly; Secure; SameSite=Lax"
    );
}

#[tokio::test]
async fn a_person_who_signs_in_gets_a_session_and_returns_where_they_were_going() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();

    let callback = h
        .sign_in(&mut browser, operator(), Some("/ui/calls?state=RUNNING"))
        .await;

    assert_eq!(callback.status, StatusCode::SEE_OTHER, "{}", callback.body);
    assert_eq!(callback.location(), Some("/ui/calls?state=RUNNING"));
    let session = callback
        .cookie(SESSION_COOKIE)
        .expect("the callback sets the session");
    assert_eq!(
        session.attributes,
        "Path=/; Max-Age=28800; HttpOnly; Secure; SameSite=Lax"
    );
    let ended = callback
        .cookie(LOGIN_COOKIE)
        .expect("the callback ends the login");
    assert_eq!(
        (ended.value.as_str(), ended.attributes.as_str()),
        ("", "Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax")
    );
    assert_eq!(callback.cookies().len(), 2);
    assert!(browser.cookie(LOGIN_COOKIE).is_none());
}

#[tokio::test]
async fn the_code_is_exchanged_as_a_confidential_client_with_the_verifier_of_the_challenge() {
    let h = harness().await;
    let _log = h.log.guard();

    h.sign_in(&mut Browser::default(), operator(), None).await;

    let tokens = h.issuer.token_requests();
    assert_eq!(tokens.len(), 1);
    let form = &tokens[0].form;
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["redirect_uri"], format!("{PUBLIC_URL}{CALLBACK_PATH}"));
    assert_eq!(
        h.issuer.authorization_requests()[0].query["code_challenge"],
        code_challenge(&form["code_verifier"])
    );
}

#[tokio::test]
async fn a_login_is_audited_with_the_surface_ui_and_the_subject() {
    let h = harness().await;
    let guard = h.log.guard();

    h.sign_in(&mut Browser::default(), operator(), None).await;

    drop(guard);
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.login"))
        .unwrap_or_else(|| panic!("no login record in {log}"));
    for expected in ["surface=ui ", "subject=ann ", "outcome=accepted "] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

#[tokio::test]
async fn the_page_after_a_login_names_the_person_and_the_role_the_attributes_give() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;

    let home = browser.get(&h.app, "/ui/").await;

    assert_eq!(home.status, StatusCode::OK, "{}", home.body);
    assert!(home.body.contains("<strong>ann</strong>"), "{}", home.body);
    assert!(
        home.body
            .contains("<span class=\"user-role\">operator</span>"),
        "{}",
        home.body
    );
}

#[tokio::test]
async fn each_role_is_shown_for_the_attributes_that_give_it() {
    let h = harness().await;
    let _log = h.log.guard();
    for (claims, role) in [
        (viewer(), "viewer"),
        (operator(), "operator"),
        (admin(), "admin"),
    ] {
        let mut browser = Browser::default();
        h.sign_in(&mut browser, claims, None).await;

        let home = browser.get(&h.app, "/ui/").await;

        assert!(
            home.body
                .contains(&format!("<span class=\"user-role\">{role}</span>")),
            "{role}: {}",
            home.body
        );
    }
}

fn error_of(location: &str) -> String {
    location
        .strip_prefix(SIGNIN_ERROR)
        .unwrap_or_else(|| panic!("not a sign-in refusal: {location}"))
        .to_owned()
}

async fn refused_with(h: &Harness, browser: &mut Browser, callback: &str) -> Reply {
    let reply = browser.get(&h.app, callback).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert!(
        reply.cookie(SESSION_COOKIE).is_none(),
        "a refused callback must not set a session"
    );
    assert!(browser.cookie(SESSION_COOKIE).is_none());
    assert!(
        browser.cookie(LOGIN_COOKIE).is_none(),
        "the login is over, whatever its end"
    );
    reply
}

/// Begins a login and hands back the browser and the address the issuer sends it to.
async fn begun(h: &Harness, claims: serde_json::Value) -> (Browser, String) {
    h.issuer.sign_in_as(&claims);
    let mut browser = Browser::default();
    let started = browser.get(&h.app, "/ui/auth/login").await;
    let back = h.issuer.sign_in(started.location().unwrap());
    (browser, back.strip_prefix(PUBLIC_URL).unwrap().to_owned())
}

#[tokio::test]
async fn a_callback_with_the_state_of_another_login_is_a_mismatch() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, _mine) = begun(&h, operator()).await;
    let (_other, theirs) = begun(&h, operator()).await;

    let reply = refused_with(&h, &mut browser, &theirs).await;

    assert_eq!(error_of(reply.location().unwrap()), "mismatch");
    assert!(
        h.issuer.token_requests().is_empty(),
        "a code is never exchanged for a state that does not match"
    );
}

#[tokio::test]
async fn a_callback_with_no_state_or_a_changed_state_is_a_mismatch() {
    let h = harness().await;
    let _log = h.log.guard();
    for tamper in [
        |back: &str| back.replace("state=", "stat="),
        |back: &str| format!("{back}x"),
    ] {
        let (mut browser, back) = begun(&h, operator()).await;

        let reply = refused_with(&h, &mut browser, &tamper(&back)).await;

        assert_eq!(error_of(reply.location().unwrap()), "mismatch");
    }
}

#[tokio::test]
async fn a_code_that_was_already_used_is_refused_by_the_issuer_and_gives_no_session() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, back) = begun(&h, operator()).await;
    let pending = browser.cookie(LOGIN_COOKIE).unwrap().to_owned();
    let first = browser.get(&h.app, &back).await;
    assert_eq!(first.location(), Some("/ui/"));
    let mut replaying = Browser::default();
    replaying.hold(LOGIN_COOKIE, &pending);

    let reply = refused_with(&h, &mut replaying, &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "issuer_refused");
    assert_eq!(h.issuer.token_requests().len(), 2);
}

#[tokio::test]
async fn an_id_token_with_another_nonce_or_none_is_a_mismatch() {
    let h = harness().await;
    let _log = h.log.guard();
    for nonce in [Some("forged"), None] {
        h.issuer.issue_nonce(nonce);
        let (mut browser, back) = begun(&h, operator()).await;

        let reply = refused_with(&h, &mut browser, &back).await;

        assert_eq!(error_of(reply.location().unwrap()), "mismatch", "{nonce:?}");
    }
}

#[tokio::test]
async fn an_id_token_for_another_audience_is_a_mismatch() {
    let h = harness().await;
    let _log = h.log.guard();
    h.issuer.issue_for_audience("another-client");
    let (mut browser, back) = begun(&h, operator()).await;

    let reply = refused_with(&h, &mut browser, &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "mismatch");
}

#[tokio::test]
async fn an_expired_id_token_is_a_mismatch() {
    let h = harness().await;
    let _log = h.log.guard();
    h.issuer
        .set_now(h.clock.wall()() - std::time::Duration::from_hours(1));
    let (mut browser, back) = begun(&h, operator()).await;

    let reply = refused_with(&h, &mut browser, &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "mismatch");
}

#[tokio::test]
async fn an_error_of_the_issuer_with_the_state_of_the_login_is_the_issuers_refusal() {
    let h = harness().await;
    let _log = h.log.guard();
    h.issuer.sign_in_nobody();
    let mut browser = Browser::default();
    let started = browser.get(&h.app, "/ui/auth/login").await;
    let back = h.issuer.sign_in(started.location().unwrap());
    assert!(back.contains("error=access_denied"), "{back}");

    let reply = refused_with(&h, &mut browser, back.strip_prefix(PUBLIC_URL).unwrap()).await;

    assert_eq!(error_of(reply.location().unwrap()), "issuer_refused");
}

#[tokio::test]
async fn the_issuer_refusing_the_exchange_is_the_issuers_refusal_and_nothing_is_kept() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, back) = begun(&h, operator()).await;
    h.issuer
        .refuse_next_token_request("temporarily_unavailable");

    let reply = refused_with(&h, &mut browser, &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "issuer_refused");
}

#[tokio::test]
async fn a_callback_with_no_login_in_progress_says_the_login_expired() {
    let h = harness().await;
    let _log = h.log.guard();
    let (_other, back) = begun(&h, operator()).await;

    let reply = refused_with(&h, &mut Browser::default(), &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "login_expired");
}

#[tokio::test]
async fn a_login_ends_ten_minutes_after_it_began() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, back) = begun(&h, operator()).await;
    h.clock.advance(std::time::Duration::from_mins(10));

    let reply = refused_with(&h, &mut browser, &back).await;

    assert_eq!(error_of(reply.location().unwrap()), "login_expired");
}

#[tokio::test]
async fn a_login_nine_minutes_and_fifty_nine_seconds_old_still_completes() {
    let h = harness().await;
    let _log = h.log.guard();
    let (mut browser, back) = begun(&h, operator()).await;
    h.clock.advance(std::time::Duration::from_secs(599));
    h.issuer.set_now(h.clock.wall()());

    let reply = browser.get(&h.app, &back).await;

    assert_eq!(reply.location(), Some("/ui/"), "{}", reply.body);
}

#[tokio::test]
async fn a_return_path_outside_the_ui_is_never_followed() {
    let h = harness().await;
    let _log = h.log.guard();
    for outside in [
        "https://evil.example/",
        "//evil.example/ui/",
        "/api/v1/me",
        "/ui/../api/v1/me",
    ] {
        let mut browser = Browser::default();

        let callback = h.sign_in(&mut browser, operator(), Some(outside)).await;

        assert_eq!(callback.location(), Some("/ui/"), "{outside}");
    }
}

#[tokio::test]
async fn an_issuer_that_is_neither_https_nor_this_machine_is_never_asked() {
    let h = harness_with(|params| params.issuer_url = "http://login.acme.example".to_owned()).await;
    let _log = h.log.guard();

    let started = Browser::default().get(&h.app, "/ui/auth/login").await;

    assert_eq!(started.status, StatusCode::SEE_OTHER);
    assert_eq!(error_of(started.location().unwrap()), "issuer_unavailable");
    assert_eq!(started.cookies(), Vec::new());
}

#[tokio::test]
async fn a_person_whose_attributes_give_no_role_gets_the_page_that_says_so_and_no_session() {
    let h = harness().await;
    let guard = h.log.guard();
    let mut browser = Browser::default();

    let callback = h.sign_in(&mut browser, without_role(), None).await;

    drop(guard);
    assert_eq!(callback.status, StatusCode::FORBIDDEN);
    assert!(
        callback
            .body
            .contains("sam holds no role on this control plane."),
        "{}",
        callback.body
    );
    assert!(callback.cookie(SESSION_COOKIE).is_none());
    assert!(browser.cookie(SESSION_COOKIE).is_none());
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("no denial in {log}"));
    for expected in ["surface=ui ", "subject=sam ", "outcome=denied "] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    assert!(!log.contains("action=control.login"), "{log}");
    assert_no_inline_code_and_no_series(&callback.body, "the no-role page");
}

#[tokio::test]
async fn a_login_whose_attributes_do_not_fit_in_a_cookie_is_refused_with_a_page_saying_so() {
    let h = harness().await;
    let guard = h.log.guard();
    let mut browser = Browser::default();
    let huge = json!({"sub": "big", "email": "b@acme.example", "groups": ["ostrel-admins", "g".repeat(5000)]});

    let callback = h.sign_in(&mut browser, huge, None).await;

    drop(guard);
    assert_eq!(callback.status, StatusCode::BAD_REQUEST);
    assert!(
        callback
            .body
            .contains("carries more than a session can hold"),
        "{}",
        callback.body
    );
    assert!(browser.cookie(SESSION_COOKIE).is_none());
    assert!(
        h.log.text().contains("action=control.denied"),
        "{}",
        h.log.text()
    );
}
