//! The audit record of a node that has started.

use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::Retention;
use ostrel_config::{CanonicalConfig, ClusterConfig};
use ostrel_core::audit::{AuditAction, AuditActor, AuditEntry, AuditOutcome, AuditStorage};
use ostrel_gateway_proto::identifiers::NodeId;

const SURFACE: &str = "node";

/// What the Backend keeps, from the config sections that say how long.
pub(super) fn retention(config: &ClusterConfig) -> Retention {
    Retention {
        audit: config.audit.retention.into(),
        revisions: NonZeroU32::new(config.registry.retained_revisions).unwrap_or(NonZeroU32::MIN),
        revision_age: revision_age(config),
    }
}

/// How long a revision outlives the push that replaced it: long enough for any call that was admitted against it
/// to have ended and left the Backend, and a day more.
fn revision_age(config: &ClusterConfig) -> Duration {
    let caps = &config.caps;
    Duration::from(caps.max_timeout)
        .saturating_add(Duration::from(
            caps.max_result_retention.max(caps.max_dedup_window),
        ))
        .saturating_add(Duration::from_hours(24))
}

pub(super) fn node_started(version: &str, config: &CanonicalConfig, node_id: NodeId) -> AuditEntry {
    AuditEntry {
        action: AuditAction::NodeStarted,
        actor: AuditActor {
            surface: SURFACE.to_owned(),
            ..AuditActor::default()
        },
        target: node_id.to_string(),
        details: vec![
            ("version", version.to_owned()),
            ("config_hash", config.hash()),
        ],
        outcome: AuditOutcome::Accepted,
        trace_id: String::new(),
        span_id: String::new(),
        storage: AuditStorage::Always,
    }
}

#[cfg(test)]
#[path = "node_started_test.rs"]
mod node_started_test;
