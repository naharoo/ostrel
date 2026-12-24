//! The sign-in page, the authorization code flow with the control issuer, and logout.

use std::time::SystemTime;

use axum::extract::Request;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use ostrel_auth::control::{
    CallbackQuery, CallbackRefused, ControlAuthError, Endpoints, ExchangeError, PendingLogin,
    SessionError, accept_callback, begin, check_nonce, return_path,
};
use ostrel_auth::token_issuers::{BearerToken, IdToken};

use super::access::Turn;
use super::pages::{NoRolePage, RefusedPage, SignInPage, failure_text, html};
use super::{
    HOME, LOGIN_WINDOW, Mode, SIGN_IN, SignIn, UiState, assets, audit, form, redirect, with_cookies,
};
use crate::Source;

/// The address the login begins at, carrying the place to return to when the person asked for one.
fn login_href(return_to: Option<&str>) -> String {
    match return_to {
        Some(path) => format!("/ui/auth/login?return={}", form::encode(path)),
        None => "/ui/auth/login".to_owned(),
    }
}

pub(super) async fn sign_in_page(state: UiState, request: Request) -> Response {
    let Mode::SignIn(sign_in) = &state.mode else {
        return redirect(HOME);
    };
    let pairs = form::pairs(request.uri().query().unwrap_or(""));
    let return_to = form::first(&pairs, "return")
        .filter(|path| return_path(Some(path)) == *path)
        .map(str::to_owned);
    if let Ok(signed) = state.identify(&request) {
        return signed.answer(redirect(&return_path(return_to.as_deref())));
    }
    let page = SignInPage {
        cluster: &state.cluster,
        failure: form::first(&pairs, "error").and_then(failure_text),
        login_href: login_href(return_to.as_deref()),
        issuer_host: &sign_in.issuer_host,
    };
    html(StatusCode::OK, &page)
}

/// Back to the sign-in page for a sign-in the issuer or the browser got wrong. A refusal of that kind costs its
/// source one of the refusals it may send, and a source that has sent too many is told to wait instead.
fn refused(state: &UiState, source: Source, cause: &'static str) -> Response {
    if !matches!(cause, "mismatch" | "issuer_refused") {
        return failed(state, cause);
    }
    match state.source.charge(source) {
        Ok(()) => failed(state, cause),
        Err(limited) => {
            let seconds =
                limited.retry_after.as_secs() + u64::from(limited.retry_after.subsec_nanos() > 0);
            let seconds = seconds.max(1);
            let message = format!(
                "Too many refused sign-ins came from your address. Wait {seconds} s and try again."
            );
            let mut response = with_cookies(
                html(
                    StatusCode::TOO_MANY_REQUESTS,
                    &RefusedPage {
                        cluster: &state.cluster,
                        title: "Too many sign-ins",
                        message: &message,
                        way_out: SIGN_IN,
                        way_out_label: "Back to sign in",
                    },
                ),
                [state.ends(state.login_cookie())],
            );
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(seconds));
            response
        }
    }
}

/// Back to the sign-in page, telling why, and with the login that was in progress over.
fn failed(state: &UiState, cause: &str) -> Response {
    with_cookies(
        redirect(&format!("{SIGN_IN}?error={cause}")),
        [state.ends(state.login_cookie())],
    )
}

async fn endpoints(sign_in: &SignIn) -> Option<&Endpoints> {
    sign_in
        .endpoints
        .get_or_try_init(|| sign_in.client.discover(&sign_in.issuer_url))
        .await
        .ok()
}

pub(super) async fn start(state: UiState, request: Request) -> Response {
    let Mode::SignIn(sign_in) = &state.mode else {
        return assets::not_found();
    };
    let pairs = form::pairs(request.uri().query().unwrap_or(""));
    let return_to = form::first(&pairs, "return").unwrap_or(HOME);
    let unavailable = || redirect(&format!("{SIGN_IN}?error=issuer_unavailable"));
    let Some(endpoints) = endpoints(sign_in).await else {
        return unavailable();
    };
    let begun = begin(
        &sign_in.login,
        endpoints,
        return_to,
        (state.now)(),
        LOGIN_WINDOW,
    );
    let Ok(begun) = begun else {
        return unavailable();
    };
    let Ok(cookie) = state.key.seal_pending(&begun.pending) else {
        return unavailable();
    };
    with_cookies(
        redirect(&begun.url),
        [state.cookie(state.login_cookie(), &cookie, LOGIN_WINDOW)],
    )
}

/// The ID token the issuer gives for `code`, once it is verified and answers the login that was begun; or the
/// cause to tell the person.
async fn verified_login(
    state: &UiState,
    sign_in: &SignIn,
    pending: &PendingLogin,
    code: &str,
    now: SystemTime,
) -> Result<IdToken, &'static str> {
    let endpoints = endpoints(sign_in).await.ok_or("issuer_unavailable")?;
    let id_token = sign_in
        .client
        .exchange_code(&sign_in.login, endpoints, code, &pending.verifier)
        .await
        .map_err(|error| match error {
            ExchangeError::Unreachable { .. } => "issuer_unavailable",
            ExchangeError::Refused { .. } | ExchangeError::Status { .. } => "issuer_refused",
            ExchangeError::Malformed { .. } | ExchangeError::Discovery(_) => "mismatch",
        })?;
    let verified = state
        .auth
        .verify_id_token(
            &sign_in.login.issuer_name,
            &BearerToken::new(id_token),
            &sign_in.login.client_id,
            now,
        )
        .await
        .map_err(|_refused| "mismatch")?;
    check_nonce(pending, verified.nonce.as_deref()).map_err(|_refused| "mismatch")?;
    Ok(verified)
}

pub(super) async fn callback(state: UiState, request: Request) -> Response {
    let Mode::SignIn(sign_in) = &state.mode else {
        return assets::not_found();
    };
    let now = (state.now)();
    let source = state.source.locate(&request);
    let Some(pending) = state
        .login_in(request.headers())
        .and_then(|cookie| state.key.open_pending(&cookie, now).ok())
    else {
        return failed(&state, "login_expired");
    };
    let pairs = form::pairs(request.uri().query().unwrap_or(""));
    let query = CallbackQuery {
        code: form::first(&pairs, "code").map(str::to_owned),
        state: form::first(&pairs, "state").map(str::to_owned),
        error: form::first(&pairs, "error").map(str::to_owned),
        error_description: form::first(&pairs, "error_description").map(str::to_owned),
    };
    let code = match accept_callback(&pending, &query) {
        Ok(code) => code,
        Err(CallbackRefused::IssuerRefused { .. }) => {
            return refused(&state, source, "issuer_refused");
        }
        Err(
            CallbackRefused::StateMismatch
            | CallbackRefused::MissingCode
            | CallbackRefused::NonceMismatch,
        ) => return refused(&state, source, "mismatch"),
    };
    let verified = match verified_login(&state, sign_in, &pending, &code, now).await {
        Ok(verified) => verified,
        Err(cause) => return refused(&state, source, cause),
    };
    let principal = match state.auth.principal_of(&verified.attributes, now) {
        Ok((principal, _role)) => principal,
        Err(ControlAuthError::NoRole { subject }) => {
            return no_role(&state, &request, &subject);
        }
        Err(ControlAuthError::MissingSubject | ControlAuthError::Token(_)) => {
            audit::denied(
                &state.audit,
                &audit::Actor::of(&state.source, "", &request),
                "the ID token maps to no subject",
            );
            return refused(&state, source, "mismatch");
        }
    };
    let started = state.key.begin(
        &principal.subject,
        &sign_in.issuer_url,
        verified.attributes,
        now,
        sign_in.session_ttl,
    );
    let sealed = started.and_then(|session| state.key.seal(&session));
    let cookie = match sealed {
        Ok(cookie) => cookie,
        Err(SessionError::TooLarge { .. }) => {
            return too_large(&state, &request, &principal.subject);
        }
        Err(
            SessionError::Malformed
            | SessionError::Tampered
            | SessionError::Expired
            | SessionError::RandomUnavailable,
        ) => return refused(&state, source, "issuer_unavailable"),
    };
    audit::login(
        &state.audit,
        &audit::Actor::of(&state.source, &principal.subject, &request),
        &sign_in.issuer_url,
    );
    with_cookies(
        redirect(&return_path(Some(&pending.return_to))),
        [
            state.cookie(state.session_cookie(), &cookie, sign_in.session_ttl),
            state.ends(state.login_cookie()),
        ],
    )
}

fn no_role(state: &UiState, request: &Request, subject: &str) -> Response {
    audit::denied(
        &state.audit,
        &audit::Actor::of(&state.source, subject, request),
        "the ID token gives no control role",
    );
    with_cookies(
        html(
            StatusCode::FORBIDDEN,
            &NoRolePage {
                cluster: &state.cluster,
                subject,
            },
        ),
        [state.ends(state.login_cookie())],
    )
}

fn too_large(state: &UiState, request: &Request, subject: &str) -> Response {
    audit::denied(
        &state.audit,
        &audit::Actor::of(&state.source, subject, request),
        "the attributes of the person are too large for a session cookie",
    );
    with_cookies(
        html(
            StatusCode::BAD_REQUEST,
            &RefusedPage {
                cluster: &state.cluster,
                title: "Sign-in not completed",
                message: "Your identity carries more than a session can hold, so the sign-in could not be completed. Ask the people who run Ostrel to reduce what the identity provider says about you.",
                way_out: SIGN_IN,
                way_out_label: "Back to sign in",
            },
        ),
        [state.ends(state.login_cookie())],
    )
}

/// The cap on a form this UI reads: a token and nothing else.
const FORM_LIMIT: usize = 16 * 1024;

pub(super) async fn logout(state: UiState, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let rebuilt = Request::from_parts(parts, axum::body::Body::empty());
    let (subject, session, signed) = match state.identify(&rebuilt) {
        Ok(signed) => (
            signed.principal.subject.clone(),
            signed.session().clone(),
            Some(signed),
        ),
        Err(Turn::Anonymous { .. }) => return redirect(SIGN_IN),
        Err(Turn::NoRole { subject, session }) => (subject, *session, None),
    };
    let bytes = axum::body::to_bytes(body, FORM_LIMIT)
        .await
        .unwrap_or_default();
    let pairs = form::pairs(&String::from_utf8_lossy(&bytes));
    let actor = audit::Actor::of(&state.source, &subject, &rebuilt);
    if let Err(refusal) = state.check_unsafe(
        &session,
        rebuilt.headers(),
        rebuilt.method(),
        form::first(&pairs, "csrf_token"),
        &actor,
    ) {
        return match signed {
            Some(signed) => signed.answer(refusal),
            None => refusal,
        };
    }
    let after = match state.mode {
        Mode::SignIn(_) => SIGN_IN,
        Mode::Dev(_) => HOME,
    };
    let ended: HeaderValue = state.ends(state.session_cookie());
    with_cookies(redirect(after), [ended])
}
