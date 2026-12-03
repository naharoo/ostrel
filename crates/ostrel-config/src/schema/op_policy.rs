//! The cluster layer of Op Policy as plain data. Every field is optional because a layer only
//! contributes the fields it sets; merging the layers and applying caps happen outside this crate.
//! Enums are the `ostrel/options.proto` enums, spelled like their protobuf values.

use std::time::Duration;

use ostrel_proto::identifiers::GroupName;
use ostrel_proto::ostrel::{self as proto, collect, group_selection};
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
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub dispatch: Option<proto::Dispatch>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub delivery: Option<proto::Delivery>,
    #[serde(with = "crate::duration::option")]
    pub timeout: Option<Duration>,
    #[serde(with = "crate::duration::option")]
    pub attempt_timeout: Option<Duration>,
    #[serde(with = "crate::duration::option")]
    pub wait_for_responder: Option<Duration>,
    pub idempotency: IdempotencyDefaults,
    pub retry: RetryDefaults,
    pub max_redeliveries: Option<u32>,
    /// Empty means unset.
    pub expose: Vec<String>,
    pub group_selection: GroupSelectionDefaults,
    pub collect: CollectDefaults,
    pub stream: StreamDefaults,
    #[serde(with = "crate::duration::option")]
    pub progress_interval: Option<Duration>,
    pub max_request_bytes: Option<ByteSize>,
    pub max_response_bytes: Option<ByteSize>,
    pub group_max_in_flight: Option<u32>,
    #[serde(with = "crate::duration::option")]
    pub result_retention: Option<Duration>,
    pub encrypt_payloads: Option<bool>,
    pub inspectable: Option<bool>,
    pub log_payloads: Option<bool>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub json_unknown_fields: Option<proto::JsonUnknownFields>,
    pub forward_token: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdempotencyDefaults {
    #[serde(with = "crate::duration::option")]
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
    #[serde(deserialize_with = "crate::parsed::list")]
    pub retry_on: Vec<proto::RetryOn>,
    pub prefer_different_responder: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackoffDefaults {
    #[serde(with = "crate::duration::option")]
    pub initial: Option<Duration>,
    pub multiplier: Option<f64>,
    #[serde(with = "crate::duration::option")]
    pub max: Option<Duration>,
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub jitter: Option<proto::Jitter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupSelectionDefaults {
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub mode: Option<group_selection::Mode>,
    /// Empty means unset.
    #[serde(deserialize_with = "crate::parsed::list")]
    pub preferred: Vec<GroupName>,
    pub target: Option<CelExpression>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectDefaults {
    #[serde(deserialize_with = "crate::parsed::optional")]
    pub policy: Option<collect::Policy>,
    pub quorum: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StreamDefaults {
    pub window_items: Option<u32>,
    pub window_bytes: Option<ByteSize>,
    pub max_item_bytes: Option<ByteSize>,
    pub max_items: Option<u64>,
    #[serde(with = "crate::duration::option")]
    pub idle_timeout: Option<Duration>,
    pub validate_items: Option<bool>,
}

#[cfg(test)]
#[path = "op_policy_test.rs"]
mod op_policy_test;
