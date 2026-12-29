//! A control port's UI over a fake OIDC issuer, a browser that keeps cookies, and what a page may never contain.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use ostrel_auth::cel::{CelCompiler, CelLimits};
use ostrel_auth::client::{HttpJwksFetcher, JwksRefreshPolicy, JwksSource};
use ostrel_auth::control::{ControlAuth, SessionKey};
use ostrel_auth::token_issuers::TokenIssuers;
use ostrel_config::{CelExpression, ConfigDuration, ControlRoles, SigningAlgorithm, TokenIssuer};
use ostrel_core::audit::AuditLog;
use ostrel_testkit::oidc::{FakeOidcIssuer, OidcClient};
use ostrel_values::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::admin_api::WallClock;
use crate::admin_api::test_support::CapturedLog;
use crate::ui::{SignInParams, UiAccess, UiParts, router};

pub(crate) const NOW: u64 = 1_800_000_000;
pub(crate) const PUBLIC_URL: &str = "https://ostrel.acme.example";
pub(crate) const CALLBACK_PATH: &str = "/ui/auth/callback";
pub(crate) const CLIENT_ID: &str = "ostrel-ui";
pub(crate) const CLIENT_SECRET: &str = "ui-secret";
pub(crate) const SESSION_TTL: Duration = Duration::from_hours(8);
pub(crate) const CLUSTER: &str = "acme-prod";
pub(crate) const SESSION_COOKIE: &str = "__Host-ostrel_session";
pub(crate) const LOGIN_COOKIE: &str = "__Host-ostrel_login";
const COOKIE_KEY: [u8; 32] = [42; 32];

/// The time of the handlers, which a test moves.
#[derive(Clone)]
pub(crate) struct Clock(Arc<AtomicU64>);

impl Clock {
    pub(crate) fn new() -> Self {
        Self(Arc::new(AtomicU64::new(NOW)))
    }

    pub(crate) fn advance(&self, by: Duration) {
        self.0.fetch_add(by.as_secs(), Ordering::SeqCst);
    }

    pub(crate) fn wall(&self) -> WallClock {
        let seconds = Arc::clone(&self.0);
        Arc::new(move || {
            SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.load(Ordering::SeqCst))
        })
    }
}

pub(crate) fn roles() -> ControlRoles {
    ControlRoles {
        viewer: Some(CelExpression::new("has(control.email)")),
        operator: Some(CelExpression::new("'ostrel-operators' in control.groups")),
        admin: Some(CelExpression::new("'ostrel-admins' in control.groups")),
    }
}

fn corp(issuer_url: &str) -> TokenIssuer {
    TokenIssuer {
        name: "corp".to_owned(),
        issuer: issuer_url.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-control".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            ("subject", "claims.sub"),
            ("email", "claims.email"),
            ("groups", "claims.groups"),
        ]
        .into_iter()
        .map(|(name, expression)| (name.to_owned(), CelExpression::new(expression)))
        .collect(),
        required_attributes: Vec::new(),
    }
}

pub(crate) fn control_auth(issuer_url: &str, roles: &ControlRoles) -> ControlAuth {
    let cel = CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    );
    let fetch = HttpJwksFetcher::new(
        JwksSource {
            issuer: issuer_url.to_owned(),
            jwks_uri: None,
            ca_certificate_pem: None,
            bearer_token_file: None,
        },
        Duration::from_secs(5),
    )
    .expect("the fetcher builds")
    .into_fetch_key_set();
    let issuers = TokenIssuers::new(
        vec![(corp(issuer_url), fetch)],
        &cel,
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    ControlAuth::new(issuers, roles, &cel).unwrap()
}

pub(crate) fn audit_log(clock: &Clock) -> Arc<AuditLog> {
    let wall = clock.wall();
    Arc::new(AuditLog::log_only(Arc::new(move || {
        let seconds = wall()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Some(Ts::try_from(i64::try_from(seconds).unwrap() * 1_000_000).unwrap())
    })))
}

pub(crate) fn sign_in_params(issuer_url: &str) -> SignInParams {
    SignInParams {
        public_url: PUBLIC_URL.to_owned(),
        redirect_path: CALLBACK_PATH.to_owned(),
        session_ttl: SESSION_TTL,
        issuer_name: "corp".to_owned(),
        issuer_url: issuer_url.to_owned(),
        client_id: CLIENT_ID.to_owned(),
        client_secret: Some(CLIENT_SECRET.to_owned()),
        scopes: vec!["openid".to_owned(), "email".to_owned(), "groups".to_owned()],
    }
}

/// The UI of a control port that signs people in through a fake issuer.
pub(crate) struct Harness {
    pub(crate) issuer: FakeOidcIssuer,
    pub(crate) app: Router,
    pub(crate) log: CapturedLog,
    pub(crate) clock: Clock,
}

pub(crate) async fn harness() -> Harness {
    harness_with(|_params| {}).await
}

/// A harness whose sources may send `burst` refused sign-ins, with `networks` trusted as proxies.
pub(crate) async fn harness_limited(burst: u32, networks: &[&str]) -> Harness {
    build(
        |_params| {},
        crate::admin_api::test_support::source(burst, networks),
    )
    .await
}

/// A harness whose sign-in parameters the test changes before the UI is built.
pub(crate) async fn harness_with(change: impl FnOnce(&mut SignInParams)) -> Harness {
    build(change, crate::admin_api::test_support::source(1_000, &[])).await
}

async fn build(change: impl FnOnce(&mut SignInParams), source: crate::ClientSource) -> Harness {
    build_over(change, source, unreachable_admin()).await
}

/// The Admin API's reads as a cluster with nothing in it answers them: what every page's chrome asks and no page
/// of a test is about.
pub(crate) fn quiet_reads() -> crate::admin_api::AdminReads {
    use crate::admin_api::test_support::{scripted_read, unreachable_reads};
    use ostrel_core::audit::Paged;
    use ostrel_core::live_counts::{ClusterCounts, LiveCounts};
    use ostrel_core::membership_listing::NodesAt;
    use ostrel_values::Ts;
    let at = || Ts::try_from(1_800_000_000_000_000).unwrap();
    crate::admin_api::AdminReads {
        counts: scripted_read(move || {
            Ok(LiveCounts {
                sampled_at: at(),
                counts: ClusterCounts::default(),
            })
        })
        .0,
        ops: scripted_read(|| {
            Ok(Paged {
                items: Vec::new(),
                next: None,
            })
        })
        .0,
        calls: scripted_read(|| {
            Ok(Paged {
                items: Vec::new(),
                next: None,
            })
        })
        .0,
        nodes: scripted_read(move || {
            Ok(NodesAt {
                at: at(),
                nodes: Paged {
                    items: Vec::new(),
                    next: None,
                },
            })
        })
        .0,
        calls_shown: scripted_read(|| {
            Ok(ostrel_core::call_listing::CallsShown::Complete(Paged {
                items: Vec::new(),
                next: None,
            }))
        })
        .0,
        shards: scripted_read(|| Ok(Vec::new())).0,
        ..unreachable_reads()
    }
}

fn unreachable_admin() -> Router {
    crate::admin_api::test_support::app_over(quiet_reads())
}

/// A harness whose UI asks `reads` and `writes` of the Admin API, which a test scripts.
pub(crate) async fn harness_over(
    reads: crate::admin_api::AdminReads,
    writes: crate::admin_api::AdminWrites,
) -> Harness {
    build_over(
        |_params| {},
        crate::admin_api::test_support::source(1_000, &[]),
        crate::admin_api::test_support::app_over_all(reads, writes),
    )
    .await
}

/// A harness whose UI asks an Admin API that answers contract checks with `check`.
pub(crate) async fn harness_with_check(check: crate::admin_api::ContractCheck) -> Harness {
    let source = crate::admin_api::test_support::source(1_000, &[]);
    let admin = crate::admin_api::test_support::app_with_check(
        crate::admin_api::test_support::source(1_000, &[]),
        check,
        crate::admin_api::test_support::unreachable_reads(),
        crate::admin_api::test_support::unreachable_writes(),
    );
    build_over(|_params| {}, source, admin).await
}

async fn build_over(
    change: impl FnOnce(&mut SignInParams),
    source: crate::ClientSource,
    admin: Router,
) -> Harness {
    let clock = Clock::new();
    let issuer = FakeOidcIssuer::start(
        OidcClient {
            client_id: CLIENT_ID.to_owned(),
            client_secret: Some(CLIENT_SECRET.to_owned()),
            redirect_uri: format!("{PUBLIC_URL}{CALLBACK_PATH}"),
        },
        clock.wall()(),
    )
    .await;
    let mut params = sign_in_params(&issuer.issuer());
    change(&mut params);
    let app = app_over(&issuer, &clock, &roles(), params, source, admin);
    Harness {
        issuer,
        app,
        log: CapturedLog::default(),
        clock,
    }
}

fn app_over(
    issuer: &FakeOidcIssuer,
    clock: &Clock,
    roles: &ControlRoles,
    params: SignInParams,
    source: crate::ClientSource,
    admin: Router,
) -> Router {
    router(UiParts {
        auth: Arc::new(control_auth(&issuer.issuer(), roles)),
        key: SessionKey::from_secret(&COOKIE_KEY).unwrap(),
        access: UiAccess::sign_in(params).unwrap(),
        cluster_name: CLUSTER.to_owned(),
        now: clock.wall(),
        audit: audit_log(clock),
        source,
        admin,
    })
}

impl Harness {
    /// The UI of another control port of the same cluster, which holds the same cookie key and trusts the same
    /// issuer but evaluates `roles`.
    pub(crate) fn app_with_roles(&self, roles: &ControlRoles) -> Router {
        app_over(
            &self.issuer,
            &self.clock,
            roles,
            sign_in_params(&self.issuer.issuer()),
            crate::admin_api::test_support::source(1_000, &[]),
            unreachable_admin(),
        )
    }

    /// The UI of a control port whose `auth.control.ui` names the issuer at `issuer_url` instead, as a config
    /// edited after people signed in names it.
    pub(crate) fn app_signing_in_at(&self, issuer_url: &str) -> Router {
        let mut params = sign_in_params(&self.issuer.issuer());
        issuer_url.clone_into(&mut params.issuer_url);
        app_over(
            &self.issuer,
            &self.clock,
            &roles(),
            params,
            crate::admin_api::test_support::source(1_000, &[]),
            unreachable_admin(),
        )
    }

    /// Signs `claims` in through the issuer, which has `browser` carry out the whole flow, and gives the answer
    /// of the callback.
    pub(crate) async fn sign_in(
        &self,
        browser: &mut Browser,
        claims: Value,
        return_to: Option<&str>,
    ) -> Reply {
        self.issuer.sign_in_as(&claims);
        let start = match return_to {
            Some(path) => format!(
                "/ui/auth/login?return={}",
                ostrel_testkit::oidc::percent_encode(path)
            ),
            None => "/ui/auth/login".to_owned(),
        };
        let started = browser.get(&self.app, &start).await;
        assert_eq!(started.status, StatusCode::SEE_OTHER, "{}", started.body);
        let back = self
            .issuer
            .sign_in(started.location().expect("the login redirects"));
        let callback = back
            .strip_prefix(PUBLIC_URL)
            .unwrap_or_else(|| panic!("the issuer sends the browser back to {back}"));
        browser.get(&self.app, callback).await
    }
}

pub(crate) fn operator() -> Value {
    json!({"sub": "ann", "email": "ann@acme.example", "groups": ["ostrel-operators"]})
}

pub(crate) fn viewer() -> Value {
    json!({"sub": "vic", "email": "vic@acme.example", "groups": []})
}

pub(crate) fn admin() -> Value {
    json!({"sub": "root", "email": "root@acme.example", "groups": ["ostrel-admins"]})
}

pub(crate) fn without_role() -> Value {
    json!({"sub": "sam"})
}

/// What the UI answered.
#[derive(Debug, Clone)]
pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) bytes: Vec<u8>,
    pub(crate) body: String,
}

/// A cookie the UI set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetCookie {
    pub(crate) name: String,
    pub(crate) value: String,
    /// The text after the value, `; ` separated, as sent.
    pub(crate) attributes: String,
}

impl Reply {
    pub(crate) fn location(&self) -> Option<&str> {
        self.header("location")
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    pub(crate) fn cookies(&self) -> Vec<SetCookie> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .map(|line| {
                let line = line.to_str().unwrap();
                let (pair, attributes) = line.split_once("; ").unwrap_or((line, ""));
                let (name, value) = pair.split_once('=').unwrap();
                SetCookie {
                    name: name.to_owned(),
                    value: value.to_owned(),
                    attributes: attributes.to_owned(),
                }
            })
            .collect()
    }

    pub(crate) fn cookie(&self, name: &str) -> Option<SetCookie> {
        self.cookies()
            .into_iter()
            .find(|cookie| cookie.name == name)
    }
}

/// A browser: it sends the cookies the UI set, drops the ones the UI ends, and follows nothing by itself.
#[derive(Default, Clone)]
pub(crate) struct Browser {
    jar: BTreeMap<String, String>,
    pub(crate) host: Option<String>,
}

impl Browser {
    /// A browser that asks for `host`.
    pub(crate) fn on(host: &str) -> Self {
        Self {
            jar: BTreeMap::new(),
            host: Some(host.to_owned()),
        }
    }

    pub(crate) fn cookie(&self, name: &str) -> Option<&str> {
        self.jar.get(name).map(String::as_str)
    }

    pub(crate) fn hold(&mut self, name: &str, value: &str) {
        self.jar.insert(name.to_owned(), value.to_owned());
    }

    pub(crate) async fn get(&mut self, app: &Router, path: &str) -> Reply {
        self.send(app, Method::GET, path, &[], None).await
    }

    pub(crate) async fn post_form(
        &mut self,
        app: &Router,
        path: &str,
        origin: Option<&str>,
        form: &[(&str, &str)],
    ) -> Reply {
        self.send(app, Method::POST, path, form, origin).await
    }

    pub(crate) async fn send(
        &mut self,
        app: &Router,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
        origin: Option<&str>,
    ) -> Reply {
        self.send_with(app, method, path, form, origin, &[]).await
    }

    /// A request with a body the caller made, of the type it names.
    pub(crate) async fn send_raw_body(
        &mut self,
        app: &Router,
        method: Method,
        path: &str,
        origin: Option<&str>,
        (content_type, body): (&str, Vec<u8>),
        headers: &[(&str, &str)],
    ) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(CONTENT_TYPE, content_type);
        if !self.jar.is_empty() {
            let cookies: Vec<String> = self
                .jar
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            request = request.header(COOKIE, cookies.join("; "));
        }
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::from(body)).unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [10, 0, 0, 1],
                40_000,
            ))));
        self.answer(app, request).await
    }

    async fn answer(&mut self, app: &Router, request: Request<Body>) -> Reply {
        let response = app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap()
            .to_vec();
        let reply = Reply {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            bytes,
        };
        for cookie in reply.cookies() {
            if cookie.attributes.contains("Max-Age=0") {
                self.jar.remove(&cookie.name);
            } else {
                self.jar.insert(cookie.name, cookie.value);
            }
        }
        reply
    }

    pub(crate) async fn send_with(
        &mut self,
        app: &Router,
        method: Method,
        path: &str,
        form: &[(&str, &str)],
        origin: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        if !self.jar.is_empty() {
            let cookies: Vec<String> = self
                .jar
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            request = request.header(COOKIE, cookies.join("; "));
        }
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        if let Some(host) = &self.host {
            request = request.header(HOST, host);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = if form.is_empty() {
            Body::empty()
        } else {
            request = request.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
            let text: Vec<String> = form
                .iter()
                .map(|(name, value)| {
                    format!(
                        "{}={}",
                        ostrel_testkit::oidc::percent_encode(name),
                        ostrel_testkit::oidc::percent_encode(value)
                    )
                })
                .collect();
            Body::from(text.join("&"))
        };
        let mut request = request.body(body).unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [10, 0, 0, 1],
                40_000,
            ))));
        let response = app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap()
            .to_vec();
        let reply = Reply {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            bytes,
        };
        for cookie in reply.cookies() {
            if cookie.attributes.contains("Max-Age=0") {
                self.jar.remove(&cookie.name);
            } else {
                self.jar.insert(cookie.name, cookie.value);
            }
        }
        reply
    }
}

/// The CSRF token a page hands to htmx.
pub(crate) fn csrf_token_of(page: &str) -> String {
    let (_before, after) = page
        .split_once("hx-headers='{\"X-CSRF-Token\": \"")
        .expect("the page holds a CSRF token");
    after.split_once('"').expect("the token ends").0.to_owned()
}

/// What no page of the UI may hold: a script or a style written into the page, an event handler, a
/// `javascript:` address, and any element of the reference that draws a series over time.
pub(crate) fn assert_no_inline_code_and_no_series(page: &str, what: &str) {
    let lower = page.to_ascii_lowercase();
    assert!(!lower.contains("<style"), "{what} holds a style element");
    assert!(!lower.contains(" style="), "{what} holds a style attribute");
    assert!(
        !lower.contains("javascript:"),
        "{what} holds a javascript: address"
    );
    for chunk in lower.split("<script").skip(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        assert!(
            tag.contains(" src="),
            "{what} holds a script with no src: {tag}"
        );
    }
    assert!(
        !holds_event_handler(&lower),
        "{what} holds an event handler attribute"
    );
    for series in ["spark", "traffic-chart", "class=\"chart", " chart\""] {
        assert!(
            !lower.contains(series),
            "{what} draws a series over time: {series}"
        );
    }
}

fn holds_event_handler(lower: &str) -> bool {
    lower.match_indices(" on").any(|(at, _)| {
        let name = lower.get(at + 3..).unwrap_or("");
        let letters = name.chars().take_while(char::is_ascii_lowercase).count();
        letters > 0 && name.chars().nth(letters) == Some('=')
    })
}
