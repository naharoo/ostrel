//! The cluster layer of Op Policy as plain data. Every field is optional because a layer only
//! contributes the fields it sets; merging the layers and applying caps happen outside this crate.
//! Enums are the `ostrel/options.proto` enums, spelled like their protobuf values.

use std::collections::BTreeMap;

use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::{self as proto, collect, group_selection};
use serde::{Deserialize, Serialize};

use crate::{ByteSize, CelExpression, ConfigDuration};

/// `defaults`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultsConfig {
    pub op_policy: OpPolicyDefaults,
}

/// `defaults.op_policy`: the Op Policy fields a cluster may set. Per-op-only fields (`errors`,
/// `idempotency.key_field`/`key_header`), `authz` (set through `auth.authz`) and `quotas` (set through
/// the top-level `quotas`) are unknown keys here.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpPolicyDefaults {
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub dispatch: Option<proto::Dispatch>,
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub delivery: Option<proto::Delivery>,
    pub timeout: Option<ConfigDuration>,
    pub attempt_timeout: Option<ConfigDuration>,
    pub wait_for_responder: Option<ConfigDuration>,
    pub idempotency: IdempotencyDefaults,
    pub retry: RetryDefaults,
    pub max_redeliveries: Option<u32>,
    /// Empty means unset.
    pub expose: Vec<String>,
    pub group_selection: GroupSelectionDefaults,
    pub collect: CollectDefaults,
    pub stream: StreamDefaults,
    pub progress_interval: Option<ConfigDuration>,
    pub max_request_bytes: Option<ByteSize>,
    pub max_response_bytes: Option<ByteSize>,
    pub group_max_in_flight: Option<u32>,
    pub result_retention: Option<ConfigDuration>,
    pub encrypt_payloads: Option<bool>,
    pub inspectable: Option<bool>,
    pub log_payloads: Option<bool>,
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub json_unknown_fields: Option<proto::JsonUnknownFields>,
    pub forward_token: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdempotencyDefaults {
    pub window: Option<ConfigDuration>,
    pub scope: Option<CelExpression>,
    pub max_cached_result_bytes: Option<ByteSize>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetryDefaults {
    pub max_attempts: Option<u32>,
    pub backoff: BackoffDefaults,
    /// Empty means unset.
    #[serde(
        deserialize_with = "crate::parsed::list",
        serialize_with = "crate::parsed::serialize_list"
    )]
    pub retry_on: Vec<proto::RetryOn>,
    pub prefer_different_responder: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackoffDefaults {
    pub initial: Option<ConfigDuration>,
    pub multiplier: Option<f64>,
    pub max: Option<ConfigDuration>,
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub jitter: Option<proto::Jitter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupSelectionDefaults {
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub mode: Option<group_selection::Mode>,
    /// Empty means unset.
    #[serde(
        deserialize_with = "crate::parsed::list",
        serialize_with = "crate::parsed::serialize_list"
    )]
    pub preferred: Vec<GroupName>,
    pub target: Option<CelExpression>,
    /// Instance labels a unicast call prefers its claiming registration to carry, by name. Empty means unset, and
    /// is not written, so that the canonical form (and the hash) of a config that sets none is what it was.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub prefer_instance_labels: BTreeMap<String, String>,
    /// How long a registration without them is kept from the call; unset means the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefer_instance_wait: Option<ConfigDuration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectDefaults {
    #[serde(
        deserialize_with = "crate::parsed::optional",
        serialize_with = "crate::parsed::serialize_optional"
    )]
    pub policy: Option<collect::Policy>,
    pub quorum: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct StreamDefaults {
    pub window_items: Option<u32>,
    pub window_bytes: Option<ByteSize>,
    pub max_item_bytes: Option<ByteSize>,
    pub max_items: Option<u64>,
    pub idle_timeout: Option<ConfigDuration>,
    pub validate_items: Option<bool>,
}

#[cfg(test)]
#[path = "op_policy_test.rs"]
mod op_policy_test;
