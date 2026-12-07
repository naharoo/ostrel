//! The use cases of the call lifecycle the Gateway service drives.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ostrel_config::ListenerConfig;
use ostrel_core::admission::caller::Caller;
use ostrel_core::admission::rejection::AdmissionError;
use ostrel_core::admission::{AdmissionRequest, AdmittedCall};
use ostrel_core::attachments::{Attached, Attachment, CallLookup, CallRefused, CallWatch, Waiting};
use ostrel_core::cancellation::{CancelReason, CancelResult, KeyCancelRefused};
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::gateway::v1::BranchResult;

/// What a use case answers once it has read the Backend.
type Answer<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub type Admit =
    Arc<dyn Fn(AdmissionRequest) -> Answer<Result<AdmittedCall, AdmissionError>> + Send + Sync>;
pub type AttachToCall = Arc<
    dyn Fn(Caller, CallId, Option<Duration>) -> Answer<Result<Attached, CallRefused>> + Send + Sync,
>;
/// A watch of the call a party waits on, opened before its first read.
pub type WatchCall = Arc<dyn Fn(CallId) -> Answer<CallWatch> + Send + Sync>;
pub type PollAttachment =
    Arc<dyn Fn(Attachment) -> Answer<Result<Waiting, CallRefused>> + Send + Sync>;
/// The branches of a Broadcast that ended and are not among the groups the party was given.
pub type ReadEndedBranches = Arc<
    dyn Fn(Attachment, BTreeSet<String>) -> Answer<Result<Vec<BranchResult>, CallRefused>>
        + Send
        + Sync,
>;
pub type LookUpCall =
    Arc<dyn Fn(Caller, CallId) -> Answer<Result<CallLookup, CallRefused>> + Send + Sync>;
pub type RequestCancel = Arc<
    dyn Fn(Caller, CallId, CancelReason) -> Answer<Result<CancelResult, CallRefused>> + Send + Sync,
>;
/// A cancel of the call a party's own dedup scope holds under a key, for an op.
pub type RequestCancelByKey = Arc<
    dyn Fn(
            Caller,
            OpId,
            String,
            CancelReason,
            ListenerConfig,
        ) -> Answer<Result<CancelResult, KeyCancelRefused>>
        + Send
        + Sync,
>;

/// The call lifecycle as the gRPC listener drives it: one function per use case, so the listener holds
/// neither the Backend nor the node's own configuration. The composition root binds each of them to
/// `ostrel-core`, which owns every rule they apply.
#[derive(Clone)]
pub struct CallUseCases {
    pub admit: Admit,
    pub attach: AttachToCall,
    pub watch: WatchCall,
    pub poll: PollAttachment,
    pub ended_branches: ReadEndedBranches,
    pub look_up: LookUpCall,
    pub cancel: RequestCancel,
    pub cancel_by_key: RequestCancelByKey,
}
