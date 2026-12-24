//! Who a request is: the session its cookie holds, the role the stored attributes give now, and whether a request
//! that changes state is one of ours.

use axum::extract::Request;
use axum::http::header::COOKIE;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use ostrel_auth::cel::Attributes;
use ostrel_auth::control::{
    ControlAuthError, ControlPrincipal, ControlRole, Session, SessionError,
};

use super::pages::{NoRolePage, RefusedPage, html};
use super::{Inner, Mode, UiState, audit, form, redirect, with_cookies};

const DEV_SUBJECT: &str = "dev";
pub(super) const CSRF_HEADER: &str = "x-csrf-token";

/// A person signed in, as the request shows them.
pub(super) struct Signed {
    pub(super) principal: ControlPrincipal,
    /// The role the session grants, which a signed-in person always has.
    pub(super) role: ControlRole,
    pub(super) csrf_token: String,
    session: Session,
    fresh_cookie: Option<HeaderValue>,
}

/// Why a request is not a person's: it has no session, or the session gives no role.
pub(super) enum Turn {
    /// No session, or one that does not open.
    Anonymous { ended: bool, clear: bool },
    /// A session whose stored attributes give no role now.
    NoRole {
        subject: String,
        /// The session that gives no role, which can still be ended.
        session: Box<Session>,
    },
}

impl Signed {
    /// `response`, with the cookie of a session that began with this request.
    pub(super) fn answer(self, response: Response) -> Response {
        with_cookies(response, self.fresh_cookie)
    }

    pub(super) fn session(&self) -> &Session {
        &self.session
    }
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split("; "))
        .find_map(|pair| {
            pair.strip_prefix(name)?
                .strip_prefix('=')
                .map(str::to_owned)
        })
}

impl Inner {
    pub(super) fn session_in(&self, headers: &HeaderMap) -> Option<String> {
        cookie_value(headers, self.session_cookie())
    }

    pub(super) fn login_in(&self, headers: &HeaderMap) -> Option<String> {
        cookie_value(headers, self.login_cookie())
    }
}

impl UiState {
    pub(super) fn identify(&self, request: &Request) -> Result<Signed, Turn> {
        let now = (self.now)();
        let anonymous = |ended: bool, clear: bool| match &self.mode {
            Mode::Dev(_) => self.mint_dev(now),
            Mode::SignIn(_) => Err(Turn::Anonymous { ended, clear }),
        };
        let Some(cookie) = self.session_in(request.headers()) else {
            return anonymous(false, false);
        };
        match self.key.open(&cookie, now) {
            Ok(session) => self.signed(session, None),
            Err(SessionError::Expired) => anonymous(true, true),
            Err(
                SessionError::Malformed
                | SessionError::Tampered
                | SessionError::TooLarge { .. }
                | SessionError::RandomUnavailable,
            ) => anonymous(false, true),
        }
    }

    fn signed(&self, session: Session, fresh_cookie: Option<HeaderValue>) -> Result<Signed, Turn> {
        if let Mode::SignIn(sign_in) = &self.mode
            && session.issuer != sign_in.issuer_url
        {
            return Err(Turn::Anonymous {
                ended: false,
                clear: true,
            });
        }
        match self.auth.principal_of(&session.attributes, (self.now)()) {
            Ok(principal) => match principal.role {
                Some(role) => Ok(Signed {
                    csrf_token: self.key.csrf_token(&session),
                    principal,
                    role,
                    session,
                    fresh_cookie,
                }),
                None => Err(Turn::NoRole {
                    subject: session.subject.clone(),
                    session: Box::new(session),
                }),
            },
            Err(
                ControlAuthError::NoRole { .. }
                | ControlAuthError::MissingSubject
                | ControlAuthError::Token(_),
            ) => Err(Turn::NoRole {
                subject: session.subject.clone(),
                session: Box::new(session),
            }),
        }
    }

    /// The session a login-less node starts for a browser that has none.
    fn mint_dev(&self, now: std::time::SystemTime) -> Result<Signed, Turn> {
        let begun = self.key.begin(
            DEV_SUBJECT,
            DEV_SUBJECT,
            Attributes::default(),
            now,
            self.session_ttl(),
        );
        let cookie = begun
            .as_ref()
            .ok()
            .and_then(|session| self.key.seal(session).ok())
            .map(|value| self.cookie(self.session_cookie(), &value, self.session_ttl()));
        match begun {
            Ok(session) => self.signed(session, cookie),
            Err(_unavailable) => Err(Turn::Anonymous {
                ended: false,
                clear: false,
            }),
        }
    }

    /// The answer to a request nobody may be served: to sign in, or the page that says there is no role.
    pub(super) fn turn_away(&self, turn: Turn, request: &Request) -> Response {
        match turn {
            Turn::Anonymous { ended, clear } => {
                let to = request
                    .uri()
                    .path_and_query()
                    .map_or(super::HOME, |target| target.as_str());
                let cause = if ended { "error=session_ended&" } else { "" };
                let target = format!("{}?{cause}return={}", super::SIGN_IN, form::encode(to));
                let polled = request.headers().contains_key("hx-request");
                let response = if polled {
                    htmx_redirect(&target)
                } else {
                    redirect(&target)
                };
                with_cookies(response, clear.then(|| self.ends(self.session_cookie())))
            }
            Turn::NoRole { subject, .. } => {
                audit::denied(
                    &self.audit,
                    &audit::Actor::of(&self.source, &subject, request),
                    "the stored attributes of the session give no control role",
                );
                html(
                    StatusCode::FORBIDDEN,
                    &NoRolePage {
                        cluster: &self.cluster,
                        subject: &subject,
                    },
                )
            }
        }
    }

    /// Whether a request that changes state came from a page of this control port, for the session `signed`:
    /// from an origin it serves and carrying the token of the session, in a header or in the form.
    pub(super) fn check_unsafe(
        &self,
        session: &Session,
        request_headers: &HeaderMap,
        method: &Method,
        form_token: Option<&str>,
        actor: &audit::Actor,
    ) -> Result<(), Response> {
        if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
            return Ok(());
        }
        let refusal = self.refusal_of(session, request_headers, form_token);
        match refusal {
            None => Ok(()),
            Some(reason) => {
                audit::denied(&self.audit, actor, &reason);
                Err(html(
                    StatusCode::FORBIDDEN,
                    &RefusedPage {
                        cluster: &self.cluster,
                        title: "Request refused",
                        message: "This request did not come from a page of this control plane, so it was not carried out. Nothing was changed.",
                        way_out: super::HOME,
                        way_out_label: "Back to the overview",
                    },
                ))
            }
        }
    }

    fn refusal_of(
        &self,
        session: &Session,
        headers: &HeaderMap,
        form_token: Option<&str>,
    ) -> Option<String> {
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|value| value.to_str().ok());
        match origin {
            None => return Some("the request carries no origin".to_owned()),
            Some(origin) if !self.origins().contains(&origin) => {
                return Some(format!(
                    "the origin `{origin}` of the request is not one this control port serves"
                ));
            }
            Some(_) => {}
        }
        let header_token = headers
            .get(CSRF_HEADER)
            .and_then(|value| value.to_str().ok());
        match header_token.or(form_token) {
            None => Some("the request carries no csrf token".to_owned()),
            Some(token) if !self.key.csrf_matches(session, token) => {
                Some("the csrf token of the request is not the one of the session".to_owned())
            }
            Some(_) => None,
        }
    }
}

/// What an htmx request is answered where its session is gone: the whole page goes to `target`, since a 303 would
/// be followed by the request itself and its answer would replace a region of the page with a sign-in card.
fn htmx_redirect(target: &str) -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    if let Ok(value) = HeaderValue::from_str(target) {
        response.headers_mut().insert("hx-redirect", value);
    }
    response
}
