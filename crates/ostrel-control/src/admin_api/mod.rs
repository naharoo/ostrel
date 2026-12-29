//! The Admin API of the control port: the contract check and push endpoints and the reads.

mod audit;
pub(crate) use self::audit::Trace;
mod audit_events;
mod bulk_cancel;
mod call_cancel;
mod call_detail;
mod calls;
mod clients;
mod command_body;
pub(crate) mod config;
mod contract_deletion;
mod contracts;
mod counts;
mod dedup;
mod diff;
mod identity;
mod listeners;
mod login;
mod mcp_gate;
mod nodes;
mod ops;
mod path;
mod payload;
mod query;
mod reads;
mod registration_removal;
mod registrations;
mod request;
mod response;
mod revisions;
mod shards;
mod writes;

#[cfg(test)]
pub(crate) mod test_support;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::SystemTime;

use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, post};
use ostrel_auth::client::RateLimited;
use ostrel_auth::control::{ControlAuth, ControlAuthError, ControlPrincipal, ControlRole};
use ostrel_auth::token_issuers::BearerToken;
use ostrel_core::audit::AuditLog;
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface, UnreadableBearer};
use ostrel_registry::pipeline::{CheckReport, PipelineError, PushMode, PushReport, PushRequest};

use self::audit::Actor;
use self::response::{ContractResponse, ProblemResponse};
use crate::{ClientSource, Source};

pub use self::login::{LoginDiscovery, login_route};
pub(crate) use self::mcp_gate::{
    Authenticated, MCP_SURFACE, ToolCall, ToolOutcome, authenticate_request, record_tool_call,
};
pub use self::reads::{AdminReads, OpView, PayloadAsked, Read, ReadError, ReadFuture};
pub use self::writes::{
    AdminWrites, BulkCancelled, BulkProgress, CancelAnswer, ContractDeletion, RemovedRegistration,
    Write, WriteError, WriteFuture, WriteTasks,
};

pub const CONTRACT_CHECK_PATH: &str = "/api/v1/contracts:check";
pub const CONTRACT_PUSH_PATH: &str = "/api/v1/contracts:push";
const ME_PATH: &str = "/api/v1/me";
const AUDIT_PATH: &str = "/api/v1/audit";
const CALLS_PATH: &str = "/api/v1/calls";
const CALLS_CANCEL_PATH: &str = "/api/v1/calls:cancel";
const CALL_PATH: &str = "/api/v1/calls/{id}";
const CALL_PAYLOAD_PATH: &str = "/api/v1/calls/{id}/payload";
const CONFIG_PATH: &str = "/api/v1/config";
const COUNTS_PATH: &str = "/api/v1/counts";
const NODES_PATH: &str = "/api/v1/nodes";
const SHARDS_PATH: &str = "/api/v1/shards";
const LISTENERS_PATH: &str = "/api/v1/listeners";
const CLIENTS_PATH: &str = "/api/v1/clients";
const DEDUP_PATH: &str = "/api/v1/dedup";
const CONTRACTS_PATH: &str = "/api/v1/contracts";
const CONTRACT_PATH: &str = "/api/v1/contracts/{pkg}";
const REVISIONS_PATH: &str = "/api/v1/contracts/{pkg}/revisions";
const REVISION_PATH: &str = "/api/v1/contracts/{pkg}/revisions/{n}";
const DIFF_PATH: &str = "/api/v1/contracts/{pkg}/revisions/{n}/diff";
const OPS_PATH: &str = "/api/v1/ops";
const OP_PATH: &str = "/api/v1/ops/{op}";
const REGISTRATIONS_PATH: &str = "/api/v1/registrations";
const REGISTRATION_PATH: &str = "/api/v1/registrations/{reg_id}";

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
    pub reads: AdminReads,
    pub writes: AdminWrites,
    /// Counts the tokens the port refuses.
    pub failures: AuthFailures,
    /// Where requests come from, and how many refused credentials a source may send.
    pub source: ClientSource,
}

/// The method a route answers.
#[derive(Clone, Copy)]
enum Verb {
    Get,
    Post,
    Delete,
}

/// What a route asks of the principal of a request.
#[derive(Clone, Copy)]
enum Access {
    /// The principal holds this role or a higher one.
    Role(ControlRole),
    /// Any principal whose bearer token verifies, with or without a role: the route decides further itself.
    Authenticated,
}

impl From<ControlRole> for Access {
    fn from(role: ControlRole) -> Self {
        Self::Role(role)
    }
}

/// A route that answers a request once its principal has the access the route declares.
fn gated<H, Fut>(verb: Verb, required: impl Into<Access>, handler: H) -> MethodRouter<AdminApiState>
where
    H: Fn(AdminApiState, Caller, Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Response> + Send + 'static,
{
    let required = required.into();
    let serve = move |State(state): State<AdminApiState>, request: Request| {
        let handler = handler.clone();
        let method = request.method().clone();
        let path = request.uri().path().to_owned();
        let token = bearer_token(&request);
        let in_process = request.extensions().get::<InProcess>().cloned();
        let arrival = Arrival {
            source: state.source.locate(&request),
            trace: Trace::of(request.headers()),
            surface: audit::SURFACE,
        };
        async move {
            match authorize(&state, token, in_process, arrival, required, &method, &path).await {
                Ok(caller) => handler(state, caller, request).await,
                Err(refusal) => refusal,
            }
        }
    };
    match verb {
        Verb::Get => get(serve),
        Verb::Post => post(serve),
        Verb::Delete => delete(serve),
    }
}

/// The Admin API's routes. Every route declares the access it needs, through `gated`.
pub fn router(state: AdminApiState) -> Router {
    Router::new()
        .route(
            CONTRACT_CHECK_PATH,
            gated(Verb::Post, Access::Authenticated, check_contract),
        )
        .route(
            CONTRACT_PUSH_PATH,
            gated(Verb::Post, Access::Authenticated, push_contract),
        )
        .route(
            ME_PATH,
            gated(
                Verb::Get,
                identity::ME_ROLE,
                |_state, caller, _request| {
                    std::future::ready(identity::me(&caller, identity::ME_ROLE))
                },
            ),
        )
        .route(
            CALLS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { calls::calls(&state, request.uri()).await },
            ),
        )
        .route(
            CALL_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    call_detail::call_detail(&state, request).await
                },
            ),
        )
        .route(
            CALL_PAYLOAD_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, caller, request| async move {
                    payload::payload(&state, &caller, request).await
                },
            ),
        )
        .route(
            OPS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { ops::ops(&state, request.uri()).await },
            ),
        )
        .route(
            OP_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { ops::op_detail(&state, request).await },
            ),
        )
        .route(
            COUNTS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { counts::counts(&state, request.uri()).await },
            ),
        )
        .route(
            CONFIG_PATH,
            gated(
                Verb::Get,
                ControlRole::Admin,
                |state, _caller, _request| async move { config::config(&state).await },
            ),
        )
        .route(
            AUDIT_PATH,
            gated(
                Verb::Get,
                ControlRole::Admin,
                |state, _caller, request| async move {
                    audit_events::audit_events(&state, request.uri()).await
                },
            ),
        )
        .merge(listing_routes())
        .merge(contract_routes())
        .merge(write_routes())
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(state)
}

/// The routes that list what the Backend, the config or the client registry hold.
fn listing_routes() -> Router<AdminApiState> {
    Router::new()
        .route(
            REGISTRATIONS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    registrations::registrations(&state, request.uri()).await
                },
            ),
        )
        .route(
            NODES_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { nodes::nodes(&state, request.uri()).await },
            ),
        )
        .route(
            SHARDS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { shards::shards(&state, request.uri()).await },
            ),
        )
        .route(
            LISTENERS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    listeners::listeners(&state, request.uri()).await
                },
            ),
        )
        .route(
            CLIENTS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { clients::clients(&state, request.uri()).await },
            ),
        )
        .route(
            DEDUP_PATH,
            gated(
                Verb::Get,
                ControlRole::Operator,
                |state, _caller, request| async move { dedup::dedup(&state, request.uri()).await },
            ),
        )
}

/// The routes that read the contracts and their revisions.
fn contract_routes() -> Router<AdminApiState> {
    Router::new()
        .route(
            CONTRACTS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    contracts::contracts(&state, request.uri()).await
                },
            ),
        )
        .route(
            CONTRACT_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    contracts::contract_detail(&state, request).await
                },
            ),
        )
        .route(
            REVISIONS_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    revisions::revisions(&state, request).await
                },
            ),
        )
        .route(
            REVISION_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move {
                    revisions::revision_detail(&state, request).await
                },
            ),
        )
        .route(
            DIFF_PATH,
            gated(
                Verb::Get,
                ControlRole::Viewer,
                |state, _caller, request| async move { diff::diff(&state, request).await },
            ),
        )
}

/// The routes that change what the Backend holds, each audited whether it is allowed or refused.
fn write_routes() -> Router<AdminApiState> {
    Router::new()
        .route(
            CALLS_CANCEL_PATH,
            gated(
                Verb::Post,
                ControlRole::Operator,
                |state, caller, request| async move {
                    bulk_cancel::bulk_cancel(&state, &caller, request).await
                },
            ),
        )
        .route(
            CONTRACT_PATH,
            gated(
                Verb::Delete,
                ControlRole::Admin,
                |state, caller, request| async move {
                    contract_deletion::delete_contract(&state, &caller, request).await
                },
            ),
        )
        .route(
            REGISTRATION_PATH,
            gated(
                Verb::Delete,
                ControlRole::Operator,
                |state, caller, request| async move {
                    registration_removal::remove_registration(&state, &caller, request).await
                },
            ),
        )
        .route(
            CALL_PATH,
            gated(
                Verb::Post,
                ControlRole::Operator,
                |state, caller, request| async move {
                    call_cancel::cancel_call(&state, &caller, request).await
                },
            ),
        )
}

/// Which of the two contract endpoints a request addresses.
enum Operation {
    Check,
    Push,
}

async fn check_contract(state: AdminApiState, caller: Caller, request: Request) -> Response {
    contract_endpoint(state, caller, request, Operation::Check).await
}

async fn push_contract(state: AdminApiState, caller: Caller, request: Request) -> Response {
    contract_endpoint(state, caller, request, Operation::Push).await
}

async fn contract_endpoint(
    state: AdminApiState,
    caller: Caller,
    request: Request,
    operation: Operation,
) -> Response {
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
            Err(error) => failure(&state, &error, &caller.actor, &upload.package),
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
                    );
                } else {
                    audit::record_push(&state.audit, &caller.actor, &upload.package, &details);
                }
                Json(ContractResponse::pushed(&report)).into_response()
            }
            Err(error) => failure(&state, &error, &caller.actor, &upload.package),
        },
    }
}

/// Who a request comes from.
struct Caller {
    principal: ControlPrincipal,
    actor: Actor,
}

/// A person the UI has signed in, whose request the UI asks of the routes in process. Only code of this process
/// can put it on a request, so a request that came over the wire never carries it.
#[derive(Clone)]
pub(crate) struct InProcess {
    pub principal: ControlPrincipal,
    pub source: Source,
    /// The surface the person came through, which the records of what they ask name: `ui` or `mcp`.
    pub surface: &'static str,
}

/// Where a request came from, which trace it belongs to and the surface its records name.
struct Arrival {
    source: Source,
    trace: Trace,
    surface: &'static str,
}

/// The caller of a request whose principal has the `required` access, or the refusal to answer with.
async fn authorize(
    state: &AdminApiState,
    token: Result<BearerToken, Unreadable>,
    in_process: Option<InProcess>,
    arrival: Arrival,
    required: Access,
    method: &Method,
    path: &str,
) -> Result<Caller, Response> {
    let caller = match in_process {
        Some(in_process) => Caller {
            actor: Actor {
                subject: in_process.principal.subject.clone(),
                ip: in_process.source.text(),
                verified: true,
                trace: arrival.trace,
                surface: in_process.surface,
            },
            principal: in_process.principal,
        },
        None => authenticate(&state.gate(), token, arrival).await?,
    };
    let Access::Role(required) = required else {
        return Ok(caller);
    };
    if caller.principal.holds(required) {
        return Ok(caller);
    }
    let Some(held) = caller.principal.role else {
        audit::record_control_denied(&state.audit, &caller.actor, NO_ROLE_DETAIL);
        return Err(forbidden(NO_ROLE_DETAIL.to_owned()));
    };
    let reason = format!("the `{required}` role is required and the bearer token grants `{held}`");
    let detail =
        format!("{method} {path} needs the `{required}` role and the bearer token grants `{held}`");
    audit::record_control_denied(&state.audit, &caller.actor, &detail);
    Err(forbidden(reason))
}

async fn authenticate(
    gate: &Gate<'_>,
    token: Result<BearerToken, Unreadable>,
    arrival: Arrival,
) -> Result<Caller, Response> {
    let Arrival {
        source,
        trace,
        surface,
    } = arrival;
    let ip = source.text();
    let token = match token {
        Ok(token) => token,
        Err(_unread) if gate.auth.asks_no_token() => BearerToken::new(String::new()),
        Err(unreadable) => {
            gate.failures
                .refused(AuthSurface::Control, unreadable.kind.reason());
            let actor = Actor::unauthenticated(ip, trace, surface);
            audit::record_control_denied(gate.audit, &actor, unreadable.detail);
            let charged = match unreadable.kind {
                UnreadableBearer::Absent => Ok(()),
                UnreadableBearer::NotText
                | UnreadableBearer::NoToken
                | UnreadableBearer::NotBearer
                | UnreadableBearer::EmptyToken => gate.source.charge(source),
            };
            return Err(match charged {
                Ok(()) => unauthorized(unreadable.detail.to_owned()),
                Err(limited) => limited_response(gate.audit, &actor, limited),
            });
        }
    };
    match gate.auth.authenticate(&token, (gate.now)()).await {
        Ok(principal) => Ok(Caller {
            actor: Actor {
                subject: principal.subject.clone(),
                ip,
                verified: true,
                trace,
                surface,
            },
            principal,
        }),
        Err(error) => Err(match error {
            ControlAuthError::NoRole { subject } => {
                let actor = Actor {
                    subject,
                    ip,
                    verified: true,
                    trace,
                    surface,
                };
                audit::record_control_denied(gate.audit, &actor, NO_ROLE_DETAIL);
                forbidden(NO_ROLE_DETAIL.to_owned())
            }
            ControlAuthError::Token(_) | ControlAuthError::MissingSubject => {
                if let Some(reason) = AuthFailureReason::of_control(&error) {
                    gate.failures.refused(AuthSurface::Control, reason);
                }
                let actor = Actor::unauthenticated(ip, trace, surface);
                audit::record_control_denied(gate.audit, &actor, &error.to_string());
                match gate.source.charge(source) {
                    Ok(()) => unauthorized(INVALID_TOKEN_DETAIL.to_owned()),
                    Err(limited) => limited_response(gate.audit, &actor, limited),
                }
            }
        }),
    }
}

/// What it takes to say who a request is: the pieces of a control port that verify a bearer token.
pub struct Gate<'a> {
    pub auth: &'a ControlAuth,
    pub now: &'a WallClock,
    pub audit: &'a AuditLog,
    pub failures: &'a AuthFailures,
    pub source: &'a ClientSource,
}

impl AdminApiState {
    fn gate(&self) -> Gate<'_> {
        Gate {
            auth: &self.auth,
            now: &self.now,
            audit: &self.audit,
            failures: &self.failures,
            source: &self.source,
        }
    }
}

/// The message a request whose token grants no role is refused with.
const NO_ROLE_DETAIL: &str = "the bearer token grants no control role";

/// The message a request whose bearer token does not verify is refused with. Naming what refused the token
/// would tell a caller that cannot authenticate which issuers the port trusts, which attributes it requires and
/// whether a token merely expired, so the cause reaches the audit log alone.
const INVALID_TOKEN_DETAIL: &str = "the bearer token is not valid";

/// Why a request carries no bearer token to verify, and what the caller is told of it.
struct Unreadable {
    kind: UnreadableBearer,
    detail: &'static str,
}

fn bearer_token(request: &Request) -> Result<BearerToken, Unreadable> {
    let Some(header) = request.headers().get(AUTHORIZATION) else {
        return Err(Unreadable {
            kind: UnreadableBearer::Absent,
            detail: "the request has no bearer token",
        });
    };
    let Ok(header) = header.to_str() else {
        return Err(Unreadable {
            kind: UnreadableBearer::NotText,
            detail: "the Authorization header is not text",
        });
    };
    let Some((scheme, token)) = header.split_once(' ') else {
        return Err(Unreadable {
            kind: UnreadableBearer::NoToken,
            detail: "the Authorization header carries no bearer token",
        });
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return Err(Unreadable {
            kind: UnreadableBearer::NotBearer,
            detail: "the Authorization header does not carry a bearer token",
        });
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(Unreadable {
            kind: UnreadableBearer::EmptyToken,
            detail: "the Authorization header carries no bearer token",
        });
    }
    Ok(BearerToken::new(token.to_owned()))
}

/// The answer to a source that has sent more refused credentials than it may: audited, and told when to come
/// back.
fn limited_response(log: &AuditLog, actor: &Actor, limited: RateLimited) -> Response {
    let seconds = limited.retry_after.as_secs() + u64::from(limited.retry_after.subsec_nanos() > 0);
    let seconds = seconds.max(1);
    let detail =
        format!("too many refused credentials came from this source; retry after {seconds} s");
    audit::record_control_denied(log, actor, &detail);
    let mut response = ProblemResponse::new(
        response::RATE_LIMITED,
        "Too many requests",
        StatusCode::TOO_MANY_REQUESTS,
        detail,
    )
    .into_response();
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from(seconds));
    response
}

fn failure(state: &AdminApiState, error: &PipelineError, actor: &Actor, package: &str) -> Response {
    let failure = response::pipeline_failure(error, package);
    if failure.ownership_denied {
        audit::record_ownership_denied(&state.audit, actor, package, &failure.detail);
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

pub(super) async fn method_not_allowed() -> Response {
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

#[cfg(test)]
#[path = "reads_test.rs"]
mod reads_test;

#[cfg(test)]
#[path = "calls_test.rs"]
pub(crate) mod calls_test;

#[cfg(test)]
#[path = "call_detail_test.rs"]
pub(crate) mod call_detail_test;

#[cfg(test)]
#[path = "ops_test.rs"]
pub(crate) mod ops_test;

#[cfg(test)]
#[path = "dedup_test.rs"]
pub(crate) mod dedup_test;

#[cfg(test)]
#[path = "clients_test.rs"]
pub(crate) mod clients_test;

#[cfg(test)]
#[path = "listeners_test.rs"]
pub(crate) mod listeners_test;

#[cfg(test)]
#[path = "nodes_test.rs"]
pub(crate) mod nodes_test;

#[cfg(test)]
#[path = "shards_test.rs"]
pub(crate) mod shards_test;

#[cfg(test)]
#[path = "registrations_test.rs"]
pub(crate) mod registrations_test;

#[cfg(test)]
#[path = "contracts_test.rs"]
pub(crate) mod contracts_test;

#[cfg(test)]
#[path = "revisions_test.rs"]
pub(crate) mod revisions_test;

#[cfg(test)]
#[path = "diff_test.rs"]
pub(crate) mod diff_test;

#[cfg(test)]
#[path = "call_cancel_test.rs"]
mod call_cancel_test;

#[cfg(test)]
#[path = "abandoned_request_test.rs"]
mod abandoned_request_test;
#[cfg(test)]
#[path = "body_limits_test.rs"]
mod body_limits_test;
#[cfg(test)]
#[path = "bulk_cancel_test.rs"]
mod bulk_cancel_test;
#[cfg(test)]
#[path = "no_effect_test.rs"]
mod no_effect_test;
#[cfg(test)]
#[path = "payload_test.rs"]
pub(crate) mod payload_test;
#[cfg(test)]
#[path = "refusal_records_test.rs"]
mod refusal_records_test;
#[cfg(test)]
#[path = "unconfirmed_write_test.rs"]
mod unconfirmed_write_test;

#[cfg(test)]
#[path = "counts_test.rs"]
mod counts_test;

#[cfg(test)]
#[path = "call_stream_test.rs"]
mod call_stream_test;

#[cfg(test)]
#[path = "in_process_test.rs"]
mod in_process_test;

#[cfg(test)]
#[path = "proxies_test.rs"]
mod proxies_test;

#[cfg(test)]
#[path = "audit_trace_test.rs"]
mod audit_trace_test;

#[cfg(test)]
#[path = "registration_removal_test.rs"]
mod registration_removal_test;

#[cfg(test)]
#[path = "contract_deletion_test.rs"]
mod contract_deletion_test;
