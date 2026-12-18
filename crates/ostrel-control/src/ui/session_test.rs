//! What the UI does with the cookie it is given, page after page.

use std::time::Duration;

use axum::http::StatusCode;
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::SessionKey;
use ostrel_config::CelExpression;
use ostrel_config::ControlRoles;

use super::test_support::*;

async fn signed_in(h: &Harness) -> Browser {
    let mut browser = Browser::default();
    h.sign_in(&mut browser, operator(), None).await;
    browser
}

fn cleared(reply: &Reply) -> bool {
    reply.cookie(SESSION_COOKIE).is_some_and(|cookie| {
        cookie.value.is_empty()
            && cookie.attributes == "Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax"
    })
}

#[tokio::test]
async fn a_page_without_a_session_sends_the_browser_to_sign_in_and_back() {
    let h = harness().await;
    let _log = h.log.guard();

    let reply = Browser::default()
        .get(&h.app, "/ui/calls?state=RUNNING")
        .await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(
        reply.location(),
        Some("/ui/signin?return=%2Fui%2Fcalls%3Fstate%3DRUNNING")
    );
    assert_eq!(reply.cookies(), Vec::new());
}

#[tokio::test]
async fn the_home_page_asks_to_come_back_to_the_home_page() {
    let h = harness().await;
    let _log = h.log.guard();

    let reply = Browser::default().get(&h.app, "/ui/").await;

    assert_eq!(reply.location(), Some("/ui/signin?return=%2Fui%2F"));
}

#[tokio::test]
async fn a_cookie_with_a_changed_character_is_refused_and_ended() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = signed_in(&h).await;
    let value = browser.cookie(SESSION_COOKIE).unwrap().to_owned();
    let middle = value.len() / 2;
    let mut bytes = value.into_bytes();
    bytes[middle] = if bytes[middle] == b'A' { b'B' } else { b'A' };
    browser.hold(SESSION_COOKIE, &String::from_utf8(bytes).unwrap());

    let reply = browser.get(&h.app, "/ui/").await;

    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location(), Some("/ui/signin?return=%2Fui%2F"));
    assert!(cleared(&reply), "{:?}", reply.cookies());
}

#[tokio::test]
async fn a_cookie_made_with_another_key_is_refused_and_ended() {
    let h = harness().await;
    let _log = h.log.guard();
    let foreign = SessionKey::from_secret(&[7; 32]).unwrap();
    let session = foreign
        .begin(
            "ann",
            "x",
            Attributes::default(),
            h.clock.wall()(),
            Duration::from_hours(8),
        )
        .unwrap();
    let mut browser = Browser::default();
    browser.hold(SESSION_COOKIE, &foreign.seal(&session).unwrap());

    let reply = browser.get(&h.app, "/ui/").await;

    assert_eq!(reply.location(), Some("/ui/signin?return=%2Fui%2F"));
    assert!(cleared(&reply));
}

#[tokio::test]
async fn a_cookie_that_is_not_a_session_at_all_is_refused_and_ended() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    browser.hold(SESSION_COOKIE, "garbage");

    let reply = browser.get(&h.app, "/ui/").await;

    assert_eq!(reply.location(), Some("/ui/signin?return=%2Fui%2F"));
    assert!(cleared(&reply));
}

#[tokio::test]
async fn a_session_ends_when_its_time_to_live_is_over_and_says_so() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = signed_in(&h).await;

    h.clock
        .advance(Duration::from_hours(8) - Duration::from_secs(1));
    let before = browser.get(&h.app, "/ui/").await;
    h.clock.advance(Duration::from_secs(1));
    let after = browser.get(&h.app, "/ui/").await;

    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(after.status, StatusCode::SEE_OTHER);
    assert_eq!(
        after.location(),
        Some("/ui/signin?error=session_ended&return=%2Fui%2F")
    );
    assert!(cleared(&after));
}

#[tokio::test]
async fn the_roles_are_evaluated_from_the_stored_attributes_on_every_request() {
    let h = harness().await;
    let guard = h.log.guard();
    let mut browser = signed_in(&h).await;
    let admins_only = ControlRoles {
        viewer: None,
        operator: None,
        admin: Some(CelExpression::new("'ostrel-admins' in control.groups")),
    };
    let stricter = h.app_with_roles(&admins_only);

    let before = browser.get(&h.app, "/ui/").await;
    let after = browser.get(&stricter, "/ui/").await;

    drop(guard);
    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(after.status, StatusCode::FORBIDDEN);
    assert!(
        after
            .body
            .contains("ann holds no role on this control plane."),
        "{}",
        after.body
    );
    let log = h.log.text();
    let line = log
        .lines()
        .find(|line| line.contains("action=control.denied"))
        .unwrap_or_else(|| panic!("no denial in {log}"));
    assert!(
        line.contains("surface=ui ") && line.contains("subject=ann "),
        "{line}"
    );
}

#[tokio::test]
async fn an_unknown_page_of_the_ui_is_a_page_not_found_for_a_person_signed_in() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = signed_in(&h).await;

    let reply = browser.get(&h.app, "/ui/no-such-page").await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(
        reply.body.contains("<h1>Page not found</h1>"),
        "{}",
        reply.body
    );
    assert_no_inline_code_and_no_series(&reply.body, "the not-found page");
}

#[tokio::test]
async fn the_sign_in_page_of_a_person_already_signed_in_goes_to_where_they_were_going() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = signed_in(&h).await;

    let kept = browser.get(&h.app, "/ui/signin?return=%2Fui%2Fcalls").await;
    let dropped = browser
        .get(&h.app, "/ui/signin?return=https%3A%2F%2Fevil.example%2F")
        .await;

    assert_eq!(kept.location(), Some("/ui/calls"));
    assert_eq!(dropped.location(), Some("/ui/"));
}

#[tokio::test]
async fn the_home_page_has_the_shell_of_the_reference_and_no_script_or_style_of_its_own() {
    let h = harness().await;
    let _log = h.log.guard();
    let mut browser = signed_in(&h).await;

    let home = browser.get(&h.app, "/ui/").await;

    assert_eq!(home.status, StatusCode::OK);
    for landmark in [
        "<a class=\"skip\" href=\"#main\">Skip to content</a>",
        "<aside class=\"rail\" aria-label=\"Sidebar\">",
        "<nav aria-label=\"Main\">",
        "<header class=\"topline\">",
        "<main id=\"main\" class=\"main\" tabindex=\"-1\">",
        "<h1>Overview</h1>",
        "<script src=\"/ui/assets/htmx.min.js\" defer></script>",
        "<link rel=\"stylesheet\" href=\"/ui/assets/ostrel.css\">",
        "name=\"htmx-config\"",
        "<span class=\"brand-cluster\">acme-prod</span>",
    ] {
        assert!(home.body.contains(landmark), "{landmark}: {}", home.body);
    }
    assert_no_inline_code_and_no_series(&home.body, "the home page");
}

#[tokio::test]
async fn the_shell_lists_only_pages_that_are_built() {
    let h = harness_over(
        super::pages_test::everything(),
        crate::admin_api::test_support::unreachable_writes(),
    )
    .await;
    let _log = h.log.guard();
    let mut browser = Browser::default();
    h.sign_in(&mut browser, admin(), None).await;

    let home = browser.get(&h.app, "/ui/").await;

    let (_before, rail) = home
        .body
        .split_once("<nav aria-label=\"Main\">")
        .expect("the page has a rail");
    let (rail, _after) = rail.split_once("</nav>").expect("the rail ends");
    for link in rail.split("href=\"").skip(1) {
        let target = link.split('"').next().unwrap();
        if target.starts_with('#') {
            continue;
        }
        let reply = browser.get(&h.app, target).await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "{target} is in the rail and is not a page"
        );
    }
}
