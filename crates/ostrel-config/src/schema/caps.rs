use serde::{Deserialize, Serialize};

use crate::{ByteSize, ConfigDuration};

/// `caps`: hard upper bounds on Op Policy and Responder settings. Exceeding one is rejected, never clamped.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapsConfig {
    pub max_timeout: ConfigDuration,
    /// Unset means `max_timeout`; read it through [`CapsConfig::max_attempt_timeout`].
    pub max_attempt_timeout: Option<ConfigDuration>,
    pub max_wait_for_responder: ConfigDuration,
    pub max_retry_attempts: u32,
    pub max_redeliveries: u32,
    pub max_request_bytes: ByteSize,
    pub max_response_bytes: ByteSize,
    pub max_cached_result_bytes: ByteSize,
    pub max_dedup_window: ConfigDuration,
    pub max_result_retention: ConfigDuration,
    pub max_stream_window_items: u32,
    pub max_stream_window_bytes: ByteSize,
    pub max_item_bytes: ByteSize,
    pub max_idle_timeout: ConfigDuration,
    pub max_capacity_per_session: u32,
    /// Unset means no cap: `group_max_in_flight` may stay unlimited.
    pub max_group_max_in_flight: Option<u32>,
}

impl CapsConfig {
    pub fn max_attempt_timeout(&self) -> ConfigDuration {
        self.max_attempt_timeout.unwrap_or(self.max_timeout)
    }
}

impl Default for CapsConfig {
    fn default() -> Self {
        Self {
            max_timeout: ConfigDuration::from_hours(4),
            max_attempt_timeout: None,
            max_wait_for_responder: ConfigDuration::from_hours(1),
            max_retry_attempts: 10,
            max_redeliveries: 10,
            max_request_bytes: ByteSize::from_mib(16),
            max_response_bytes: ByteSize::from_mib(16),
            max_cached_result_bytes: ByteSize::from_mib(4),
            max_dedup_window: ConfigDuration::from_days(7),
            max_result_retention: ConfigDuration::from_hours(24),
            max_stream_window_items: 4096,
            max_stream_window_bytes: ByteSize::from_mib(64),
            max_item_bytes: ByteSize::from_mib(16),
            max_idle_timeout: ConfigDuration::from_hours(24),
            max_capacity_per_session: 1024,
            max_group_max_in_flight: None,
        }
    }
}

#[cfg(test)]
#[path = "caps_test.rs"]
mod caps_test;
