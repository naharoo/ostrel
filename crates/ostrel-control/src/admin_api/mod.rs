//! The Admin API of the control port: the contract check and push endpoints.

mod audit;
mod request;
mod response;

#[cfg(test)]
mod test_support;

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::SystemTime;

use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use ostrel_auth::control::{ControlAuth, ControlAuthError, ControlPrincipal};
use ostrel_auth::token_issuers::BearerToken;
use ostrel_core::audit::AuditLog;
use ostrel_registry::pipeline::{CheckReport, PipelineError, PushMode, PushReport, PushRequest};

use self::audit::Actor;
use self::response::{ContractResponse, ProblemResponse};

pub const CONTRACT_CHECK_PATH: &str = "/api/v1/contracts:check";
pub const CONTRACT_PUSH_PATH: &str = "/api/v1/contracts:push";

/// Reads the current time; `SystemTime::now` in production.
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// The answer of a contract check or push.
type PipelineAnswer<T> = Pin<Box<dyn Future<Output = Result<T, PipelineError>> + Send>>;

/// The contract check the control port runs.
#[derive(Clone)]
pub struct ContractCheck {
    call: Arc<dyn Fn(ControlPrincipal, PushRequest) -> PipelineAnswer<CheckReport> + Send + Sync>,
}

impl ContractCheck {
    /// A check the given function answers.
    pub fn new(
        call: impl Fn(ControlPrincipal, PushRequest) -> PipelineAnswer<CheckReport>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            call: Arc::new(call),
        }
    }

    /// Checks the contract the principal asked about.
    pub async fn check(
        &self,
        principal: ControlPrincipal,
        request: PushRequest,
    ) -> Result<CheckReport, PipelineError> {
        (self.call)(principal, request).await
    }
}

/// The contract push the control port runs.
#[derive(Clone)]
pub struct ContractPush {
    call: Arc<dyn Fn(ControlPrincipal, PushRequest) -> PipelineAnswer<PushReport> + Send + Sync>,
}

impl ContractPush {
    /// A push the given function answers.
    pub fn new(
        call: impl Fn(ControlPrincipal, PushRequest) -> PipelineAnswer<PushReport>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            call: Arc::new(call),
        }
    }

    /// Pushes the contract the principal asked about.
    pub async fn push(
        &self,
        principal: ControlPrincipal,
        request: PushRequest,
    ) -> Result<PushReport, PipelineError> {
        (self.call)(principal, request).await
    }
}

/// What the Admin API needs to answer a request.
#[derive(Clone)]
pub struct AdminApiState {
    /// The control auth that verifies the bearer token and resolves the role.
    pub auth: Arc<ControlAuth>,
    pub check: ContractCheck,
    pub push: ContractPush,
    /// The clock the token's claims are checked against.
    pub now: WallClock,
    /// Where the control port's audit records go.
    pub audit: Arc<AuditLog>,
}

/// The Admin API's routes.
pub fn router(state: AdminApiState) -> Router {
    Router::new()
        .route(CONTRACT_CHECK_PATH, post(check_contract))
        .route(CONTRACT_PUSH_PATH, post(push_contract))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(state)
}

/// Which of the two contract endpoints a request addresses.
enum Operation {
    Check,
    Push,
}

async fn check_contract(State(state): State<AdminApiState>, request: Request) -> Response {
    contract_endpoint(state, request, Operation::Check).await
}

async fn push_contract(State(state): State<AdminApiState>, request: Request) -> Response {
    contract_endpoint(state, request, Operation::Push).await
}

async fn contract_endpoint(
    state: AdminApiState,
    request: Request,
    operation: Operation,
) -> Response {
    let token = bearer_token(&request);
    let ip = peer_address(&request);
    let caller = match authenticate(&state, token, ip).await {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let upload = match request::read(request).await {
        Ok(upload) => upload,
        Err(refused) => return response::upload_problem(&refused).into_response(),
    };
    let pipeline_request = PushRequest {
        package: upload.package.clone(),
        descriptor_set: upload.descriptor_set.clone(),
        mode: if upload.force {
            PushMode::Force
        } else {
            PushMode::Normal
        },
    };
    match operation {
        Operation::Check => match state.check.check(caller.principal, pipeline_request).await {
            Ok(report) => Json(ContractResponse::checked(&report)).into_response(),
            Err(error) => failure(&state, &error, &caller.actor, &upload.package).await,
        },
        Operation::Push => match state.push.push(caller.principal, pipeline_request).await {
            Ok(report) => {
                let details = report.checked.change_summary();
                if upload.force {
                    audit::record_forced_push(
                        &state.audit,
                        &caller.actor,
                        &upload.package,
                        &details,
                    )
                    .await;
                } else {
                    audit::record_push(&state.audit, &caller.actor, &upload.package, &details)
                        .await;
                }
                Json(ContractResponse::pushed(&report)).into_response()
            }
            Err(error) => failure(&state, &error, &caller.actor, &upload.package).await,
        },
    }
}

/// Who a request comes from.
struct Caller {
    principal: ControlPrincipal,
    actor: Actor,
}

async fn authenticate(
    state: &AdminApiState,
    token: Result<BearerToken, String>,
    ip: Option<String>,
) -> Result<Caller, Response> {
    let token = match token {
        Ok(token) => token,
        Err(detail) => {
            let actor = Actor::unauthenticated(ip);
            audit::record_control_denied(&state.audit, &actor, &detail).await;
            return Err(unauthorized(detail));
        }
    };
    match state.auth.authenticate(&token, (state.now)()).await {
        Ok(principal) => Ok(Caller {
            actor: Actor {
                subject: principal.subject.clone(),
                ip,
            },
            principal,
        }),
        Err(error) => Err(match error {
            ControlAuthError::NoRole { subject } => {
                let actor = Actor { subject, ip };
                audit::record_control_denied(&state.audit, &actor, NO_ROLE_DETAIL).await;
                forbidden(NO_ROLE_DETAIL.to_owned())
            }
            ControlAuthError::Token(_) | ControlAuthError::MissingSubject => {
                let actor = Actor::unauthenticated(ip);
                audit::record_control_denied(&state.audit, &actor, &error.to_string()).await;
                unauthorized(INVALID_TOKEN_DETAIL.to_owned())
            }
        }),
    }
}

/// The message a request whose token grants no role is refused with.
const NO_ROLE_DETAIL: &str = "the bearer token grants no control role";

/// The message a request whose bearer token does not verify is refused with. Naming what refused the token
/// would tell a caller that cannot authenticate which issuers the port trusts, which attributes it requires and
/// whether a token merely expired, so the cause reaches the audit log alone.
const INVALID_TOKEN_DETAIL: &str = "the bearer token is not valid";

fn bearer_token(request: &Request) -> Result<BearerToken, String> {
    let Some(header) = request.headers().get(AUTHORIZATION) else {
        return Err("the request has no bearer token".to_owned());
    };
    let Ok(header) = header.to_str() else {
        return Err("the Authorization header is not text".to_owned());
    };
    let Some((scheme, token)) = header.split_once(' ') else {
        return Err("the Authorization header carries no bearer token".to_owned());
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return Err("the Authorization header does not carry a bearer token".to_owned());
    }
    let token = token.trim();
    if token.is_empty() {
        return Err("the Authorization header carries no bearer token".to_owned());
    }
    Ok(BearerToken::new(token.to_owned()))
}

fn peer_address(request: &Request) -> Option<String> {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| peer.ip().to_string())
}

async fn failure(
    state: &AdminApiState,
    error: &PipelineError,
    actor: &Actor,
    package: &str,
) -> Response {
    let failure = response::pipeline_failure(error, package);
    if failure.ownership_denied {
        audit::record_ownership_denied(&state.audit, actor, package, &failure.detail).await;
    }
    failure.problem.into_response()
}

fn unauthorized(detail: String) -> Response {
    let mut response = ProblemResponse::new(
        response::UNAUTHORIZED,
        "Unauthorized",
        StatusCode::UNAUTHORIZED,
        detail,
    )
    .into_response();
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

fn forbidden(detail: String) -> Response {
    ProblemResponse::new(
        response::FORBIDDEN,
        "Forbidden",
        StatusCode::FORBIDDEN,
        detail,
    )
    .into_response()
}

async fn not_found() -> Response {
    ProblemResponse::new(
        response::NOT_FOUND,
        "Not found",
        StatusCode::NOT_FOUND,
        "the Admin API does not serve this path".to_owned(),
    )
    .into_response()
}

async fn method_not_allowed() -> Response {
    ProblemResponse::new(
        response::METHOD_NOT_ALLOWED,
        "Method not allowed",
        StatusCode::METHOD_NOT_ALLOWED,
        "the Admin API serves this path with another method".to_owned(),
    )
    .into_response()
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
