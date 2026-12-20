//! `GET /calls/{id}`: the record of one call.
//!
//! What leaves a call is decided here and nowhere else: every field of the record, of its init, of a branch and
//! of an attempt is named in a destructuring, so a field added to any of them does not compile until it is either
//! serialised or deliberately left out. A payload never leaves, nor the user token a call forwards, nor anything a
//! caller or a Responder wrote as free text beyond what an operator needs to follow the call.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use ostrel_core::call_listing::{
    AttemptRecord, BranchRecord, CallRecord, CancelMark, CollectRule, DecidedOutcome,
    DispatchedAttempt, StoppingMark,
};
use ostrel_core::stream_view::{ChannelView, StreamView};
use ostrel_gateway_proto::identifiers::{Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, ExchangePattern, Progress, TraceContext,
};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::Ts;
use serde::Serialize;

use super::AdminApiState;
use super::calls::{OutcomeBody, enum_name, state_name};
use super::path;
use super::response;

fn is_stream(pattern: ExchangePattern) -> bool {
    match pattern {
        ExchangePattern::RequestStream
        | ExchangePattern::StreamRequest
        | ExchangePattern::Channel => true,
        ExchangePattern::Unspecified | ExchangePattern::RequestResponse => false,
    }
}

const NO_SUCH_CALL: &str = "no call has this id";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallDetailBody {
    call_id: String,
    op: String,
    contract: String,
    revision: u32,
    content_hash: String,
    exchange_pattern: String,
    state: &'static str,
    tenant: String,
    scope: String,
    client_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    user_subject: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    user_issuer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    idempotency_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    traceparent: String,
    caller_node: String,
    stop_grace_us: u64,
    /// How long a streaming call may be idle before it ends; none for any other call.
    #[serde(skip_serializing_if = "Option::is_none")]
    idle_timeout_us: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pinned_group: String,
    admitted_at_unix_us: i64,
    deadline_unix_us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    wait_until_unix_us: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_unix_us: Option<i64>,
    span_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancel: Option<CancelBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    collect: Option<CollectBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<ProgressBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decided: Option<DecidedBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
    branches: Vec<BranchBody>,
    /// Where a streaming call's channels stand; never an item.
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<StreamBody>,
}

#[derive(Serialize)]
struct StreamBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    up: Option<ChannelBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    down: Option<ChannelBody>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChannelBody {
    last_seq: u64,
    bytes_sent: u64,
    granted_seq: u64,
    granted_bytes: u64,
    half_closed: bool,
}

impl From<ChannelView> for ChannelBody {
    fn from(view: ChannelView) -> Self {
        let ChannelView {
            last_seq,
            bytes_sent,
            granted_seq,
            granted_bytes,
            half_closed,
        } = view;
        Self {
            last_seq,
            bytes_sent,
            granted_seq,
            granted_bytes,
            half_closed,
        }
    }
}

impl From<StreamView> for StreamBody {
    fn from(view: StreamView) -> Self {
        let StreamView { up, down } = view;
        Self {
            up: up.map(Into::into),
            down: down.map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelBody {
    requested_at_unix_us: i64,
    reason: String,
    by: String,
}

#[derive(Serialize)]
struct CollectBody {
    rule: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    quorum: Option<u32>,
}

/// How far a call got and when it said so; the Responder's own message stays with the Responder.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    percent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at_unix_us: Option<i64>,
}

#[derive(Serialize)]
struct DecidedBody {
    outcome: OutcomeBody,
    branches: Vec<BranchResultBody>,
}

#[derive(Serialize)]
struct BranchResultBody {
    group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BranchBody {
    #[serde(skip_serializing_if = "String::is_empty")]
    branch: String,
    state: &'static str,
    current_attempt: u32,
    retries: u32,
    redeliveries: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_outcome: Option<OutcomeBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queued_group: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    passed_over: Vec<String>,
    dispatched: Vec<DispatchedBody>,
    attempts: Vec<AttemptBody>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DispatchedBody {
    attempt: u32,
    span_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AttemptBody {
    attempt: u32,
    group: String,
    reg_id: String,
    client_id: String,
    node_id: String,
    labels: BTreeMap<String, String>,
    claimed_at_unix_us: i64,
    lease_expires_at_unix_us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopping: Option<StoppingBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at_unix_us: Option<i64>,
    span_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StoppingBody {
    reason: String,
    since_unix_us: i64,
}

impl From<CancelMark> for CancelBody {
    fn from(mark: CancelMark) -> Self {
        let CancelMark {
            requested_at,
            reason,
            by,
        } = mark;
        Self {
            requested_at_unix_us: requested_at.unix_micros(),
            reason,
            by,
        }
    }
}

impl From<CollectRule> for CollectBody {
    fn from(rule: CollectRule) -> Self {
        match rule {
            CollectRule::All => Self {
                rule: "ALL",
                quorum: None,
            },
            CollectRule::FirstOk => Self {
                rule: "FIRST_OK",
                quorum: None,
            },
            CollectRule::Quorum(count) => Self {
                rule: "QUORUM",
                quorum: Some(count.get()),
            },
        }
    }
}

impl From<Progress> for ProgressBody {
    fn from(progress: Progress) -> Self {
        let Progress {
            percent,
            message: _,
            at,
        } = progress;
        Self {
            percent,
            at_unix_us: at.map(|at| at.seconds * 1_000_000 + i64::from(at.nanos) / 1_000),
        }
    }
}

impl From<BranchResult> for BranchResultBody {
    fn from(result: BranchResult) -> Self {
        let BranchResult {
            group,
            outcome,
            payload: _,
        } = result;
        Self {
            group,
            outcome: outcome.map(OutcomeBody::from),
        }
    }
}

impl From<DecidedOutcome> for DecidedBody {
    fn from(decided: DecidedOutcome) -> Self {
        let DecidedOutcome { outcome, branches } = decided;
        Self {
            outcome: outcome.into(),
            branches: branches.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<DispatchedAttempt> for DispatchedBody {
    fn from(dispatched: DispatchedAttempt) -> Self {
        let DispatchedAttempt {
            attempt,
            span_id,
            queued_at: _,
            unclaimed_end: _,
        } = dispatched;
        Self {
            attempt: attempt.get(),
            span_id: span_id.to_string(),
        }
    }
}

impl From<StoppingMark> for StoppingBody {
    fn from(mark: StoppingMark) -> Self {
        let StoppingMark { reason, since } = mark;
        Self {
            reason,
            since_unix_us: since.unix_micros(),
        }
    }
}

impl From<AttemptRecord> for AttemptBody {
    fn from(record: AttemptRecord) -> Self {
        let AttemptRecord {
            redelivered: _,
            attempt,
            group,
            reg_id,
            client_id,
            session_id: _,
            node_id,
            labels,
            claimed_at,
            lease_expires_at,
            stopping,
            outcome,
            ended_at,
            span_id,
        } = record;
        Self {
            attempt: attempt.get(),
            group: group.to_string(),
            reg_id: reg_id.to_string(),
            client_id,
            node_id: node_id.to_string(),
            labels,
            claimed_at_unix_us: claimed_at.unix_micros(),
            lease_expires_at_unix_us: lease_expires_at.unix_micros(),
            stopping: stopping.map(Into::into),
            outcome: outcome.map(Into::into),
            ended_at_unix_us: ended_at.map(Ts::unix_micros),
            span_id: span_id.to_string(),
        }
    }
}

impl From<BranchRecord> for BranchBody {
    fn from(record: BranchRecord) -> Self {
        let BranchRecord {
            branch,
            state,
            current_attempt,
            retries,
            redeliveries,
            pending_outcome,
            outcome,
            attempts,
            queued_group,
            passed_over,
            dispatched,
            scheduled_retries: _,
        } = record;
        Self {
            branch: match branch {
                Branch::Unicast => String::new(),
                Branch::Group(group) => group.to_string(),
            },
            state: state_name(state),
            current_attempt: current_attempt.get(),
            retries,
            redeliveries,
            pending_outcome: pending_outcome.map(Into::into),
            outcome: outcome.map(Into::into),
            queued_group: queued_group.map(|group| group.to_string()),
            passed_over: passed_over.iter().map(ToString::to_string).collect(),
            dispatched: dispatched.into_iter().map(Into::into).collect(),
            attempts: attempts.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<CallRecord> for CallDetailBody {
    fn from(record: CallRecord) -> Self {
        let CallRecord {
            init,
            forwarded_token: _,
            dedup: _,
            admitted_at,
            deadline,
            wait_until,
            state,
            cancel,
            collect,
            branches,
            decided_outcome,
            progress,
            outcome,
            expires_at,
            span_id,
        } = record;
        let CallRecordInit {
            call_id,
            op_id,
            contract,
            revision,
            content_hash,
            exchange_pattern,
            policy,
            tenant,
            scope,
            client_id,
            user_subject,
            user_issuer,
            idempotency_key,
            request: _,
            forward: _,
            metadata: _,
            trace,
            caller_node,
            stop_grace_ms,
            pinned_group,
            first_item_carried: _,
            trace_user_attributes: _,
            sealed_trace_user_attributes: _,
        } = init;
        let traceparent = trace.map_or_else(String::new, |trace| {
            let TraceContext {
                traceparent,
                tracestate: _,
                baggage: _,
            } = trace;
            traceparent
        });
        Self {
            call_id,
            op: op_id,
            contract,
            revision,
            content_hash,
            exchange_pattern: enum_name::<ExchangePattern>(
                exchange_pattern,
                ExchangePattern::as_str_name,
            ),
            state: state_name(state),
            tenant,
            scope,
            client_id,
            user_subject,
            user_issuer,
            idempotency_key,
            traceparent,
            caller_node,
            stop_grace_us: stop_grace_ms.saturating_mul(1000),
            idle_timeout_us: policy
                .and_then(|policy| policy.stream)
                .map(|stream| stream.idle_timeout_ms)
                .filter(|idle_timeout_ms| *idle_timeout_ms > 0)
                .map(|idle_timeout_ms| idle_timeout_ms.saturating_mul(1000)),
            pinned_group,
            admitted_at_unix_us: admitted_at.unix_micros(),
            deadline_unix_us: deadline.unix_micros(),
            wait_until_unix_us: wait_until.map(Ts::unix_micros),
            expires_at_unix_us: expires_at.map(Ts::unix_micros),
            span_id: span_id.to_string(),
            cancel: cancel.map(Into::into),
            collect: collect.map(Into::into),
            progress: progress.map(Into::into),
            decided: decided_outcome.map(Into::into),
            outcome: outcome.map(Into::into),
            branches: branches.into_iter().map(Into::into).collect(),
            stream: None,
        }
    }
}

pub(super) async fn call_detail(state: &AdminApiState, request: Request) -> Response {
    let Some(id) = path::params::<String>(request)
        .await
        .and_then(|text| text.parse::<CallId>().ok())
    else {
        return response::missing(NO_SUCH_CALL).into_response();
    };
    match state.reads.call.read(id).await {
        Ok(Some(record)) => {
            let pattern = ExchangePattern::try_from(record.init.exchange_pattern)
                .unwrap_or(ExchangePattern::Unspecified);
            let mut body = CallDetailBody::from(record);
            if is_stream(pattern) {
                match state.reads.streams.read((id, pattern)).await {
                    Ok(view) => body.stream = view.map(Into::into),
                    Err(error) => return response::read_problem(&error).into_response(),
                }
            }
            Json(body).into_response()
        }
        Ok(None) => response::missing(NO_SUCH_CALL).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
