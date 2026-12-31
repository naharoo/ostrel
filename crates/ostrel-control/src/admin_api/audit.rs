//! The audit records of the control port's contract endpoints, written through the node's audit log.

use axum::http::HeaderMap;
use ostrel_config::OPERATOR_BY_PREFIX;
use ostrel_core::audit::{
    AuditAction, AuditActor, AuditEntry, AuditLog, AuditOutcome, AuditStorage,
};

use super::WriteError;

pub(super) const SURFACE: &str = "admin_api";

/// What a record of a write that names no single thing names as its target.
const BULK_TARGET: &str = "calls";

/// Who acted on the control port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Actor {
    pub subject: String,
    pub ip: Option<String>,
    /// Whether a token named the subject; a request nobody verified has its record stored once per peer.
    pub verified: bool,
    /// The trace the request belongs to, which its records take unless they are about a call that has its own.
    pub trace: Trace,
    /// The surface the request came through: `admin_api` over the wire, `ui` asked in process by the UI.
    pub surface: &'static str,
}

/// The trace and span a request's `traceparent` names, or empty ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Trace {
    pub trace_id: String,
    pub span_id: String,
}

impl Trace {
    /// Reads W3C Trace Context's `traceparent`: `version-trace_id-parent_id-flags` in lower-case hex, the ids
    /// not all zero, version `ff` never, and version `00` with no field after the four. A header that is not
    /// one, or that is sent more than once, names no trace.
    pub(crate) fn of(headers: &HeaderMap) -> Self {
        let mut values = headers.get_all("traceparent").iter();
        let (Some(value), None) = (values.next(), values.next()) else {
            return Self::default();
        };
        let Ok(text) = value.to_str() else {
            return Self::default();
        };
        let fields: Vec<&str> = text.split('-').collect();
        let well_formed = |field: &str, length: usize| {
            field.len() == length
                && field
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        let [version, trace_id, span_id, flags, rest @ ..] = fields.as_slice() else {
            return Self::default();
        };
        let version_ok =
            well_formed(version, 2) && *version != "ff" && (*version != "00" || rest.is_empty());
        let ids_ok = well_formed(trace_id, 32)
            && well_formed(span_id, 16)
            && trace_id.bytes().any(|byte| byte != b'0')
            && span_id.bytes().any(|byte| byte != b'0');
        if version_ok && ids_ok && well_formed(flags, 2) {
            Self {
                trace_id: (*trace_id).to_owned(),
                span_id: (*span_id).to_owned(),
            }
        } else {
            Self::default()
        }
    }
}

impl Actor {
    /// What a call's cancel keeps as its `by` when this actor made the cancel: the subject, marked as an operator's
    /// so that it cannot pass for a Client's.
    pub(super) fn operator_by(&self) -> String {
        format!("{OPERATOR_BY_PREFIX}{}", self.subject)
    }

    /// The actor of a request refused before its token named a subject. No subject is known, so the peer's
    /// address alone identifies it and the audit record carries an empty subject.
    pub(super) fn unauthenticated(ip: Option<String>, trace: Trace, surface: &'static str) -> Self {
        Self {
            subject: String::new(),
            ip,
            verified: false,
            trace,
            surface,
        }
    }
}

/// Records an accepted push.
pub(super) fn record_push(log: &AuditLog, actor: &Actor, target: &str, details: &str) {
    record(
        log,
        AuditAction::ContractPushed,
        AuditOutcome::Accepted,
        actor,
        target,
        details,
    );
}

/// Records an accepted push that overrode breaking changes.
pub(super) fn record_forced_push(log: &AuditLog, actor: &Actor, target: &str, details: &str) {
    record(
        log,
        AuditAction::ContractPushedForced,
        AuditOutcome::Accepted,
        actor,
        target,
        details,
    );
}

/// Records a push the registry's ownership rules denied.
pub(super) fn record_ownership_denied(log: &AuditLog, actor: &Actor, target: &str, details: &str) {
    record(
        log,
        AuditAction::ContractOwnershipDenied,
        AuditOutcome::Denied,
        actor,
        target,
        details,
    );
}

/// Records a request the control plane refused: for want of a role, a token that does not verify, or an
/// `Authorization` header that carries no bearer token.
pub(super) fn record_control_denied(log: &AuditLog, actor: &Actor, details: &str) {
    record(
        log,
        AuditAction::ControlDenied,
        AuditOutcome::Denied,
        actor,
        "",
        details,
    );
}

/// Records a cancel an operator made of a call.
pub(super) fn record_call_cancelled(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    reason: &str,
    made: bool,
    trace_id: &str,
    span_id: &str,
) {
    let mut details = vec![("reason", reason.to_owned())];
    push_effect(&mut details, made);
    record_in_trace(
        log,
        AuditAction::CallCancelled,
        AuditOutcome::Accepted,
        actor,
        target,
        details,
        (trace_id, span_id),
    );
}

/// A write that changed nothing says so: the attempt was authorised and made, and had no effect.
fn push_effect(details: &mut Vec<(&'static str, String)>, made: bool) {
    if !made {
        details.push(("effect", "none".to_owned()));
    }
}

/// Records a cancel of a call that was refused or could not be made.
pub(super) fn record_call_cancel_refused(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    details: &str,
) {
    record(
        log,
        AuditAction::CallCancelled,
        AuditOutcome::Denied,
        actor,
        target,
        details,
    );
}

/// Records the bulk cancel an operator made: the filter it named, how many calls it cancelled, whether it
/// stopped at its cap and, when it was stopped, why. A bulk that was stopped before it cancelled anything is
/// `denied`, unless the stop leaves it unconfirmed.
pub(super) fn record_bulk_cancelled(log: &AuditLog, actor: &Actor, done: &BulkDone<'_>) {
    let mut details = vec![
        ("filter", done.filter.to_owned()),
        ("count", done.cancelled.to_string()),
    ];
    if done.more {
        details.push(("more", "true".to_owned()));
    }
    if let Some(stopped_by) = done.stopped_by {
        details.push(("partial", stopped_by.to_string()));
    }
    details.push(("reason", done.reason.to_owned()));
    let outcome = match done.stopped_by {
        Some(WriteError::Unconfirmed(_)) => AuditOutcome::Unconfirmed,
        Some(WriteError::Unavailable(_) | WriteError::Invalid(_) | WriteError::Internal(_))
            if done.cancelled == 0 =>
        {
            AuditOutcome::Denied
        }
        Some(WriteError::Unavailable(_) | WriteError::Invalid(_) | WriteError::Internal(_))
        | None => AuditOutcome::Accepted,
    };
    record_named(
        log,
        AuditAction::CallsBulkCancelled,
        outcome,
        actor,
        BULK_TARGET,
        details,
    );
}

/// What a bulk cancel did, as its record keeps it.
pub(super) struct BulkDone<'a> {
    pub filter: &'a str,
    pub cancelled: u64,
    pub more: bool,
    pub stopped_by: Option<&'a WriteError>,
    pub reason: &'a str,
}

/// Records a bulk cancel that was refused or cancelled nothing before it failed.
pub(super) fn record_bulk_cancel_refused(log: &AuditLog, actor: &Actor, details: &str) {
    record(
        log,
        AuditAction::CallsBulkCancelled,
        AuditOutcome::Denied,
        actor,
        BULK_TARGET,
        details,
    );
}

/// Records a payload an admin was shown. The record names the part and never the payload.
pub(super) fn record_payload_viewed(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    (part, branch): (&str, Option<&str>),
) {
    let mut details = vec![("part", part.to_owned())];
    details.extend(branch.map(|group| ("branch", group.to_owned())));
    record_named(
        log,
        AuditAction::PayloadViewed,
        AuditOutcome::Accepted,
        actor,
        target,
        details,
    );
}

/// Records a view of a payload that was refused or could not be made, with the part and the branch when the
/// request named them.
pub(super) fn record_payload_view_refused(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    (part, branch): (Option<&str>, Option<&str>),
    detail: &str,
) {
    let mut details = Vec::new();
    if let Some(part) = part {
        details.push(("part", part.to_owned()));
    }
    if let Some(branch) = branch {
        details.push(("branch", branch.to_owned()));
    }
    details.push(("detail", detail.to_owned()));
    record_named(
        log,
        AuditAction::PayloadViewed,
        AuditOutcome::Denied,
        actor,
        target,
        details,
    );
}

/// Records a registration an operator removed.
pub(super) fn record_registration_removed(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    client_id: &str,
    group: &str,
    ops: &[String],
) {
    record_named(
        log,
        AuditAction::RegistrationForceRemoved,
        AuditOutcome::Accepted,
        actor,
        target,
        vec![
            ("client", client_id.to_owned()),
            ("group", group.to_owned()),
            ("ops", ops.join(",")),
        ],
    );
}

/// Records a removal of a registration that was refused or could not be made.
pub(super) fn record_registration_removal_refused(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    details: &str,
) {
    record(
        log,
        AuditAction::RegistrationForceRemoved,
        AuditOutcome::Denied,
        actor,
        target,
        details,
    );
}

/// Records a contract an admin deleted.
pub(super) fn record_contract_deleted(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    revision: u32,
    made: bool,
) {
    let mut details = vec![("revision", revision.to_string())];
    push_effect(&mut details, made);
    record_named(
        log,
        AuditAction::ContractDeleted,
        AuditOutcome::Accepted,
        actor,
        target,
        details,
    );
}

/// Records a deletion of a contract that was refused or could not be made.
pub(super) fn record_contract_deletion_refused(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    details: &str,
) {
    record(
        log,
        AuditAction::ContractDeleted,
        AuditOutcome::Denied,
        actor,
        target,
        details,
    );
}

/// Records a write that failed: `denied` when the Backend did not make it, and `unconfirmed` when it may have.
pub(super) fn record_failed_write(
    log: &AuditLog,
    action: AuditAction,
    actor: &Actor,
    target: &str,
    error: &WriteError,
) {
    let outcome = match error {
        WriteError::Unconfirmed(_) => AuditOutcome::Unconfirmed,
        WriteError::Unavailable(_) | WriteError::Invalid(_) | WriteError::Internal(_) => {
            AuditOutcome::Denied
        }
    };
    record(log, action, outcome, actor, target, &error.to_string());
}

fn record(
    log: &AuditLog,
    action: AuditAction,
    outcome: AuditOutcome,
    actor: &Actor,
    target: &str,
    details: &str,
) {
    record_named(
        log,
        action,
        outcome,
        actor,
        target,
        vec![("detail", details.to_owned())],
    );
}

/// Records an action with named details, for the callers outside this module.
pub(super) fn record_named_public(
    log: &AuditLog,
    action: AuditAction,
    outcome: AuditOutcome,
    actor: &Actor,
    target: &str,
    details: Vec<(&'static str, String)>,
) {
    record_named(log, action, outcome, actor, target, details);
}

fn record_named(
    log: &AuditLog,
    action: AuditAction,
    outcome: AuditOutcome,
    actor: &Actor,
    target: &str,
    details: Vec<(&'static str, String)>,
) {
    record_in_trace(log, action, outcome, actor, target, details, ("", ""));
}

fn record_in_trace(
    log: &AuditLog,
    action: AuditAction,
    outcome: AuditOutcome,
    actor: &Actor,
    target: &str,
    details: Vec<(&'static str, String)>,
    (trace_id, span_id): (&str, &str),
) {
    log.record(AuditEntry {
        action,
        actor: AuditActor {
            surface: actor.surface.to_owned(),
            subject: actor.subject.clone(),
            client_id: String::new(),
            ip: actor.ip.clone().unwrap_or_default(),
        },
        target: target.to_owned(),
        details,
        outcome,
        trace_id: if trace_id.is_empty() {
            actor.trace.trace_id.clone()
        } else {
            trace_id.to_owned()
        },
        span_id: if trace_id.is_empty() {
            actor.trace.span_id.clone()
        } else {
            span_id.to_owned()
        },
        storage: if actor.verified {
            AuditStorage::Always
        } else {
            AuditStorage::OncePerPeer
        },
    });
}
