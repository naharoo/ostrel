//! The audit log lines of the control port's contract endpoints.

use tracing::info;

/// The surface the Admin API is.
const SURFACE: &str = "admin_api";

/// The target the audit log lines carry.
const AUDIT_TARGET: &str = "ostrel::audit";

/// Who acted on the control port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Actor {
    pub subject: String,
    pub ip: Option<String>,
}

impl Actor {
    /// The actor of a request refused before its token named a subject. No subject is known, so the peer's
    /// address alone identifies it and the audit line carries an empty subject.
    pub(super) fn unauthenticated(ip: Option<String>) -> Self {
        Self {
            subject: String::new(),
            ip,
        }
    }
}

/// Records an accepted push.
pub(super) fn record_push(actor: &Actor, target: &str, details: &str) {
    record("contract.pushed", actor, target, "accepted", details);
}

/// Records an accepted push that overrode breaking changes.
pub(super) fn record_forced_push(actor: &Actor, target: &str, details: &str) {
    record("contract.pushed_forced", actor, target, "accepted", details);
}

/// Records a push the registry's ownership rules denied.
pub(super) fn record_ownership_denied(actor: &Actor, target: &str, details: &str) {
    record(
        "contract.ownership_denied",
        actor,
        target,
        "denied",
        details,
    );
}

/// Records a request the control plane refused for want of a role.
pub(super) fn record_control_denied(actor: &Actor, details: &str) {
    record("control.denied", actor, "", "denied", details);
}

fn record(action: &str, actor: &Actor, target: &str, outcome: &str, details: &str) {
    info!(
        target: AUDIT_TARGET,
        action = ?action,
        surface = ?SURFACE,
        subject = ?actor.subject,
        ip = ?actor.ip,
        target = ?target,
        outcome = ?outcome,
        details = ?details,
    );
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
