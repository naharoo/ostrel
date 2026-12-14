//! The audit record of a node that has started.

use std::fmt::Write as _;
use std::num::NonZeroU32;

use ostrel_backend::types::Retention;
use ostrel_config::ClusterConfig;
use ostrel_core::audit::{AuditAction, AuditActor, AuditEntry, AuditOutcome, AuditStorage};
use ostrel_proto::identifiers::NodeId;
use sha2::{Digest as _, Sha256};

const SURFACE: &str = "node";

/// What the Backend keeps, from the config sections that say how long.
pub(super) fn retention(config: &ClusterConfig) -> Retention {
    Retention {
        audit: config.audit.retention.into(),
        revisions: NonZeroU32::new(config.registry.retained_revisions).unwrap_or(NonZeroU32::MIN),
    }
}

/// A digest of the effective config, which two nodes started from one config share.
///
/// The config holds references to secrets and never their values, so its rendering has nothing in it that
/// recovers one, and its sections keep their order, so the rendering is the same on every node.
pub(super) fn config_hash(config: &ClusterConfig) -> String {
    let digest = Sha256::digest(format!("{config:#?}").as_bytes());
    let mut hash = String::from("sha256:");
    for byte in digest {
        // Writing to a String cannot fail.
        let _infallible = write!(hash, "{byte:02x}");
    }
    hash
}

pub(super) fn node_started(version: &str, config: &ClusterConfig, node_id: NodeId) -> AuditEntry {
    AuditEntry {
        action: AuditAction::NodeStarted,
        actor: AuditActor {
            surface: SURFACE.to_owned(),
            ..AuditActor::default()
        },
        target: node_id.to_string(),
        details: vec![
            ("version", version.to_owned()),
            ("config_hash", config_hash(config)),
        ],
        outcome: AuditOutcome::Accepted,
        trace_id: String::new(),
        storage: AuditStorage::Always,
    }
}

#[cfg(test)]
#[path = "node_started_test.rs"]
mod node_started_test;
