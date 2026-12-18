//! The audit records of the UI: every one names the surface `ui`.

use ostrel_core::audit::{
    AuditAction, AuditActor, AuditEntry, AuditLog, AuditOutcome, AuditStorage,
};

const SURFACE: &str = "ui";

/// Who acted in the UI: the subject a session names, or nobody known when the request had no session.
pub(super) struct Actor {
    pub(super) subject: String,
    pub(super) ip: Option<String>,
    pub(super) trace: crate::admin_api::Trace,
}

impl Actor {
    /// The person a request is made by, at the address it came from.
    pub(super) fn of(
        source: &crate::ClientSource,
        subject: &str,
        request: &axum::extract::Request,
    ) -> Self {
        Self {
            subject: subject.to_owned(),
            ip: source.locate(request).text(),
            trace: crate::admin_api::Trace::of(request.headers()),
        }
    }
}

fn record(
    log: &AuditLog,
    action: AuditAction,
    outcome: AuditOutcome,
    actor: &Actor,
    details: Vec<(&'static str, String)>,
) {
    log.record(AuditEntry {
        action,
        actor: AuditActor {
            surface: SURFACE.to_owned(),
            subject: actor.subject.clone(),
            client_id: String::new(),
            ip: actor.ip.clone().unwrap_or_default(),
        },
        target: String::new(),
        details,
        outcome,
        trace_id: actor.trace.trace_id.clone(),
        span_id: actor.trace.span_id.clone(),
        storage: if actor.subject.is_empty() {
            AuditStorage::OncePerPeer
        } else {
            AuditStorage::Always
        },
    });
}

/// A person signed in, with the issuer that said who they are.
pub(super) fn login(log: &AuditLog, actor: &Actor, issuer: &str) {
    record(
        log,
        AuditAction::ControlLogin,
        AuditOutcome::Accepted,
        actor,
        vec![("issuer", issuer.to_owned())],
    );
}

/// A request the UI refused for want of a role, a token or an origin.
pub(super) fn denied(log: &AuditLog, actor: &Actor, detail: &str) {
    record(
        log,
        AuditAction::ControlDenied,
        AuditOutcome::Denied,
        actor,
        vec![("detail", detail.to_owned())],
    );
}
