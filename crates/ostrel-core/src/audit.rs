//! The audit log: one record per action that needs one, written to the log and, when asked, to the Backend.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::Backend;
pub use ostrel_backend::BackendError;
use ostrel_backend::types::{AuditEvent, audit_event};
pub use ostrel_backend::types::{AuditFilter, Cursor, Page, Paged};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;
use prost_types::value::Kind;
use prost_types::{Struct, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::instrument::WithSubscriber as _;
use tracing::{error, info};
use uuid::Uuid;

use crate::spans::PendingEnds;
use crate::trace_context::read_trace;

/// The log target of every audit line, and of the line that says one was not stored.
pub(crate) const AUDIT_TARGET: &str = "ostrel::audit";

/// What was done, as the name an operator filters on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    ContractPushed,
    ContractPushedForced,
    ContractOwnershipDenied,
    ControlDenied,
    ControlLogin,
    NodeStarted,
    CallCancelled,
    CallsBulkCancelled,
    RegistrationForceRemoved,
    ContractDeleted,
    DekCreated,
    PayloadViewed,
    McpToolCalled,
}

impl AuditAction {
    const fn name(self) -> &'static str {
        match self {
            Self::ContractPushed => "contract.pushed",
            Self::ContractPushedForced => "contract.pushed_forced",
            Self::ContractOwnershipDenied => "contract.ownership_denied",
            Self::ControlDenied => "control.denied",
            Self::ControlLogin => "control.login",
            Self::NodeStarted => "node.started",
            Self::CallCancelled => "call.cancelled",
            Self::CallsBulkCancelled => "call.bulk_cancelled",
            Self::RegistrationForceRemoved => "registration.force_removed",
            Self::ContractDeleted => "contract.deleted",
            Self::DekCreated => "crypto.dek_created",
            Self::PayloadViewed => "payload.viewed",
            Self::McpToolCalled => "mcp.tool_called",
        }
    }
}

/// What came of the action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Accepted,
    Denied,
    /// A write the Backend did not confirm: it may or may not have been applied.
    Unconfirmed,
}

impl AuditOutcome {
    const fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Denied => "denied",
            Self::Unconfirmed => "unconfirmed",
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
    /// The span of the call the action is about, or empty. Written on the log line only.
    pub span_id: String,
    pub storage: AuditStorage,
}

impl AuditEntry {
    /// A DEK the node created for a scope of tenant and op. It names the DEK and its scope and carries no key
    /// material.
    pub fn dek_created(dek_id: &str, tenant: &str, op: &str) -> Self {
        Self {
            action: AuditAction::DekCreated,
            actor: AuditActor {
                surface: "node".to_owned(),
                ..AuditActor::default()
            },
            target: dek_id.to_owned(),
            details: vec![
                ("dek_id", dek_id.to_owned()),
                ("tenant", tenant.to_owned()),
                ("op", op.to_owned()),
            ],
            outcome: AuditOutcome::Accepted,
            trace_id: String::new(),
            span_id: String::new(),
            storage: AuditStorage::Always,
        }
    }
}

/// Backend time, as the node reads it; the root fills it from its `Clock`. `None` when it cannot be read.
pub type AuditClock = Arc<dyn Fn() -> Option<Ts> + Send + Sync>;

/// How many records wait for the Backend at most; a record that finds the queue full is reported on the log.
const QUEUE_CAPACITY: usize = 256;

/// How often the Backend takes a record of a request nobody verified, from one peer address.
pub(crate) const UNVERIFIED_PEER_INTERVAL: Duration = Duration::from_secs(10);

/// How many peer addresses the log remembers storing a record of; one more address is not stored, since an
/// unverified peer must not be able to make the log grow.
const PEERS_REMEMBERED: usize = 4_096;

/// Whether the Backend is asked to hold a record every time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditStorage {
    Always,
    /// A request nobody verified: the Backend holds at most one record of a peer address per interval, and the
    /// log line is written every time.
    OncePerPeer,
}

/// Writes audit records to the log and, when `audit.store_in_backend` is on, to the Backend.
///
/// The log line is written first, inline, always. The Backend append never makes a request wait: the record goes
/// to a bounded queue that one task drains, and the node's drain awaits that task through [`AuditLog::finish`].
/// A record the Backend does not take, the queue cannot hold or a stopping node leaves queued is reported on the
/// log with its id and action, and refuses nothing: the action it records has happened by then, and the line is
/// the only copy.
pub struct AuditLog {
    backend: Option<&'static dyn Backend>,
    traces: Option<&'static dyn Backend>,
    late: PendingEnds,
    queue: Option<StoreQueue>,
    now: AuditClock,
    peers: Mutex<Peers>,
}

struct StoreQueue {
    sender: Mutex<Option<mpsc::Sender<AuditEvent>>>,
    worker: Mutex<Option<Worker>>,
}

struct Worker {
    task: JoinHandle<()>,
    give_up: oneshot::Sender<()>,
}

/// When the Backend last took a record of each peer address.
#[derive(Default)]
struct Peers {
    stored_at: HashMap<String, Ts>,
}

impl Peers {
    /// Whether the Backend may take a record of `ip` at `now`, noting it when it may.
    fn admit(&mut self, ip: &str, now: Ts) -> bool {
        let interval = i64::try_from(UNVERIFIED_PEER_INTERVAL.as_micros()).unwrap_or(i64::MAX);
        let expired = |at: &Ts| at.unix_micros().saturating_add(interval) <= now.unix_micros();
        if let Some(at) = self.stored_at.get(ip)
            && !expired(at)
        {
            return false;
        }
        if self.stored_at.len() >= PEERS_REMEMBERED {
            self.stored_at.retain(|_, at| !expired(at));
        }
        if self.stored_at.len() >= PEERS_REMEMBERED {
            return false;
        }
        self.stored_at.insert(ip.to_owned(), now);
        true
    }
}

impl AuditLog {
    /// A log that writes its records to the log alone, dated by `now`.
    pub fn log_only(now: AuditClock) -> Self {
        Self {
            backend: None,
            traces: None,
            late: PendingEnds::new(0),
            queue: None,
            now,
            peers: Mutex::default(),
        }
    }

    /// A log that also appends its records to `backend`, dated by `now`. It starts the task that drains the
    /// queue, so it is called inside the runtime that runs the node.
    pub fn stored_in(backend: &'static dyn Backend, now: AuditClock) -> Self {
        let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
        let (give_up, abandoned) = oneshot::channel();
        let task =
            tokio::spawn(append_queued(backend, receiver, abandoned).with_current_subscriber());
        Self {
            backend: Some(backend),
            traces: None,
            late: PendingEnds::new(0),
            queue: Some(StoreQueue {
                sender: Mutex::new(Some(sender)),
                worker: Mutex::new(Some(Worker { task, give_up })),
            }),
            now,
            peers: Mutex::default(),
        }
    }

    /// A log that reads the traces of the calls its records are about from `backend`, for at most `room` records
    /// at once, as [`AuditLog::record_in_trace_of`] says.
    #[must_use]
    pub fn reading_calls_from(self, backend: &'static dyn Backend, room: usize) -> Self {
        Self {
            traces: Some(backend),
            late: PendingEnds::new(room),
            ..self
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

    /// Records `entry`, which is about the call `call_id`, with the id of that call's trace once its record is
    /// read, in a unit of its own that whoever made the entry does not wait for. A log that reads no traces, or
    /// one that already has as many reads going as it has room for, records the entry at once with the trace id
    /// it has: a record is never lost to a read that cannot be made. The node's drain waits for the reads through
    /// [`AuditLog::finish`].
    pub fn record_in_trace_of(self: &Arc<Self>, mut entry: AuditEntry, call_id: CallId) {
        let Some(backend) = self.traces else {
            self.record(entry);
            return;
        };
        let Some(room) = self.late.reserve() else {
            self.record(entry);
            return;
        };
        let log = Arc::clone(self);
        tokio::spawn(
            async move {
                let _room = room;
                (entry.trace_id, entry.span_id) = read_trace(backend, &call_id).await;
                log.record(entry);
            }
            .with_current_subscriber(),
        );
    }

    pub fn record(&self, entry: AuditEntry) {
        let storage = entry.storage;
        let span_id = entry.span_id.clone();
        let at = (self.now)();
        let event = event_of(
            entry,
            Uuid::now_v7().to_string(),
            at.map_or(0, Ts::unix_micros),
        );
        log_line(&event, &span_id, at);
        let Some(queue) = &self.queue else {
            return;
        };
        let Some(at) = at else {
            not_stored(&event, "the Backend's time could not be read");
            return;
        };
        if storage == AuditStorage::OncePerPeer && !self.admits_peer(&event, at) {
            return;
        }
        let sent = queue
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|sender| {
                sender
                    .try_send(event.clone())
                    .map_err(|refused| matches!(refused, mpsc::error::TrySendError::Full(_)))
            });
        match sent {
            Some(Ok(())) => {}
            Some(Err(true)) => {
                not_stored(
                    &event,
                    "the queue of records waiting for the Backend is full",
                );
            }
            Some(Err(false)) | None => {
                not_stored(&event, "the node is stopping");
            }
        }
    }

    /// Stops taking records for the Backend, then waits until every record already taken is appended or `give_up`
    /// completes, whichever comes first; the records that are then left, and the one being appended, are reported
    /// on the log as not stored.
    pub async fn finish(&self, give_up: impl Future<Output = ()>) {
        let mut give_up = std::pin::pin!(give_up);
        let mut ended_early = false;
        tokio::select! {
            () = self.late.idle() => {}
            () = give_up.as_mut() => ended_early = true,
        }
        let Some(queue) = &self.queue else {
            return;
        };
        drop(
            queue
                .sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let worker = queue
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(Worker {
            mut task,
            give_up: abandon,
        }) = worker
        else {
            return;
        };
        tokio::select! {
            _ = &mut task => {}
            () = async { if !ended_early { give_up.as_mut().await } } => {
                abandon.send(()).unwrap_or_default();
                drop(task.await);
            }
        }
    }

    fn admits_peer(&self, event: &AuditEvent, at: Ts) -> bool {
        let ip = event.actor.as_ref().map_or("", |actor| actor.ip.as_str());
        self.peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .admit(ip, at)
    }
}

async fn append_queued(
    backend: &'static dyn Backend,
    mut receiver: mpsc::Receiver<AuditEvent>,
    mut abandoned: oneshot::Receiver<()>,
) {
    loop {
        let event = tokio::select! {
            biased;
            _ = &mut abandoned => break,
            next = receiver.recv() => match next {
                Some(event) => event,
                None => return,
            },
        };
        tokio::select! {
            biased;
            _ = &mut abandoned => {
                not_stored(&event, "the node stopped before the Backend answered");
                break;
            }
            appended = backend.append_audit(event.clone()) => {
                if let Err(source) = appended {
                    not_stored(&event, &source.to_string());
                }
            }
        }
    }
    receiver.close();
    while let Ok(event) = receiver.try_recv() {
        not_stored(&event, "the node stopped before the record was appended");
    }
}

fn not_stored(event: &AuditEvent, why: &str) {
    error!(
        target: AUDIT_TARGET,
        id = %event.id,
        action = %event.action,
        error = %why,
        "the audit record was not stored in the Backend; its log line is its only copy"
    );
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

/// Writes the record to the log; `at` is the Backend's time, which a line leaves out when it could not be read
/// rather than write an epoch that reads as a date.
fn log_line(event: &AuditEvent, span_id: &str, at: Option<Ts>) {
    let actor = event.actor.clone().unwrap_or_default();
    let details = event
        .details
        .iter()
        .flat_map(|details| details.fields.iter())
        .map(|(name, value)| match &value.kind {
            Some(Kind::StringValue(text)) => format!("{name}={}", escaped_detail(text)),
            _ => name.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    info!(
        target: AUDIT_TARGET,
        id = %event.id,
        ts = at.map(Ts::unix_micros),
        surface = %printable(&actor.surface),
        subject = %printable(&actor.subject),
        client_id = %printable(&actor.client_id),
        ip = %printable(&actor.ip),
        action = %event.action,
        target = %printable(&event.target),
        outcome = %event.outcome,
        trace_id = %printable(&event.trace_id),
        span_id = %printable(span_id),
        details = %details,
    );
}

/// `text` with each control character written as its escape, so a value cannot end its line in the text format.
fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|character| {
            if character.is_control() {
                character.escape_default().collect::<Vec<_>>()
            } else {
                vec![character]
            }
        })
        .collect()
}

/// A detail's value, printable and with `\` and `;` escaped, so that it cannot end its detail and start another.
fn escaped_detail(text: &str) -> String {
    printable(&text.replace('\\', "\\\\").replace(';', "\\;"))
}

#[cfg(test)]
#[path = "audit_test.rs"]
mod audit_test;
