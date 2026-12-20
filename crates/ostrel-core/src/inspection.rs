//! An admin's inspection of the payload of one call: its request while it runs, its result or declared error once
//! it has ended.
//!
//! The call is read through [`InspectableCall`], which has no field for the user token the call forwards, so no
//! answer of an inspection can hold it. The role, the op's `inspectable` in the call's own revision and the part
//! asked for are all judged before any payload is read or any key asked for, so a refusal opens nothing.

use std::collections::BTreeSet;

use bytes::Bytes;
use ostrel_backend::types::{CallRecord, CallState};
use ostrel_backend::{Backend, BackendError};
use ostrel_crypto::Purpose;
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_registry::latest_revisions::LatestRevisions;

use crate::call_revision::{CallRevisions, RevisionOfCall, RevisionUnread, TellingRefused};
use crate::payload_seal::{PayloadSeal, SealFailure, carries_request};
use crate::sealed_result::{Opening, ResultHome, open_outcome, open_response};

/// Which payload of a call is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadPart {
    Request,
    Result,
}

/// What the asker may do, as the surface it came through decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clearance {
    Admin,
    NotAdmin,
}

/// A payload shown as JSON. `error_type` is the declared error's type when the call ended with one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspected {
    pub part: PayloadPart,
    pub error_type: Option<String>,
    pub json: Vec<u8>,
}

/// Why a payload is not shown. No variant holds a payload or a token.
#[derive(Debug, thiserror::Error)]
pub enum InspectionRefused {
    #[error("inspecting a payload needs the admin role")]
    NotAdmin,
    #[error("no call has this id")]
    NoSuchCall,
    #[error("the op {op} is not inspectable in the revision the call ran under")]
    NotInspectable { op: String },
    #[error("the request of a call that has ended is no longer kept")]
    RequestGone,
    #[error("the call has not ended, so it has no result yet")]
    ResultPending,
    #[error("the call no longer keeps its result")]
    ResultExpired,
    #[error("the call ended with neither a response nor a declared error to show")]
    NoResult,
    #[error("the result of a Broadcast is the results of its branches: name a branch")]
    Broadcast,
    #[error("the call is not a Broadcast, so it has no branches")]
    NotABroadcast,
    #[error("the Broadcast has no branch for the group `{group}`")]
    NoSuchBranch { group: String },
    #[error("stream items are never shown")]
    StreamItems,
    /// The payload cannot be told: the revision it ran under is gone or does not tell it, the record is not one
    /// to read, or what is stored is no envelope for its place. Never shown as bytes.
    #[error("the payload cannot be shown: {0}")]
    Unreadable(String),
    #[error("the key for the payload is unavailable")]
    KeyUnavailable { transient: bool },
    #[error("the Backend could not be read: {0}")]
    Backend(#[from] BackendError),
}

impl From<RevisionUnread> for InspectionRefused {
    fn from(unread: RevisionUnread) -> Self {
        match unread {
            RevisionUnread::NoSuchCall => Self::NoSuchCall,
            RevisionUnread::Backend(error) => Self::Backend(error),
            RevisionUnread::BadRecord(_) | RevisionUnread::Unreadable { .. } => {
                Self::Unreadable(unread.to_string())
            }
        }
    }
}

impl From<TellingRefused> for InspectionRefused {
    fn from(refused: TellingRefused) -> Self {
        Self::Unreadable(refused.to_string())
    }
}

impl From<SealFailure> for InspectionRefused {
    fn from(failure: SealFailure) -> Self {
        match failure {
            SealFailure::KeyUnavailable { transient, .. } => Self::KeyUnavailable { transient },
            SealFailure::Corrupt(_) | SealFailure::Cipher(_) => {
                Self::Unreadable(failure.to_string())
            }
        }
    }
}

/// The part of a call's record an inspection reads. It has no field for the forwarded token, so the token is
/// unreachable from it.
#[derive(Debug)]
pub struct InspectableCall {
    call_id: CallId,
    op: OpId,
    revision: u32,
    pattern: ExchangePattern,
    state: CallState,
    broadcast: bool,
    inspectable: bool,
    home: ResultHome,
    request: Bytes,
}

impl InspectableCall {
    /// The call `record` describes, without the token it holds.
    pub fn of_record(record: CallRecord) -> Result<Self, InspectionRefused> {
        let CallRecord {
            init,
            forwarded_token: _,
            dedup: _,
            admitted_at: _,
            deadline,
            wait_until: _,
            state,
            cancel: _,
            collect: _,
            branches: _,
            decided_outcome: _,
            progress: _,
            outcome: _,
            expires_at: _,
            span_id: _,
        } = record;
        let unreadable = |what: &str| {
            InspectionRefused::Unreadable(format!("the record of the call has no usable {what}"))
        };
        let call_id = init
            .call_id
            .parse()
            .map_err(|_not_an_id| unreadable("call id"))?;
        let op = init
            .op_id
            .parse()
            .map_err(|_not_an_op| unreadable("op id"))?;
        let policy = init
            .policy
            .as_ref()
            .ok_or_else(|| unreadable("policy snapshot"))?;
        Ok(Self {
            call_id,
            op,
            revision: init.revision,
            pattern: ExchangePattern::try_from(init.exchange_pattern)
                .map_err(|_unknown| unreadable("exchange pattern"))?,
            state,
            broadcast: policy.dispatch == i32::from(Dispatch::Broadcast),
            inspectable: policy.inspectable,
            home: ResultHome::of_init(&init, deadline),
            request: Bytes::from(init.request),
        })
    }

    pub const fn op(&self) -> &OpId {
        &self.op
    }

    pub const fn revision(&self) -> u32 {
        self.revision
    }

    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }
}

/// Reads the call an admin asks about and shows one of its payloads.
pub struct Inspection<'a> {
    backend: &'a dyn Backend,
    latest: &'a LatestRevisions,
    seal: &'a PayloadSeal,
}

impl<'a> Inspection<'a> {
    pub const fn new(
        backend: &'a dyn Backend,
        latest: &'a LatestRevisions,
        seal: &'a PayloadSeal,
    ) -> Self {
        Self {
            backend,
            latest,
            seal,
        }
    }

    /// The payload `part` of call `call_id` as JSON, or why it is not shown.
    pub async fn inspect(
        &self,
        call_id: CallId,
        part: PayloadPart,
        clearance: Clearance,
    ) -> Result<Inspected, InspectionRefused> {
        if clearance != Clearance::Admin {
            return Err(InspectionRefused::NotAdmin);
        }
        let record = self
            .backend
            .call(&call_id)
            .await?
            .ok_or(InspectionRefused::NoSuchCall)?;
        let call = InspectableCall::of_record(record)?;
        if !call.inspectable {
            return Err(InspectionRefused::NotInspectable {
                op: call.op.to_string(),
            });
        }
        match part {
            PayloadPart::Request => self.request(&call).await,
            PayloadPart::Result => self.result(&call).await,
        }
    }

    /// The result of the branch of `group` of a finished Broadcast as JSON, opened as the answer of a call is, or
    /// why it is not shown. A Broadcast that has not ended has no fixed results, so none is shown.
    pub async fn inspect_branch(
        &self,
        call_id: CallId,
        group: &str,
        clearance: Clearance,
    ) -> Result<Inspected, InspectionRefused> {
        if clearance != Clearance::Admin {
            return Err(InspectionRefused::NotAdmin);
        }
        let record = self
            .backend
            .call(&call_id)
            .await?
            .ok_or(InspectionRefused::NoSuchCall)?;
        let call = InspectableCall::of_record(record)?;
        if !call.inspectable {
            return Err(InspectionRefused::NotInspectable {
                op: call.op.to_string(),
            });
        }
        if !call.broadcast {
            return Err(InspectionRefused::NotABroadcast);
        }
        if !call.is_terminal() {
            return Err(InspectionRefused::ResultPending);
        }
        let revision = self.revision(&call).await?;
        let branch = self
            .backend
            .branch_results(&call_id, &BTreeSet::new())
            .await?
            .ok_or(InspectionRefused::NoSuchCall)?
            .into_iter()
            .find(|branch| branch.group == group)
            .ok_or_else(|| InspectionRefused::NoSuchBranch {
                group: group.to_owned(),
            })?;
        let id = call.call_id.to_string();
        let opening = Opening::once(self.seal);
        let outcome = branch.outcome.ok_or(InspectionRefused::NoResult)?;
        self.shown(
            &call,
            &revision,
            (outcome, Bytes::from(branch.payload)),
            &opening,
            &id,
        )
        .await
    }

    async fn revision(&self, call: &InspectableCall) -> Result<RevisionOfCall, InspectionRefused> {
        Ok(CallRevisions::new(self.backend, self.latest)
            .of_op(&call.op, call.revision)
            .await?)
    }

    async fn request(&self, call: &InspectableCall) -> Result<Inspected, InspectionRefused> {
        if !carries_request(call.pattern) {
            return Err(InspectionRefused::StreamItems);
        }
        if call.is_terminal() {
            return Err(InspectionRefused::RequestGone);
        }
        let revision = self.revision(call).await?;
        let plain = if call.request.is_empty() {
            call.request.clone()
        } else {
            let id = call.call_id.to_string();
            self.seal
                .open(
                    call.home.encrypt_payloads(),
                    &call.home.place(&id, Purpose::Request),
                    call.request.clone(),
                )
                .await?
        };
        Ok(Inspected {
            part: PayloadPart::Request,
            error_type: None,
            json: revision.request_json(&plain)?,
        })
    }

    async fn result(&self, call: &InspectableCall) -> Result<Inspected, InspectionRefused> {
        if call.broadcast {
            return Err(InspectionRefused::Broadcast);
        }
        if !call.is_terminal() {
            return Err(InspectionRefused::ResultPending);
        }
        let revision = self.revision(call).await?;
        let stored = self
            .backend
            .result(&call.call_id)
            .await?
            .ok_or(InspectionRefused::ResultExpired)?;
        let outcome = stored.outcome.ok_or(InspectionRefused::NoResult)?;
        let id = call.call_id.to_string();
        self.shown(
            call,
            &revision,
            (outcome, Bytes::from(stored.payload)),
            &Opening::once(self.seal),
            &id,
        )
        .await
    }

    /// The answer `outcome` and `payload` make, opened and told as JSON by `revision`: a declared error with its
    /// type, or the response.
    async fn shown(
        &self,
        call: &InspectableCall,
        revision: &RevisionOfCall,
        (outcome, payload): (Outcome, Bytes),
        opening: &Opening<'_>,
        id: &str,
    ) -> Result<Inspected, InspectionRefused> {
        if outcome.app_error.is_some() {
            let opened = open_outcome(opening, &call.home, id, outcome).await?;
            let error = opened.app_error.ok_or(InspectionRefused::NoResult)?;
            return Ok(Inspected {
                part: PayloadPart::Result,
                json: revision.declared_error_json(&error)?,
                error_type: Some(error.r#type),
            });
        }
        if outcome.code() != OutcomeCode::Ok {
            return Err(InspectionRefused::NoResult);
        }
        if response_is_stream(call.pattern) {
            return Err(InspectionRefused::StreamItems);
        }
        let response = open_response(opening, &call.home, id, payload).await?;
        Ok(Inspected {
            part: PayloadPart::Result,
            error_type: None,
            json: revision.result_json(&response)?,
        })
    }
}

/// Whether the response of an op of this exchange pattern is a stream of items, not one message.
const fn response_is_stream(pattern: ExchangePattern) -> bool {
    match pattern {
        ExchangePattern::RequestStream | ExchangePattern::Channel => true,
        ExchangePattern::Unspecified
        | ExchangePattern::RequestResponse
        | ExchangePattern::StreamRequest => false,
    }
}

#[cfg(test)]
#[path = "inspection_test.rs"]
mod inspection_test;
