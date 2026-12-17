//! `ostrel dev`: no sign-in, every request is the admin `dev`, the browser protections stay.

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use ostrel_auth::control::{ControlAuth, SessionKey};

use super::test_support::*;
use crate::ui::{UiAccess, UiParts, router};

const ORIGIN: &str = "http://127.0.0.1:7790";
const HOST: &str = "127.0.0.1:7790";
const DEV_SESSION: &str = "ostrel_session";

fn dev_app(clock: &Clock) -> Router {
    router(UiParts {
        auth: Arc::new(ControlAuth::open_to_anyone()),
        key: SessionKey::random().unwrap(),
        access: UiAccess::dev(vec![ORIGIN.to_owned()], vec![HOST.to_owned()]),
        cluster_name: CLUSTER.to_owned(),
        now: clock.wall(),
        audit: audit_log(clock),
        source: crate::admin_api::test_support::source(1_000, &[]),
        admin: crate::admin_api::test_support::app_over(
            crate::admin_api::test_support::unreachable_reads(),
        ),
    })
}

fn local() -> Browser {
    Browser::on(HOST)
}

#[tokio::test]
async fn a_dev_node_serves_the_ui_to_the_admin_dev_with_no_sign_in() {
    let clock = Clock::new();
    let app = dev_app(&clock);
    let mut browser = local();

    let home = browser.get(&app, "/ui/").await;

    assert_eq!(home.status, StatusCode::OK, "{}", home.body);
    assert!(home.body.contains("<strong>dev</strong>"), "{}", home.body);
    assert!(
        home.body.contains("<span class=\"user-role\">admin</span>"),
        "{}",
        home.body
    );
    let session = home
        .cookie(DEV_SESSION)
        .expect("a first visit starts a session");
    assert_eq!(
        session.attributes,
        "Path=/; Max-Age=28800; HttpOnly; SameSite=Lax"
    );
}

#[tokio::test]
async fn a_dev_session_goes_on_with_the_cookie_it_was_given() {
    let clock = Clock::new();
    let app = dev_app(&clock);
    let mut browser = local();
    browser.get(&app, "/ui/").await;

    let again = browser.get(&app, "/ui/").await;

    assert_eq!(again.status, StatusCode::OK);
    assert!(
        again.cookies().is_empty(),
        "a session that lasts is not set again"
    );
}

#[tokio::test]
async fn a_dev_cookie_of_another_run_is_replaced_not_refused() {
    let clock = Clock::new();
    let first = dev_app(&clock);
    let mut browser = local();
    browser.get(&first, "/ui/").await;

    let second = dev_app(&clock);
    let reply = browser.get(&second, "/ui/").await;

    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.cookie(DEV_SESSION).is_some());
}

#[tokio::test]
async fn a_dev_node_has_no_sign_in_page_and_no_login() {
    let clock = Clock::new();
    let app = dev_app(&clock);
    let mut browser = local();

    let signin = browser.get(&app, "/ui/signin").await;
    let login = browser.get(&app, "/ui/auth/login").await;

    assert_eq!(signin.status, StatusCode::SEE_OTHER);
    assert_eq!(signin.location(), Some("/ui/"));
    assert_eq!(login.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_dev_node_answers_only_the_hosts_of_its_own_address() {
    let clock = Clock::new();
    let app = dev_app(&clock);

    for host in [
        "evil.example",
        "evil.example:7790",
        "127.0.0.1",
        "127.0.0.1:7791",
    ] {
        let mut browser = Browser::on(host);

        let reply = browser.get(&app, "/ui/").await;

        assert_eq!(reply.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
        assert!(reply.cookies().is_empty(), "{host}");
        assert!(
            !reply.body.contains("dev"),
            "{host}: nothing of the node is shown to a host it does not answer"
        );
    }
}

#[tokio::test]
async fn a_dev_node_still_asks_for_the_token_and_the_origin_of_a_post() {
    let clock = Clock::new();
    let app = dev_app(&clock);
    let mut browser = local();
    let token = csrf_token_of(&browser.get(&app, "/ui/").await.body);

    let no_token = browser
        .post_form(&app, "/ui/logout", Some(ORIGIN), &[])
        .await;
    let foreign = browser
        .post_form(
            &app,
            "/ui/logout",
            Some("http://evil.example"),
            &[("csrf_token", &token)],
        )
        .await;
    let none = browser
        .post_form(&app, "/ui/logout", None, &[("csrf_token", &token)])
        .await;
    let right = browser
        .post_form(&app, "/ui/logout", Some(ORIGIN), &[("csrf_token", &token)])
        .await;

    assert_eq!(no_token.status, StatusCode::FORBIDDEN);
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(none.status, StatusCode::FORBIDDEN);
    assert_eq!(right.status, StatusCode::SEE_OTHER);
    assert_eq!(right.location(), Some("/ui/"));
}

#[tokio::test]
async fn the_dev_pages_carry_the_headers_too() {
    let clock = Clock::new();
    let app = dev_app(&clock);

    let reply = local().get(&app, "/ui/").await;

    assert_eq!(
        reply.header("content-security-policy"),
        Some("default-src 'self'; frame-ancestors 'none'")
    );
}
