//! The MCP server: lists the tools the caller's role holds and runs a call as one in-process request of the
//! Admin API, so that what a tool answers is what its route answers.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use ostrel_core::audit::AuditLog;
use rmcp::ErrorData;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool as McpTool,
};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::Value;
use tower::ServiceExt;

use super::tools::{Args, CANCEL_CALL, Plan, TOOLS, Tool, WRITE_TOOLS, clip};
use crate::admin_api::{
    Authenticated, InProcess, MCP_SURFACE, ToolCall, ToolOutcome, record_tool_call,
};

const INSTRUCTIONS: &str = "Read the state of an Ostrel cluster: its contracts, ops, registrations, calls, nodes and, for admins, its configuration and audit log. Times are microseconds since the Unix epoch and lists are `{items, next}`, paged with `cursor`. Payloads of calls are never available here.";

/// What the handler of every request shares.
pub(super) struct Shared {
    pub(super) admin: Router,
    pub(super) audit: Arc<AuditLog>,
    pub(super) allow_writes: bool,
}

#[derive(Clone)]
pub(super) struct Server {
    pub(super) shared: Arc<Shared>,
}

fn caller_of(
    context: &RequestContext<RoleServer>,
) -> Option<(Authenticated, axum::http::HeaderMap)> {
    let parts = context.extensions.get::<axum::http::request::Parts>()?;
    let caller = parts.extensions.get::<Authenticated>()?.clone();
    Some((caller, parts.headers.clone()))
}

impl Shared {
    fn tools_for(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let Some((caller, _headers)) = caller_of(context) else {
            return Err(ErrorData::internal_error(
                "the request carries no caller",
                None,
            ));
        };
        let role = caller.principal.role;
        let tools = self
            .offered()
            .filter(|tool| role.holds(tool.role))
            .map(|tool| McpTool::new(tool.name, tool.description(), tool.input_schema()))
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    fn offered(&self) -> impl Iterator<Item = &'static Tool> {
        let writes: &'static [Tool] = if self.allow_writes { WRITE_TOOLS } else { &[] };
        TOOLS.iter().chain(writes)
    }

    async fn ask(
        &self,
        caller: &Authenticated,
        headers: &axum::http::HeaderMap,
        plan: Plan,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(plan.method.clone())
            .uri(&plan.target);
        if let Some(traceparent) = headers.get("traceparent") {
            builder = builder.header("traceparent", traceparent);
        }
        let body = match &plan.body {
            Some(body) => {
                builder = builder.header(CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let Ok(mut request) = builder.body(body) else {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({"detail": "the request to the control plane could not be made"}),
            );
        };
        request.extensions_mut().insert(InProcess {
            principal: caller.principal.clone(),
            source: caller.source,
            surface: MCP_SURFACE,
        });
        let Ok(response) = self.admin.clone().oneshot(request).await;
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap_or_default();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (parts.status, value)
    }

    fn record(
        &self,
        caller: &Authenticated,
        tool: &str,
        outcome: ToolOutcome,
        detail: Option<&str>,
    ) {
        record_tool_call(
            &self.audit,
            caller,
            &ToolCall {
                tool,
                outcome,
                detail,
            },
        );
    }
}

fn refusal(text: impl Into<String>) -> CallToolResponse {
    CallToolResult::error(vec![ContentBlock::text(text)]).into()
}

fn answer(value: Value) -> CallToolResponse {
    let mut result = CallToolResult::success(vec![ContentBlock::text(value.to_string())]);
    if value.is_object() {
        result.structured_content = Some(value);
    }
    result.into()
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("ostrel", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        std::future::ready(self.shared.tools_for(&context))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some((caller, headers)) = caller_of(&context) else {
            return Err(ErrorData::internal_error(
                "the request carries no caller",
                None,
            ));
        };
        let name = request.name.as_ref();
        let shown = clip(name);
        if name == CANCEL_CALL && !self.shared.allow_writes {
            let detail = "`cancel_call` is not available: `control.mcp.allow_writes` is false";
            self.shared
                .record(&caller, &shown, ToolOutcome::Refused, Some(detail));
            return Ok(refusal(detail));
        }
        let Some(tool) = self.shared.offered().find(|tool| tool.name == name) else {
            let detail = format!("there is no tool `{shown}`");
            self.shared
                .record(&caller, &shown, ToolOutcome::Refused, Some(&detail));
            return Err(ErrorData::invalid_params(detail, None));
        };
        let args: Args = request.arguments.unwrap_or_default();
        let plan = match tool.plan(&args) {
            Ok(plan) => plan,
            Err(detail) => {
                self.shared
                    .record(&caller, name, ToolOutcome::Refused, Some(&detail));
                return Ok(refusal(detail));
            }
        };
        let (status, body) = self.shared.ask(&caller, &headers, plan).await;
        if status.is_success() {
            self.shared
                .record(&caller, name, ToolOutcome::Answered(status.as_u16()), None);
            return Ok(answer(body));
        }
        let detail = body.get("detail").and_then(Value::as_str).map_or_else(
            || format!("the control plane answered {status}"),
            str::to_owned,
        );
        let outcome = match status {
            refused if refused.is_client_error() => ToolOutcome::RouteRefused(refused.as_u16()),
            StatusCode::SERVICE_UNAVAILABLE
                if body.get("type").and_then(Value::as_str)
                    == Some("urn:ostrel:control:unconfirmed") =>
            {
                ToolOutcome::Unconfirmed
            }
            _other => ToolOutcome::Answered(status.as_u16()),
        };
        self.shared.record(&caller, name, outcome, Some(&detail));
        Ok(refusal(format!("{status}: {detail}")))
    }
}
