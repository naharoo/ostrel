use super::{Report, ViolationKind};
use crate::{
    AuditConfig, ConfigDuration, HousekeepingConfig, NodeConfig, RegistryConfig, RespondersConfig,
};

const MIN_HEARTBEATS_PER_LEASE_TTL: u32 = 3;

/// The longest `housekeeping.invoke_keepalive_interval` a node accepts: a caller clamps the interval its
/// `Accepted` frame names to one hour, so a longer one would be read as this one and break the stream early.
const MAX_INVOKE_KEEPALIVE_INTERVAL: ConfigDuration = ConfigDuration::from_hours(1);

/// An audit record kept for no time is never seen, and a revision sweep that keeps none would delete the latest.
pub(super) fn check_retention(audit: &AuditConfig, registry: &RegistryConfig, report: &mut Report) {
    report.positive_duration("audit.retention", audit.retention);
    report.positive("registry.retained_revisions", registry.retained_revisions);
}

pub(super) fn check_node(node: &NodeConfig, report: &mut Report) {
    report.positive_duration("node.shutdown_grace", node.shutdown_grace);
    report.positive("node.admission_queue_bound", node.admission_queue_bound);
    report.positive("node.admission_max_in_flight", node.admission_max_in_flight);
    if node.stream_drain_grace >= node.drain_timeout {
        report.push(
            "node.stream_drain_grace",
            ViolationKind::StreamDrainGraceTooLong {
                grace: node.stream_drain_grace,
                drain_timeout: node.drain_timeout,
            },
        );
    }
}

pub(super) fn check_responders(responders: &RespondersConfig, report: &mut Report) {
    report.positive_duration("responders.lease_ttl", responders.lease_ttl);
    report.positive_duration(
        "responders.heartbeat_interval",
        responders.heartbeat_interval,
    );
    let heartbeats_fit_in_lease = responders
        .heartbeat_interval
        .checked_mul(MIN_HEARTBEATS_PER_LEASE_TTL)
        .is_some_and(|heartbeats| heartbeats <= responders.lease_ttl);
    if !heartbeats_fit_in_lease {
        report.push(
            "responders.heartbeat_interval",
            ViolationKind::HeartbeatTooLong {
                heartbeat_interval: responders.heartbeat_interval,
                lease_ttl: responders.lease_ttl,
            },
        );
    }
    report.positive(
        "responders.max_registrations_per_session",
        responders.max_registrations_per_session,
    );
}

/// Intervals and batches that drive loops must be positive; graces may be zero.
pub(super) fn check_housekeeping(housekeeping: &HousekeepingConfig, report: &mut Report) {
    report.positive_duration("housekeeping.reaper_interval", housekeeping.reaper_interval);
    report.positive("housekeeping.reaper_batch", housekeeping.reaper_batch);
    report.positive_duration("housekeeping.sweep_interval", housekeeping.sweep_interval);
    report.positive("housekeeping.sweep_batch", housekeeping.sweep_batch);
    report.positive_duration("housekeeping.poll_interval", housekeeping.poll_interval);
    report.positive_duration(
        "housekeeping.contracts_poll_interval",
        housekeeping.contracts_poll_interval,
    );
    report.positive_duration(
        "housekeeping.wait_recheck_interval",
        housekeeping.wait_recheck_interval,
    );
    report.positive_duration(
        "housekeeping.invoke_keepalive_interval",
        housekeeping.invoke_keepalive_interval,
    );
    if housekeeping.invoke_keepalive_interval > MAX_INVOKE_KEEPALIVE_INTERVAL {
        report.push(
            "housekeeping.invoke_keepalive_interval",
            ViolationKind::KeepaliveTooLong {
                interval: housekeeping.invoke_keepalive_interval,
                ceiling: MAX_INVOKE_KEEPALIVE_INTERVAL,
            },
        );
    }
}

#[cfg(test)]
#[path = "timing_test.rs"]
mod timing_test;
