//! The audit log: one record per action that needs one, written to the log and, when asked, to the Backend.

use std::sync::Arc;

use ostrel_backend::Backend;
pub use ostrel_backend::BackendError;
use ostrel_backend::types::{AuditEvent, audit_event};
pub use ostrel_backend::types::{AuditFilter, Cursor, Page, Paged};
use ostrel_proto::identifiers::Ts;
use prost_types::value::Kind;
use prost_types::{Struct, Value};
use tracing::{error, info};
use uuid::Uuid;

/// The log target of every audit line, and of the line that says one was not stored.
pub const AUDIT_TARGET: &str = "ostrel::audit";

/// What was done, as the name an operator filters on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    ContractPushed,
    ContractPushedForced,
    ContractOwnershipDenied,
    ControlDenied,
    NodeStarted,
}

impl AuditAction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ContractPushed => "contract.pushed",
            Self::ContractPushedForced => "contract.pushed_forced",
            Self::ContractOwnershipDenied => "contract.ownership_denied",
            Self::ControlDenied => "control.denied",
            Self::NodeStarted => "node.started",
        }
    }
}

/// What came of the action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Accepted,
    Denied,
}

impl AuditOutcome {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Denied => "denied",
        }
    }
}

/// Who acted: the surface they came through, who they were, the client they used and where they came from.
/// A part nothing says is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditActor {
    pub surface: String,
    pub subject: String,
    pub client_id: String,
    pub ip: String,
}

/// An action to record; the log gives it the id and the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub action: AuditAction,
    pub actor: AuditActor,
    pub target: String,
    /// Named facts about the action, in the order they are written.
    pub details: Vec<(&'static str, String)>,
    pub outcome: AuditOutcome,
    /// The trace the request carried, or empty.
    pub trace_id: String,
}

/// Backend time, as the node reads it; the root fills it from its `Clock`.
pub type AuditClock = Arc<dyn Fn() -> Ts + Send + Sync>;

/// Writes audit records to the log and, when `audit.store_in_backend` is on, to the Backend.
///
/// The log line is written first and always. An append the Backend does not take is reported on the log and
/// does not undo or refuse the action it records, which has happened by then; the line is then the only copy.
pub struct AuditLog {
    backend: Option<&'static dyn Backend>,
    now: AuditClock,
}

impl AuditLog {
    /// A log that writes its records to the log alone, dated by `now`.
    pub fn log_only(now: AuditClock) -> Self {
        Self { backend: None, now }
    }

    /// A log that also appends its records to `backend`, dated by `now`.
    pub fn stored_in(backend: &'static dyn Backend, now: AuditClock) -> Self {
        Self {
            backend: Some(backend),
            now,
        }
    }

    /// The stored records the filter matches, newest first, one page of them.
    pub async fn list(
        &self,
        filter: AuditFilter,
        page: Page,
    ) -> Result<Paged<AuditRecord>, AuditListError> {
        let backend = self.backend.ok_or(AuditListError::NotStored)?;
        let listed = backend.audit(filter, page).await?;
        Ok(Paged {
            items: listed.items.into_iter().map(AuditRecord::from).collect(),
            next: listed.next,
        })
    }

    pub async fn record(&self, entry: AuditEntry) {
        let event = event_of(
            entry,
            Uuid::now_v7().to_string(),
            (self.now)().unix_micros(),
        );
        log_line(&event);
        let Some(backend) = self.backend else {
            return;
        };
        if let Err(source) = backend.append_audit(event.clone()).await {
            error!(
                target: AUDIT_TARGET,
                id = %event.id,
                action = %event.action,
                error = %source,
                "the audit record was not stored in the Backend; its log line is its only copy"
            );
        }
    }
}

/// Why the audit log could not be listed.
#[derive(Debug, thiserror::Error)]
pub enum AuditListError {
    /// `audit.store_in_backend` is off, so the log lines are the only copy.
    #[error("audit records are not stored in the Backend")]
    NotStored,
    #[error(transparent)]
    Backend(#[from] BackendError),
}

/// A stored audit record, as the control plane reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub id: String,
    pub at_unix_us: i64,
    pub surface: String,
    pub subject: String,
    pub client_id: String,
    pub ip: String,
    pub action: String,
    pub target: String,
    /// Sorted by name. The log writes text alone, so a detail of another kind is not one it wrote and is left out.
    pub details: Vec<(String, String)>,
    pub outcome: String,
    pub trace_id: String,
}

impl From<AuditEvent> for AuditRecord {
    fn from(event: AuditEvent) -> Self {
        let actor = event.actor.unwrap_or_default();
        let mut details: Vec<(String, String)> = event
            .details
            .into_iter()
            .flat_map(|details| details.fields)
            .filter_map(|(name, value)| match value.kind {
                Some(Kind::StringValue(text)) => Some((name, text)),
                _ => None,
            })
            .collect();
        details.sort();
        Self {
            id: event.id,
            at_unix_us: event.at_unix_us,
            surface: actor.surface,
            subject: actor.subject,
            client_id: actor.client_id,
            ip: actor.ip,
            action: event.action,
            target: event.target,
            details,
            outcome: event.outcome,
            trace_id: event.trace_id,
        }
    }
}

fn event_of(entry: AuditEntry, id: String, at_unix_us: i64) -> AuditEvent {
    AuditEvent {
        id,
        at_unix_us,
        actor: Some(audit_event::Actor {
            surface: entry.actor.surface,
            subject: entry.actor.subject,
            client_id: entry.actor.client_id,
            ip: entry.actor.ip,
        }),
        action: entry.action.name().to_owned(),
        target: entry.target,
        details: Some(Struct {
            fields: entry
                .details
                .into_iter()
                .map(|(name, text)| {
                    (
                        name.to_owned(),
                        Value {
                            kind: Some(Kind::StringValue(text)),
                        },
                    )
                })
                .collect(),
        }),
        outcome: entry.outcome.name().to_owned(),
        trace_id: entry.trace_id,
    }
}

fn log_line(event: &AuditEvent) {
    let actor = event.actor.clone().unwrap_or_default();
    let details = event
        .details
        .iter()
        .flat_map(|details| details.fields.iter())
        .map(|(name, value)| match &value.kind {
            Some(Kind::StringValue(text)) => format!("{name}={text}"),
            _ => name.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    info!(
        target: AUDIT_TARGET,
        id = %event.id,
        ts = event.at_unix_us,
        surface = %actor.surface,
        subject = %actor.subject,
        client_id = %actor.client_id,
        ip = %actor.ip,
        action = %event.action,
        target = %event.target,
        outcome = %event.outcome,
        trace_id = %event.trace_id,
        details = %details,
    );
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
