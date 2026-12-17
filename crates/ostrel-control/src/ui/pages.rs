//! The pages of the UI, rendered from templates that hold no script and no style of their own.

use askama::Template;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use ostrel_auth::control::ControlRole;

/// What every page of a signed-in person shares: who they are, the rail and the token a form sends back.
pub(super) struct Shell {
    pub(super) subject: String,
    pub(super) role: &'static str,
    pub(super) roles: String,
    pub(super) initials: String,
    pub(super) csrf_token: String,
    pub(super) signs_out: bool,
    pub(super) nav: Vec<NavGroup>,
}

pub(super) struct NavGroup {
    title: &'static str,
    items: Vec<NavItem>,
}

struct NavItem {
    href: &'static str,
    label: &'static str,
    icon: &'static str,
    current: bool,
}

/// The pages that exist, in the groups of the reference's rail.
fn nav(current: &str) -> Vec<NavGroup> {
    let overview = NavItem {
        href: "/ui/",
        label: "Overview",
        icon: "i-overview",
        current: current == "/ui/",
    };
    vec![NavGroup {
        title: "Traffic",
        items: vec![overview],
    }]
}

impl Shell {
    pub(super) fn new(
        subject: &str,
        role: ControlRole,
        csrf_token: String,
        signs_out: bool,
        current: &str,
    ) -> Self {
        let held: Vec<&str> = [
            ControlRole::Viewer,
            ControlRole::Operator,
            ControlRole::Admin,
        ]
        .into_iter()
        .filter(|candidate| role.holds(*candidate))
        .map(ControlRole::name)
        .collect();
        Self {
            subject: subject.to_owned(),
            role: role.name(),
            roles: held.join(", "),
            initials: subject
                .chars()
                .filter(|character| character.is_alphanumeric())
                .take(2)
                .flat_map(char::to_uppercase)
                .collect(),
            csrf_token,
            signs_out,
            nav: nav(current),
        }
    }
}

#[derive(Template)]
#[template(path = "ui/signin.html")]
pub(super) struct SignInPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) failure: Option<&'static str>,
    pub(super) login_href: String,
    pub(super) issuer_host: &'a str,
}

#[derive(Template)]
#[template(path = "ui/no_role.html")]
pub(super) struct NoRolePage<'a> {
    pub(super) cluster: &'a str,
    pub(super) subject: &'a str,
}

#[derive(Template)]
#[template(path = "ui/refused.html")]
pub(super) struct RefusedPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) title: &'a str,
    pub(super) message: &'a str,
    pub(super) way_out: &'a str,
    pub(super) way_out_label: &'a str,
}

#[derive(Template)]
#[template(path = "ui/home.html")]
pub(super) struct HomePage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
}

#[derive(Template)]
#[template(path = "ui/not_found.html")]
pub(super) struct NotFoundPage<'a> {
    pub(super) cluster: &'a str,
    pub(super) shell: Shell,
}

/// The sentence the sign-in page gives for a cause it knows, and none for any other: a cause is never echoed.
pub(super) fn failure_text(cause: &str) -> Option<&'static str> {
    match cause {
        "issuer_refused" => Some("The identity provider refused the sign-in."),
        "mismatch" => Some(
            "The response of the identity provider did not match this sign-in, so it was not accepted. Try again.",
        ),
        "session_ended" => Some("Your session ended. Sign in again."),
        "login_expired" => {
            Some("The sign-in took too long, or it was begun in another browser. Try again.")
        }
        "issuer_unavailable" => {
            Some("The identity provider cannot be reached right now. Try again in a moment.")
        }
        _other => None,
    }
}

/// `page` as an answer with `status`.
pub(super) fn html(status: StatusCode, page: &impl Template) -> Response {
    match page.render() {
        Ok(text) => (status, [(CONTENT_TYPE, "text/html; charset=utf-8")], text).into_response(),
        Err(error) => {
            tracing::error!(%error, "a page of the UI did not render");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "the page could not be rendered",
            )
                .into_response()
        }
    }
}
