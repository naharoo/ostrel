//! What the MCP endpoint takes of the Admin API's gate: who a request is, as a bearer token says, and the record
//! of a tool call.

use std::future::Future;

use axum::extract::Request;
use axum::response::Response;
use ostrel_auth::control::ControlPrincipal;
use ostrel_core::audit::{AuditAction, AuditOutcome};

use super::audit::{self, Actor, Trace};
use super::{Arrival, Gate, NO_ROLE_DETAIL, authenticate, bearer_token, forbidden};
use crate::Source;

/// The surface of what an MCP client asks.
pub(crate) const MCP_SURFACE: &str = "mcp";

/// A caller whose bearer token verified.
#[derive(Clone)]
pub(crate) struct Authenticated {
    pub(crate) principal: ControlPrincipal,
    pub(crate) source: Source,
    actor: Actor,
}

/// Who is calling the control port's MCP endpoint, or the refusal to answer with. The refusals are the Admin
/// API's own, audited with the surface `mcp`.
pub(crate) fn authenticate_request<'a>(
    gate: &'a Gate<'a>,
    request: &Request,
) -> impl Future<Output = Result<Authenticated, Response>> + Send + 'a {
    let source = gate.source.locate(request);
    let arrival = Arrival {
        source,
        trace: Trace::of(request.headers()),
        surface: MCP_SURFACE,
    };
    let token = bearer_token(request);
    async move {
        let caller = authenticate(gate, token, arrival).await?;
        if caller.principal.role.is_none() {
            audit::record_control_denied(gate.audit, &caller.actor, NO_ROLE_DETAIL);
            return Err(forbidden(NO_ROLE_DETAIL.to_owned()));
        }
        Ok(Authenticated {
            principal: caller.principal,
            source,
            actor: caller.actor,
        })
    }
}

/// What came of a tool call, as its record keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolOutcome {
    /// The tool ran and the route answered, with this status.
    Answered(u16),
    /// The tool was refused before its route was asked.
    Refused,
    /// The route refused the call, with this 4xx status: the caller lacks the role, or what it asked is wrong.
    RouteRefused(u16),
    /// A write the Backend may have applied.
    Unconfirmed,
}

/// A tool call, as its record names it.
pub(crate) struct ToolCall<'a> {
    pub(crate) tool: &'a str,
    pub(crate) outcome: ToolOutcome,
    pub(crate) detail: Option<&'a str>,
}

/// Records a tool call of `caller`, whatever came of it.
pub(crate) fn record_tool_call(
    log: &ostrel_core::audit::AuditLog,
    caller: &Authenticated,
    call: &ToolCall<'_>,
) {
    let (outcome, status) = match call.outcome {
        ToolOutcome::Answered(status) => (AuditOutcome::Accepted, status.to_string()),
        ToolOutcome::Refused => (AuditOutcome::Denied, String::new()),
        ToolOutcome::RouteRefused(status) => (AuditOutcome::Denied, status.to_string()),
        ToolOutcome::Unconfirmed => (AuditOutcome::Unconfirmed, "503".to_owned()),
    };
    let mut details = Vec::new();
    if !status.is_empty() {
        details.push(("status", status));
    }
    if let Some(detail) = call.detail {
        details.push(("detail", detail.to_owned()));
    }
    audit::record_named_public(
        log,
        AuditAction::McpToolCalled,
        outcome,
        &caller.actor,
        call.tool,
        details,
    );
}
