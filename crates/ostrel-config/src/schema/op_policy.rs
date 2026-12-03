//! The cluster layer of Op Policy as plain data. Every field is optional because a layer only
//! contributes the fields it sets; merging the layers and applying caps happen outside this crate.
//! Enum values are spelled like their protobuf values in `ostrel/options.proto`.

use std::time::Duration;

use serde::Deserialize;

use crate::{ByteSize, CelExpression};

/// `defaults`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultsConfig {
    pub op_policy: OpPolicyDefaults,
}

/// `defaults.op_policy`: the Op Policy fields a cluster may set. Per-op-only fields (`errors`,
/// `idempotency.key_field`/`key_header`), `authz` (set through `auth.authz`) and `quotas` (set through
/// the top-level `quotas`) are unknown keys here.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpPolicyDefaults {
    pub dispatch: Option<Dispatch>,
    pub delivery: Option<Delivery>,
    #[serde(with = "humantime_serde::option")]
    pub timeout: Option<Duration>,
    #[serde(with = "humantime_serde::option")]
    pub attempt_timeout: Option<Duration>,
    #[serde(with = "humantime_serde::option")]
    pub wait_for_responder: Option<Duration>,
    pub idempotency: IdempotencyDefaults,
    pub retry: RetryDefaults,
    pub max_redeliveries: Option<u32>,
    /// Empty means unset.
    pub expose: Vec<String>,
    pub group_selection: GroupSelectionDefaults,
    pub collect: CollectDefaults,
    pub stream: StreamDefaults,
    #[serde(with = "humantime_serde::option")]
    pub progress_interval: Option<Duration>,
    pub max_request_bytes: Option<ByteSize>,
    pub max_response_bytes: Option<ByteSize>,
    pub group_max_in_flight: Option<u32>,
    #[serde(with = "humantime_serde::option")]
    pub result_retention: Option<Duration>,
    pub encrypt_payloads: Option<bool>,
    pub inspectable: Option<bool>,
    pub log_payloads: Option<bool>,
    pub json_unknown_fields: Option<JsonUnknownFields>,
    pub forward_token: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdempotencyDefaults {
    #[serde(with = "humantime_serde::option")]
    pub window: Option<Duration>,
    pub scope: Option<CelExpression>,
    pub max_cached_result_bytes: Option<ByteSize>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetryDefaults {
    pub max_attempts: Option<u32>,
    pub backoff: BackoffDefaults,
    /// Empty means unset.
    pub retry_on: Vec<RetryOn>,
    pub prefer_different_responder: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackoffDefaults {
    #[serde(with = "humantime_serde::option")]
    pub initial: Option<Duration>,
    pub multiplier: Option<f64>,
    #[serde(with = "humantime_serde::option")]
    pub max: Option<Duration>,
    pub jitter: Option<Jitter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupSelectionDefaults {
    pub mode: Option<GroupSelectionMode>,
    /// Empty means unset.
    pub preferred: Vec<String>,
    pub target: Option<CelExpression>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectDefaults {
    pub policy: Option<CollectPolicy>,
    pub quorum: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StreamDefaults {
    pub window_items: Option<u32>,
    pub window_bytes: Option<ByteSize>,
    pub max_item_bytes: Option<ByteSize>,
    pub max_items: Option<u64>,
    #[serde(with = "humantime_serde::option")]
    pub idle_timeout: Option<Duration>,
    pub validate_items: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Dispatch {
    Unicast,
    Broadcast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Delivery {
    AtMostOnce,
    AtLeastOnce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Jitter {
    None,
    Full,
    Equal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RetryOn {
    NoResponders,
    Throttled,
    Overloaded,
    AppErrorRetryable,
    Unavailable,
    ResponderLost,
    ResponderFailed,
    AttemptTimeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GroupSelectionMode {
    Any,
    Preferred,
    Targeted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CollectPolicy {
    All,
    FirstOk,
    Quorum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JsonUnknownFields {
    Reject,
    Ignore,
}

#[cfg(test)]
#[path = "op_policy_test.rs"]
mod op_policy_test;
