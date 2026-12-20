//! Cancelling a call, for every party attached to it.

use ostrel_backend::types::{CallRecord, CallSelector, CancelRequest};
use ostrel_backend::{Backend, BackendError, Clock, system_time};
use std::sync::Arc;

use ostrel_config::{ListenerConfig, ListenerKind};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, RejectReason};

pub use ostrel_backend::types::{
    CallMove, CancelReason, CancelReasonError, CancelResult, LedTo, Made, Moved,
};

use crate::admission::caller::Caller;
use crate::admission::idempotency_key::{IdempotencyKey, KeyError};
use crate::admission::rejection::Rejection;
use crate::attachments::CallRefused;
use crate::attachments::lookup::{internal, rejected};
use crate::audit::{AuditAction, AuditActor, AuditEntry, AuditLog, AuditOutcome, AuditStorage};
use crate::call_authz::{CallAuthz, ScopeRefused, log_refusal};
use crate::operator_cancel::OperatorCancels;
use crate::trace_context::TraceId;

/// What the party of an accepted call's stream is to the call, which decides who judges a cancel it sends there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallRole {
    /// The party made the call: its admission created it. Holding the call's own stream is stronger evidence of
    /// being the party than any scope key, so the party may always cancel the call from it.
    MadeTheCall,
    /// The party attached to a call, or joined one by its idempotency key: it did not make it, so the op's
    /// cancel rule judges its cancel as it judges any other party's.
    Attached,
}

/// Why a cancel by key was refused before any call was named.
#[derive(Debug, thiserror::Error)]
pub enum KeyCancelRefused {
    /// The party has no identity that defines a dedup scope, so it names no key.
    #[error("the party has no dedup scope")]
    AnonymousParty,
    #[error("{0}")]
    InvalidKey(KeyError),
    /// The listener does not show the op, which the party is told as an `Invoke` of it on that listener would
    /// tell it.
    #[error("{0}")]
    Op(Rejection),
    #[error("the party's dedup scope could not be resolved")]
    ScopeUnresolved,
    #[error("the backend could not be read: {0}")]
    Backend(BackendError),
}

impl KeyCancelRefused {
    /// The outcome the party gets, which says what the spec allows and nothing more.
    pub fn outcome(&self) -> Outcome {
        match self {
            Self::AnonymousParty => rejected(
                RejectReason::PermissionDenied,
                "permission denied".to_owned(),
            ),
            Self::InvalidKey(error) => rejected(RejectReason::InvalidArgument, error.to_string()),
            Self::Op(rejection) => Outcome {
                detail_code: rejection.detail_code().to_owned(),
                ..rejected(rejection.reason(), rejection.detail())
            },
            Self::ScopeUnresolved => rejected(
                RejectReason::InvalidArgument,
                "the party's dedup scope could not be resolved".to_owned(),
            ),
            Self::Backend(_) => internal(String::new()),
        }
    }
}

impl PartialEq for KeyCancelRefused {
    /// A Backend error carries an adapter's own cause, which no two of them share, so no two of them are
    /// equal; every other refusal compares by what it holds.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::AnonymousParty, Self::AnonymousParty)
            | (Self::ScopeUnresolved, Self::ScopeUnresolved) => true,
            (Self::InvalidKey(ours), Self::InvalidKey(theirs)) => ours == theirs,
            (Self::Op(ours), Self::Op(theirs)) => ours == theirs,
            _ => false,
        }
    }
}

/// The cancels of one node: it reads the call a party named, applies the op's cancel rule to that party, and
/// asks the Backend to stop the call.
pub struct Cancellations<'a> {
    backend: &'a dyn Backend,
    clock: &'a dyn Clock,
    authz: CallAuthz<'a>,
    audit: Option<Arc<AuditLog>>,
}

impl<'a> Cancellations<'a> {
    pub fn new(backend: &'a dyn Backend, clock: &'a dyn Clock, authz: CallAuthz<'a>) -> Self {
        Self {
            backend,
            clock,
            authz,
            audit: None,
        }
    }

    /// The same cancels, each of which a party makes taking effect recorded as `call.cancelled` in `audit`.
    #[must_use]
    pub fn audited_by(self, audit: Arc<AuditLog>) -> Self {
        Self {
            audit: Some(audit),
            ..self
        }
    }

    /// Requests on `party`'s behalf that the call stop. A call none of whose attempts was claimed completes
    /// `CANCELLED` and is guaranteed not to have executed; a running one keeps running with `CANCELLED` as its
    /// pending outcome while its attempt stops, so the parties waiting on it have their answer without waiting
    /// for the handler. Idempotent: a call that already finished keeps the outcome it has, and a second cancel
    /// of a stopping call changes nothing.
    ///
    /// A party the op's cancel rule refuses is answered `NotFound`, exactly as a party that named a call that
    /// does not exist, so a cancel never confirms a call id. The principal the record and the audit log keep
    /// is the one the node authenticated, never one a caller supplied.
    async fn cancel_judged(
        &self,
        party: &Caller,
        call_id: CallId,
        reason: &CancelReason,
    ) -> Result<Judged, CallRefused> {
        let Some(record) = self
            .backend
            .call(&call_id)
            .await
            .map_err(CallRefused::Backend)?
        else {
            return Ok(Judged::unread(CancelResult::NotFound));
        };
        self.cancel_read(party, call_id, &record, reason).await
    }

    #[cfg(test)]
    pub(crate) async fn cancel(
        &self,
        party: &Caller,
        call_id: CallId,
        reason: &CancelReason,
    ) -> Result<CancelResult, CallRefused> {
        self.cancel_judged(party, call_id, reason)
            .await
            .map(|judged| judged.result)
    }

    /// A cancel the party of an accepted call's stream sends on that stream, for the call the stream belongs to.
    /// The party that made the call may always cancel it from there, whatever the op's cancel rule says; any
    /// other party is judged by the rule as `cancel` judges it. The call is the stream's, never one the party
    /// names, so nothing here reaches another call.
    pub async fn cancel_from_stream(
        &self,
        party: &Caller,
        call_id: CallId,
        reason: &CancelReason,
        role: CallRole,
        surface: ListenerKind,
    ) -> Result<CancelResult, CallRefused> {
        let judged = match role {
            CallRole::MadeTheCall => Judged::unread(
                self.cancel_unruled(call_id, &party.client.id, reason)
                    .await?,
            ),
            CallRole::Attached => self.cancel_judged(party, call_id, reason).await?,
        };
        self.record_made(party, reason, surface, &judged);
        Ok(judged.result)
    }

    /// A standalone cancel by call id of a party on `listener`: a call whose op the listener does not show is
    /// answered `NotFound` as a call that does not exist is, and nothing is cancelled. A cancel sent on a
    /// call's own stream needs no such check, the stream having been opened through the listener's.
    pub async fn cancel_on(
        &self,
        party: &Caller,
        call_id: CallId,
        reason: &CancelReason,
        listener: &ListenerConfig,
    ) -> Result<CancelResult, CallRefused> {
        let Some(record) = self
            .backend
            .call(&call_id)
            .await
            .map_err(CallRefused::Backend)?
        else {
            return Ok(CancelResult::NotFound);
        };
        if let Err(hidden) = self.authz.ensure_seen_on(listener, call_id, &record) {
            log_refusal(&hidden);
            return Ok(CancelResult::NotFound);
        }
        let judged = self.cancel_read(party, call_id, &record, reason).await?;
        self.record_made(party, reason, listener.kind, &judged);
        Ok(judged.result)
    }

    /// Cancels the call `call_id` because the caller of its stream left, which is the node acting and not the
    /// caller: no cancel rule is asked, so a caller no rule can name (an anonymous one) is not left running a
    /// streaming call nobody waits for. `by` is the principal the record keeps, the Client the call was made
    /// by.
    pub async fn cancel_unruled(
        &self,
        call_id: CallId,
        by: &str,
        reason: &CancelReason,
    ) -> Result<CancelResult, CallRefused> {
        OperatorCancels::new(self.backend)
            .cancel(call_id, by, reason)
            .await
            .map_err(CallRefused::Backend)
    }

    /// Cancels the call whose record was read, if the op's cancel rule lets `party` cancel it.
    async fn cancel_read(
        &self,
        party: &Caller,
        call_id: CallId,
        record: &CallRecord,
        reason: &CancelReason,
    ) -> Result<Judged, CallRefused> {
        if let Err(not_authorized) =
            self.authz
                .authorize_cancel(party, call_id, record, system_time(self.clock.wall_now()))
        {
            log_refusal(&not_authorized);
            return Ok(Judged::unread(CancelResult::NotFound));
        }
        let result = self
            .backend
            .cancel(
                CallSelector::CallId(call_id),
                CancelRequest {
                    reason: reason.as_str().to_owned(),
                    by: party.client.id.clone(),
                },
            )
            .await
            .map_err(CallRefused::Backend)?;
        Ok(Judged::of_record(result, record))
    }

    /// Requests on `party`'s behalf that the call its dedup scope holds under `key` for `op` stop. The scope is
    /// computed from the party, never named by it, so a party can only reach the keys of its own scope; a call
    /// is cancelled only when the op's cancel rule lets the party cancel it, exactly as by call id.
    ///
    /// The cancel is sent for the call the rule was applied to, by its call id: if that call ended and its key
    /// went to another call meanwhile, the answer is the finished call's, and the other call is untouched.
    ///
    /// An op `listener` does not show is refused exactly as an op nobody knows, before the Backend is read, so
    /// a cancel never tells which ops exist behind a listener. An op whose contract became INVALID is still
    /// shown, so its calls can be cancelled.
    ///
    /// `NotFound` means no live call of the party's scope holds the key, which is also what a cancel sent again
    /// finds once the first one completed a call no responder had claimed: that call ended `CANCELLED` and its
    /// key was released, and the call id the first answer carried reads the outcome.
    pub async fn cancel_by_key(
        &self,
        party: &Caller,
        op: &OpId,
        key: &str,
        reason: &CancelReason,
        listener: &ListenerConfig,
    ) -> Result<CancelResult, KeyCancelRefused> {
        let key = IdempotencyKey::parse(key).map_err(KeyCancelRefused::InvalidKey)?;
        let scope =
            self.authz
                .dedup_scope(party, op, listener)
                .map_err(|refused| match refused {
                    ScopeRefused::Op(rejection) => KeyCancelRefused::Op(rejection),
                    ScopeRefused::Unresolved => KeyCancelRefused::ScopeUnresolved,
                })?;
        if scope.is_empty() {
            return Err(KeyCancelRefused::AnonymousParty);
        }
        let Some(held) = self
            .backend
            .dedup_record(op, &scope, key.as_str())
            .await
            .map_err(KeyCancelRefused::Backend)?
        else {
            return Ok(CancelResult::NotFound);
        };
        let Some(record) = self
            .backend
            .call(&held.call_id)
            .await
            .map_err(KeyCancelRefused::Backend)?
        else {
            return Ok(CancelResult::NotFound);
        };
        if let Err(not_authorized) = self.authz.authorize_cancel(
            party,
            held.call_id,
            &record,
            system_time(self.clock.wall_now()),
        ) {
            log_refusal(&not_authorized);
            return Ok(CancelResult::NotFound);
        }
        let result = self
            .backend
            .cancel(
                CallSelector::CallId(held.call_id),
                CancelRequest {
                    reason: reason.as_str().to_owned(),
                    by: party.client.id.clone(),
                },
            )
            .await
            .map_err(KeyCancelRefused::Backend)?;
        let judged = Judged::of_record(result, &record);
        self.record_made(party, reason, listener.kind, &judged);
        Ok(judged.result)
    }

    /// Records the cancel of `party` as `call.cancelled` when the Backend made it. A cancel that made nothing,
    /// a repeat of one already made or of a call already finished, is not an event and reads nothing, and one
    /// that found no call or failed is not recorded here. The record is in the trace of the call: a cancel that
    /// read the call's record to judge it carries the trace from it, and one that read none has the audit log read
    /// it, in a unit of its own, so that the answer never waits for it.
    fn record_made(
        &self,
        party: &Caller,
        reason: &CancelReason,
        surface: ListenerKind,
        judged: &Judged,
    ) {
        let (CancelResult::Stopping { call_id, moved }
        | CancelResult::Finished { call_id, moved, .. }) = &judged.result
        else {
            return;
        };
        let (Some(audit), Made::New) = (&self.audit, moved.made) else {
            return;
        };
        let entry = AuditEntry {
            action: AuditAction::CallCancelled,
            actor: AuditActor {
                surface: surface.name().to_owned(),
                subject: String::new(),
                client_id: party.client.id.clone(),
                ip: String::new(),
            },
            target: call_id.to_string(),
            details: vec![("reason", reason.as_str().to_owned())],
            outcome: AuditOutcome::Accepted,
            trace_id: judged.trace_id.clone().unwrap_or_default(),
            span_id: judged.span_id.clone().unwrap_or_default(),
            storage: AuditStorage::Always,
        };
        if judged.trace_id.is_some() {
            audit.record(entry);
        } else {
            audit.record_in_trace_of(entry, *call_id);
        }
    }
}

/// What a cancel answered, and the trace of its call where the cancel had the call's record in hand.
struct Judged {
    result: CancelResult,
    trace_id: Option<String>,
    span_id: Option<String>,
}

impl Judged {
    fn unread(result: CancelResult) -> Self {
        Self {
            result,
            trace_id: None,
            span_id: None,
        }
    }

    fn of_record(result: CancelResult, record: &CallRecord) -> Self {
        let trace = TraceId::of_call(record);
        Self {
            result,
            trace_id: Some(trace.map_or_else(String::new, |id| id.to_string())),
            span_id: Some(trace.map_or_else(String::new, |_id| record.span_id.to_string())),
        }
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
