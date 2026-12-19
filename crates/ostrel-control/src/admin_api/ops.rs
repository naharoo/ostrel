//! `GET /ops` and `GET /ops/{op}`: the ops of the latest revisions with their effective policy.
//!
//! The value of every Op Policy field is rendered by one exhaustive match over `PolicyField`, so a field added to
//! the policy does not compile until this answer shows it, and the layer that supplied it comes from the policy's
//! own `field_sources`.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::Request;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::call_listing::{Cursor, Page};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_gateway_proto::ostrel::{Quota, RetryOn};
use ostrel_registry::op_policy::{
    EffectiveOpPolicy, IdempotencyKeySource, PolicyField, SourceLayer, Sourced,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::AdminApiState;
use super::path;
use super::query::Query;
use super::reads::OpView;
use super::response;

const NO_SUCH_OP: &str = "no op has this id";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpBody {
    op: String,
    contract: String,
    revision: u32,
    pattern: String,
    deprecated: bool,
    valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    dispatch: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expose: Option<Vec<String>>,
    live_groups: usize,
    live_registrations: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpDetailBody {
    #[serde(flatten)]
    summary: OpBody,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    invalid_reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<PolicyBody>,
    groups: Vec<GroupBody>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PolicyBody {
    fields: BTreeMap<&'static str, SourcedValue>,
    group_max_in_flight: BTreeMap<String, SourcedValue>,
}

#[derive(Serialize)]
struct SourcedValue {
    value: Value,
    source: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupBody {
    group: String,
    live_registrations: u32,
    advertised_credits: u64,
    running_attempts: u64,
}

#[derive(Serialize)]
struct OpsPage {
    items: Vec<OpBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

fn duration(value: &ostrel_config::ConfigDuration) -> Value {
    json!(value.to_string())
}

fn optional<T>(value: Option<&T>, render: impl Fn(&T) -> Value) -> Value {
    value.map_or(Value::Null, render)
}

fn quota(quota: &Quota) -> Value {
    let Quota {
        name,
        kind,
        key,
        rate_per_second,
        burst,
        max_in_flight,
        mode,
    } = quota;
    json!({
        "name": name,
        "kind": ostrel_gateway_proto::ostrel::quota::Kind::try_from(*kind)
            .map_or_else(|_unknown| format!("UNKNOWN_{kind}"), |kind| kind.as_str_name().to_owned()),
        "key": key,
        "ratePerSecond": rate_per_second,
        "burst": burst,
        "maxInFlight": max_in_flight,
        "mode": ostrel_gateway_proto::ostrel::quota::Mode::try_from(*mode)
            .map_or_else(|_unknown| format!("UNKNOWN_{mode}"), |mode| mode.as_str_name().to_owned()),
    })
}

fn key_source(source: Option<&IdempotencyKeySource>) -> Value {
    optional(source, |source| match source {
        IdempotencyKeySource::Field(path) => json!({"field": path}),
        IdempotencyKeySource::Header => json!({"header": true}),
    })
}

/// The value of one field of an effective policy, as the Admin API shows it.
fn value_of(policy: &EffectiveOpPolicy, field: PolicyField) -> Value {
    match field {
        PolicyField::Dispatch => json!(policy.dispatch.value.as_str_name()),
        PolicyField::Delivery => json!(policy.delivery.value.as_str_name()),
        PolicyField::Timeout => duration(&policy.timeout.value),
        PolicyField::AttemptTimeout => optional(policy.attempt_timeout.value.as_ref(), duration),
        PolicyField::WaitForResponder => duration(&policy.wait_for_responder.value),
        PolicyField::IdempotencyKeySource => {
            key_source(policy.idempotency.key_source.value.as_ref())
        }
        PolicyField::IdempotencyWindow => duration(&policy.idempotency.window.value),
        PolicyField::IdempotencyScope => json!(policy.idempotency.scope.value.as_str()),
        PolicyField::IdempotencyMaxCachedResultBytes => {
            json!(policy.idempotency.max_cached_result_bytes.value.bytes())
        }
        PolicyField::RetryMaxAttempts => json!(policy.retry.max_attempts.value),
        PolicyField::RetryBackoffInitial => duration(&policy.retry.backoff.initial.value),
        PolicyField::RetryBackoffMultiplier => json!(policy.retry.backoff.multiplier.value),
        PolicyField::RetryBackoffMax => duration(&policy.retry.backoff.max.value),
        PolicyField::RetryBackoffJitter => json!(policy.retry.backoff.jitter.value.as_str_name()),
        PolicyField::RetryRetryOn => json!(
            policy
                .retry
                .retry_on
                .value
                .iter()
                .map(RetryOn::as_str_name)
                .collect::<Vec<_>>()
        ),
        PolicyField::RetryPreferDifferentResponder => {
            json!(policy.retry.prefer_different_responder.value)
        }
        PolicyField::MaxRedeliveries => json!(policy.max_redeliveries.value),
        PolicyField::Errors => json!(policy.errors.value),
        PolicyField::AuthzCall => json!(policy.authz.call.value.as_str()),
        PolicyField::AuthzServe => json!(policy.authz.serve.value.as_str()),
        PolicyField::AuthzCancel => json!(policy.authz.cancel.value.as_str()),
        PolicyField::Expose => json!(policy.expose.value),
        PolicyField::GroupSelectionMode => json!(policy.group_selection.mode.value.as_str_name()),
        PolicyField::GroupSelectionPreferred => json!(
            policy
                .group_selection
                .preferred
                .value
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        ),
        PolicyField::GroupSelectionTarget => {
            optional(policy.group_selection.target.value.as_ref(), |target| {
                json!(target.as_str())
            })
        }
        PolicyField::GroupSelectionPreferInstanceLabels => Value::Object(
            policy
                .group_selection
                .prefer_instance_labels
                .value
                .iter()
                .map(|(name, value)| (name.clone(), json!(value)))
                .collect(),
        ),
        PolicyField::GroupSelectionPreferInstanceWait => {
            duration(&policy.group_selection.prefer_instance_wait.value)
        }
        PolicyField::CollectPolicy => json!(policy.collect.policy.value.as_str_name()),
        PolicyField::CollectQuorum => json!(policy.collect.quorum.value),
        PolicyField::StreamWindowItems => json!(policy.stream.window_items.value),
        PolicyField::StreamWindowBytes => json!(policy.stream.window_bytes.value.bytes()),
        PolicyField::StreamMaxItemBytes => json!(policy.stream.max_item_bytes.value.bytes()),
        PolicyField::StreamMaxItems => json!(policy.stream.max_items.value),
        PolicyField::StreamIdleTimeout => duration(&policy.stream.idle_timeout.value),
        PolicyField::StreamValidateItems => json!(policy.stream.validate_items.value),
        PolicyField::ProgressInterval => {
            optional(policy.progress_interval.value.as_ref(), duration)
        }
        PolicyField::Quotas => Value::Array(policy.quotas.value.iter().map(quota).collect()),
        PolicyField::MaxRequestBytes => json!(policy.max_request_bytes.value.bytes()),
        PolicyField::MaxResponseBytes => json!(policy.max_response_bytes.value.bytes()),
        PolicyField::GroupMaxInFlight => json!(policy.group_max_in_flight.default_limit.value),
        PolicyField::ResultRetention => duration(&policy.result_retention.value),
        PolicyField::EncryptPayloads => json!(policy.encrypt_payloads.value),
        PolicyField::Inspectable => json!(policy.inspectable.value),
        PolicyField::LogPayloads => json!(policy.log_payloads.value),
        PolicyField::JsonUnknownFields => json!(policy.json_unknown_fields.value.as_str_name()),
        PolicyField::ForwardToken => json!(policy.forward_token.value),
    }
}

impl From<&EffectiveOpPolicy> for PolicyBody {
    fn from(policy: &EffectiveOpPolicy) -> Self {
        let sourced = |field: PolicyField, source: SourceLayer| SourcedValue {
            value: value_of(policy, field),
            source: source.name(),
        };
        Self {
            fields: policy
                .field_sources()
                .into_iter()
                .map(|(field, source)| (field.path(), sourced(field, source)))
                .collect(),
            group_max_in_flight: policy
                .group_max_in_flight
                .per_group
                .iter()
                .map(|(group, limit): (_, &Sourced<u32>)| {
                    (
                        group.to_string(),
                        SourcedValue {
                            value: json!(limit.value),
                            source: limit.source.name(),
                        },
                    )
                })
                .collect(),
        }
    }
}

impl From<&OpView> for OpBody {
    fn from(view: &OpView) -> Self {
        Self {
            op: view.id.to_string(),
            contract: view.contract.to_string(),
            revision: view.revision.get(),
            pattern: ExchangePattern::as_str_name(&view.pattern).to_owned(),
            deprecated: view.deprecated,
            valid: view.invalid_reasons.is_empty(),
            dispatch: view
                .policy
                .as_ref()
                .map(|policy| policy.dispatch.value.as_str_name()),
            delivery: view
                .policy
                .as_ref()
                .map(|policy| policy.delivery.value.as_str_name()),
            expose: view
                .policy
                .as_ref()
                .map(|policy| policy.expose.value.clone()),
            live_groups: view.groups.len(),
            live_registrations: view
                .groups
                .iter()
                .map(|group| u64::from(group.live_registrations))
                .sum(),
        }
    }
}

impl From<OpView> for OpDetailBody {
    fn from(view: OpView) -> Self {
        let mut groups: Vec<GroupBody> = view
            .groups
            .iter()
            .map(|group| GroupBody {
                group: group.group.to_string(),
                live_registrations: group.live_registrations,
                advertised_credits: group.advertised_credits,
                running_attempts: group.running_attempts,
            })
            .collect();
        groups.sort_by(|left, right| left.group.cmp(&right.group));
        Self {
            summary: OpBody::from(&view),
            policy: view.policy.as_ref().map(PolicyBody::from),
            invalid_reasons: view.invalid_reasons,
            groups,
        }
    }
}

fn page_of(uri: &Uri) -> Result<Page, super::query::QueryError> {
    Query::parse(uri, &[])?.page()
}

pub(super) async fn ops(state: &AdminApiState, uri: &Uri) -> Response {
    let page = match page_of(uri) {
        Ok(page) => page,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    match state.reads.ops.read(page).await {
        Ok(page) => Json(OpsPage {
            items: page.items.iter().map(OpBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}

pub(super) async fn op_detail(state: &AdminApiState, request: Request) -> Response {
    let Some(id) = path::params::<String>(request)
        .await
        .and_then(|text| text.parse::<OpId>().ok())
    else {
        return response::missing(NO_SUCH_OP).into_response();
    };
    match state.reads.op.read(id).await {
        Ok(Some(view)) => Json(OpDetailBody::from(view)).into_response(),
        Ok(None) => response::missing(NO_SUCH_OP).into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
