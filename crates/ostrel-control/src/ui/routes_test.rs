//! Every action of the UI against every way of being refused: no token, an origin that is not ours, and a role
//! that lacks it, and every page against the roles it is closed to. A refusal writes nothing: the writes of the
//! scripted Admin API panic where any is reached.

use axum::http::StatusCode;
use ostrel_config::{CelExpression, ControlRoles};

use super::pages_test::{CALL, everything, page_as};
use super::test_support::*;
use crate::admin_api::test_support::unreachable_writes;

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const FOREIGN: &str = "https://evil.example";

/// Each action of the UI, the path it is posted to and the role that holds it.
fn actions() -> Vec<(&'static str, String, &'static str)> {
    vec![
        ("cancel matching", "/ui/calls/cancel".to_owned(), "operator"),
        ("cancel", format!("/ui/calls/{CALL}/cancel"), "operator"),
        ("reveal", format!("/ui/calls/{CALL}/payload"), "admin"),
        (
            "remove registration",
            format!("/ui/registrations/{REG}/remove"),
            "operator",
        ),
        ("check contract", "/ui/contracts/check".to_owned(), "viewer"),
        (
            "delete contract",
            "/ui/contracts/acme.orders.v1/delete".to_owned(),
            "admin",
        ),
        ("log out", "/ui/logout".to_owned(), "viewer"),
    ]
}

fn claims_of(role: &str) -> serde_json::Value {
    match role {
        "viewer" => viewer(),
        "operator" => operator(),
        _admin => admin(),
    }
}

fn nobody() -> ControlRoles {
    ControlRoles {
        viewer: None,
        operator: None,
        admin: Some(CelExpression::new("false")),
    }
}

#[tokio::test]
async fn an_action_without_the_token_or_from_another_origin_is_refused_and_writes_nothing() {
    let h = harness_over(everything(), unreachable_writes()).await;
    let mut browser = Browser::default();
    h.sign_in(&mut browser, admin(), None).await;
    let token = csrf_token_of(&browser.get(&h.app, "/ui/no-such-page").await.body);

    for (name, path, _role) in actions() {
        let no_token = browser
            .post_form(&h.app, &path, Some(PUBLIC_URL), &[])
            .await;
        let foreign = browser
            .post_form(&h.app, &path, Some(FOREIGN), &[("csrf_token", &token)])
            .await;
        let no_origin = browser
            .post_form(&h.app, &path, None, &[("csrf_token", &token)])
            .await;

        assert_eq!(
            no_token.status,
            StatusCode::FORBIDDEN,
            "{name} without a token"
        );
        assert_eq!(
            foreign.status,
            StatusCode::FORBIDDEN,
            "{name} from another origin"
        );
        assert_eq!(
            no_origin.status,
            StatusCode::FORBIDDEN,
            "{name} with no origin"
        );
    }
}

#[tokio::test]
async fn a_role_that_lacks_an_action_is_refused_it_and_writes_nothing() {
    let h = harness_over(everything(), unreachable_writes()).await;
    let nobody = h.app_with_roles(&nobody());
    let held = |role: &str| {
        ["viewer", "operator", "admin"]
            .iter()
            .position(|r| *r == role)
    };

    for (name, path, needs) in actions() {
        for person in ["viewer", "operator", "admin", "nobody"] {
            let mut browser = Browser::default();
            h.sign_in(
                &mut browser,
                claims_of(if person == "nobody" { "viewer" } else { person }),
                None,
            )
            .await;
            let token = csrf_token_of(&browser.get(&h.app, "/ui/no-such-page").await.body);
            let app = if person == "nobody" { &nobody } else { &h.app };
            let lacks = person == "nobody" || held(person) < held(needs);
            if !lacks || path == "/ui/logout" {
                continue;
            }

            let reply = browser
                .post_form(app, &path, Some(PUBLIC_URL), &[("csrf_token", &token)])
                .await;

            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{name} as {person}");
        }
    }
}

#[tokio::test]
async fn a_page_is_closed_to_the_roles_below_the_one_it_needs() {
    for (path, needs) in [
        ("/ui/dedup", "operator"),
        ("/ui/config", "admin"),
        ("/ui/audit", "admin"),
    ] {
        for person in ["viewer", "operator", "admin"] {
            let (_h, reply) = page_as(everything(), claims_of(person), path).await;
            let held = |role: &str| {
                ["viewer", "operator", "admin"]
                    .iter()
                    .position(|r| *r == role)
            };
            let expected = if held(person) < held(needs) {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            };

            assert_eq!(reply.status, expected, "{path} as {person}");
        }
    }
}
