//! The UI of the control port, served at `/ui/`: pages rendered by the node from templates, and a login that
//! makes Ostrel the relying party of the control issuer.

mod access;
mod act;
mod ask;
mod assets;
mod attempt_axis;
mod audit;
mod form;
mod headers;
mod login;
mod pager;
mod pages;
mod read;
mod view;

use std::future::Future;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header::{HOST, LOCATION, SET_COOKIE};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ostrel_auth::control::{ControlAuth, Endpoints, SessionKey, UiLoginClient, UiLoginSettings};
use tokio::sync::OnceCell;

use self::pages::{Badges, NotFoundPage, html};
use crate::ClientSource;
use crate::admin_api::WallClock;
use ostrel_core::audit::AuditLog;

const HOME: &str = "/ui/";
const SIGN_IN: &str = "/ui/signin";
const LOGIN: &str = "/ui/auth/login";
const LOGOUT: &str = "/ui/logout";
const ASSETS: &str = "/ui/assets";
const LOGIN_WINDOW: Duration = Duration::from_mins(10);
const DEV_SESSION_TTL: Duration = Duration::from_hours(8);
const ISSUER_TIMEOUT: Duration = Duration::from_secs(10);

/// What the UI needs of the node it is served from.
pub struct UiParts {
    pub auth: Arc<ControlAuth>,
    pub key: SessionKey,
    pub access: UiAccess,
    pub cluster_name: String,
    pub now: WallClock,
    pub audit: Arc<AuditLog>,
    /// Where requests come from, and how many refused sign-ins a source may send.
    pub source: ClientSource,
    /// The Admin API's routes, which the pages and actions ask in process.
    pub admin: Router,
}

/// How a person comes to have a session.
pub struct UiAccess(Mode);

enum Mode {
    SignIn(Box<SignIn>),
    Dev(Dev),
}

struct SignIn {
    login: UiLoginSettings,
    issuer_url: String,
    issuer_host: String,
    client: UiLoginClient,
    endpoints: OnceCell<Endpoints>,
    origin: String,
    redirect_path: String,
    session_ttl: Duration,
    secure: bool,
}

struct Dev {
    origins: Vec<String>,
    hosts: Vec<String>,
}

/// The control port's `control.public_url`, `control.session.ttl` and `auth.control.ui`, as the UI reads them.
#[derive(Clone, PartialEq, Eq)]
pub struct SignInParams {
    pub public_url: String,
    pub redirect_path: String,
    pub session_ttl: Duration,
    /// The configured name of the control issuer the UI signs in with.
    pub issuer_name: String,
    /// The `issuer` URL of that control issuer.
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for SignInParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SignInParams")
            .field("public_url", &self.public_url)
            .field("redirect_path", &self.redirect_path)
            .field("session_ttl", &self.session_ttl)
            .field("issuer_name", &self.issuer_name)
            .field("issuer_url", &self.issuer_url)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[redacted]"),
            )
            .field("scopes", &self.scopes)
            .finish()
    }
}

/// Why the UI cannot be set up from what it was given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UiSetupError {
    #[error("`control.public_url` is `{0}`, which is not an http or https address with a host")]
    PublicUrl(String),
    #[error(
        "the redirect path `{0}` is not a path under `/ui/` that the UI does not serve already"
    )]
    RedirectPath(String),
    #[error("the HTTP client that asks the issuer cannot be built")]
    Client,
}

impl UiAccess {
    /// People sign in at the control issuer and return to `control.public_url`.
    pub fn sign_in(params: SignInParams) -> Result<Self, UiSetupError> {
        let (scheme, rest) = params
            .public_url
            .split_once("://")
            .filter(|(scheme, _)| matches!(*scheme, "http" | "https"))
            .ok_or_else(|| UiSetupError::PublicUrl(params.public_url.clone()))?;
        let authority = rest.split('/').next().unwrap_or("");
        if authority.is_empty() {
            return Err(UiSetupError::PublicUrl(params.public_url));
        }
        let path = &params.redirect_path;
        if !ostrel_config::redirect_path_is_servable(path) {
            return Err(UiSetupError::RedirectPath(params.redirect_path));
        }
        let issuer_host = params
            .issuer_url
            .split_once("://")
            .map_or(params.issuer_url.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or("")
            .to_owned();
        Ok(Self(Mode::SignIn(Box::new(SignIn {
            login: UiLoginSettings {
                issuer_name: params.issuer_name,
                client_id: params.client_id,
                client_secret: params.client_secret,
                scopes: params.scopes,
                redirect_url: format!("{}{path}", params.public_url.trim_end_matches('/')),
            },
            issuer_url: params.issuer_url,
            issuer_host,
            client: UiLoginClient::new(ISSUER_TIMEOUT).map_err(|_error| UiSetupError::Client)?,
            endpoints: OnceCell::new(),
            origin: format!("{scheme}://{authority}"),
            redirect_path: params.redirect_path,
            session_ttl: params.session_ttl,
            secure: scheme == "https",
        }))))
    }

    /// No sign-in: every request is the admin `dev`. `origins` are the only origins that may post and `hosts` the
    /// only `Host` values that are answered, which keeps a page of another site from reaching a login-less UI.
    pub fn dev(origins: Vec<String>, hosts: Vec<String>) -> Self {
        Self(Mode::Dev(Dev { origins, hosts }))
    }
}

#[derive(Clone)]
pub(super) struct UiState(Arc<Inner>);

pub(super) struct Inner {
    auth: Arc<ControlAuth>,
    key: SessionKey,
    mode: Mode,
    cluster: String,
    now: WallClock,
    audit: Arc<AuditLog>,
    source: ClientSource,
    admin: Router,
}

impl Deref for UiState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Inner {
    fn secure(&self) -> bool {
        matches!(&self.mode, Mode::SignIn(sign_in) if sign_in.secure)
    }

    fn session_ttl(&self) -> Duration {
        match &self.mode {
            Mode::SignIn(sign_in) => sign_in.session_ttl,
            Mode::Dev(_) => DEV_SESSION_TTL,
        }
    }

    fn origins(&self) -> Vec<&str> {
        match &self.mode {
            Mode::SignIn(sign_in) => vec![sign_in.origin.as_str()],
            Mode::Dev(dev) => dev.origins.iter().map(String::as_str).collect(),
        }
    }

    /// The cookie that holds the session; the prefix `__Host-` binds it to this host and `Path=/`, which a
    /// browser accepts only with `Secure`.
    fn session_cookie(&self) -> &'static str {
        if self.secure() {
            "__Host-ostrel_session"
        } else {
            "ostrel_session"
        }
    }

    fn login_cookie(&self) -> &'static str {
        if self.secure() {
            "__Host-ostrel_login"
        } else {
            "ostrel_login"
        }
    }

    /// A `Set-Cookie` value for a cookie that lasts `max_age`; one of zero ends it.
    fn cookie(&self, name: &str, value: &str, max_age: Duration) -> HeaderValue {
        let secure = if self.secure() { "; Secure" } else { "" };
        let text = format!(
            "{name}={value}; Path=/; Max-Age={}; HttpOnly{secure}; SameSite=Lax",
            max_age.as_secs()
        );
        HeaderValue::from_str(&text).unwrap_or_else(|_invalid| HeaderValue::from_static(""))
    }

    fn ends(&self, name: &str) -> HeaderValue {
        self.cookie(name, "", Duration::ZERO)
    }
}

/// The UI's routes, all under `/ui/`.
pub fn router(parts: UiParts) -> Router {
    let callback = match &parts.access.0 {
        Mode::SignIn(sign_in) => Some(sign_in.redirect_path.clone()),
        Mode::Dev(_) => None,
    };
    let state = UiState(Arc::new(Inner {
        auth: parts.auth,
        key: parts.key,
        mode: parts.access.0,
        cluster: parts.cluster_name,
        now: parts.now,
        audit: parts.audit,
        source: parts.source,
        admin: parts.admin,
    }));
    let mut router = Router::new()
        .route(
            "/ui",
            get(|State(state): State<UiState>, request: Request| serve(state, request, to_home)),
        )
        .route(
            SIGN_IN,
            get(|State(state): State<UiState>, request: Request| {
                serve(state, request, login::sign_in_page)
            }),
        )
        .route(
            LOGIN,
            get(|State(state): State<UiState>, request: Request| {
                serve(state, request, login::start)
            }),
        )
        .route(
            LOGOUT,
            post(|State(state): State<UiState>, request: Request| {
                serve(state, request, login::logout)
            }),
        )
        .route(
            "/ui/assets/{name}",
            get(|State(state): State<UiState>, request: Request| serve(state, request, asset)),
        );
    if let Some(path) = callback {
        router = router.route(
            &path,
            get(|State(state): State<UiState>, request: Request| {
                serve(state, request, login::callback)
            }),
        );
    }
    router = pages_and_actions(router);
    router
        .route("/ui/{*rest}", page(fallback))
        .method_not_allowed_fallback(|State(state): State<UiState>, request: Request| {
            serve(state, request, not_allowed)
        })
        .with_state(state)
}

/// Runs `handler` for a request the UI answers, and gives every answer the browser headers.
async fn serve<Handler, Answer>(state: UiState, request: Request, handler: Handler) -> Response
where
    Handler: FnOnce(UiState, Request) -> Answer,
    Answer: Future<Output = Response>,
{
    let response = if state.host_is_refused(&request) {
        (
            StatusCode::MISDIRECTED_REQUEST,
            "this host name is not one this control port answers to",
        )
            .into_response()
    } else {
        handler(state, request).await
    };
    headers::protect(response)
}

impl Inner {
    /// Whether a login-less node is asked under a host name it does not answer to.
    fn host_is_refused(&self, request: &Request) -> bool {
        let Mode::Dev(dev) = &self.mode else {
            return false;
        };
        let host = request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok());
        !host.is_some_and(|host| dev.hosts.iter().any(|allowed| allowed == host))
    }
}

pub(super) fn redirect(location: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(LOCATION, value);
    }
    response
}

pub(super) fn with_cookies(
    mut response: Response,
    cookies: impl IntoIterator<Item = HeaderValue>,
) -> Response {
    for cookie in cookies {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    response
}

/// A GET route of a page.
fn page<H, A>(handler: H) -> axum::routing::MethodRouter<UiState>
where
    H: Fn(UiState, Request) -> A + Clone + Send + Sync + 'static,
    A: Future<Output = Response> + Send + 'static,
{
    get(move |State(state): State<UiState>, request: Request| {
        serve(state, request, handler.clone())
    })
}

/// A POST route of an action.
fn action<H, A>(handler: H) -> axum::routing::MethodRouter<UiState>
where
    H: Fn(UiState, Request) -> A + Clone + Send + Sync + 'static,
    A: Future<Output = Response> + Send + 'static,
{
    post(move |State(state): State<UiState>, request: Request| {
        serve(state, request, handler.clone())
    })
}

fn pages_and_actions(router: Router<UiState>) -> Router<UiState> {
    router
        .route(HOME, page(read::overview))
        .route("/ui/calls", page(read::calls))
        .route("/ui/calls/cancel", action(act::cancel_matching))
        .route("/ui/calls/{id}", page(read::call))
        .route("/ui/calls/{id}/cancel", action(act::cancel))
        .route("/ui/calls/{id}/payload", action(act::reveal))
        .route("/ui/ops", page(read::ops))
        .route("/ui/ops/{op}", page(read::op))
        .route("/ui/registrations", page(read::registrations))
        .route(
            "/ui/registrations/{reg}/remove",
            action(act::remove_registration),
        )
        .route("/ui/contracts", page(read::contracts))
        .route(
            "/ui/contracts/check",
            page(read::check).merge(action(act::check_contract)),
        )
        .route("/ui/contracts/{pkg}", page(read::contract))
        .route("/ui/contracts/{pkg}/revisions/{n}", page(read::revision))
        .route("/ui/contracts/{pkg}/diff", page(read::diff))
        .route("/ui/contracts/{pkg}/delete", action(act::delete_contract))
        .route("/ui/dedup", page(read::dedup))
        .route("/ui/clients", page(read::clients))
        .route("/ui/nodes", page(read::nodes))
        .route("/ui/config", page(read::config))
        .route("/ui/audit", page(read::audit))
}

async fn to_home(_state: UiState, _request: Request) -> Response {
    redirect(HOME)
}

async fn asset(_state: UiState, request: Request) -> Response {
    let name = request.uri().path().rsplit('/').next().unwrap_or("");
    assets::serve_named(name)
}

async fn fallback(state: UiState, request: Request) -> Response {
    if request.uri().path() == ASSETS || request.uri().path().starts_with("/ui/assets/") {
        return assets::not_found();
    }
    let signed = match state.identify(&request) {
        Ok(signed) => signed,
        Err(turn) => return state.turn_away(turn, &request),
    };
    let page = NotFoundPage {
        cluster: &state.cluster,
        shell: state.shell_of(&signed, "", Badges::default()),
    };
    signed.answer(html(StatusCode::NOT_FOUND, &page))
}

async fn not_allowed(_state: UiState, _request: Request) -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        "this address does not take this method",
    )
        .into_response()
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod actions_test;
#[cfg(test)]
mod assets_test;
#[cfg(test)]
mod csrf_test;
#[cfg(test)]
mod dev_test;
#[cfg(test)]
mod escaping_test;
#[cfg(test)]
mod hardening_test;
#[cfg(test)]
mod headers_test;
#[cfg(test)]
mod login_limit_test;
#[cfg(test)]
mod login_test;
#[cfg(test)]
mod pages_test;
#[cfg(test)]
mod partial_calls_test;
#[cfg(test)]
mod review_test;
#[cfg(test)]
mod routes_test;
#[cfg(test)]
mod session_test;
#[cfg(test)]
mod shards_test;
#[cfg(test)]
mod templates_test;
#[cfg(test)]
mod tokens_test;
#[cfg(test)]
mod unread_test;
