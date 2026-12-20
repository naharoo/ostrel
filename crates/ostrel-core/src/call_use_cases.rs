//! The use cases of the call lifecycle a listener drives.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::admission::caller::Caller;
use crate::admission::rejection::AdmissionError;
use crate::admission::{AdmissionRequest, AdmittedCall};
use crate::attachments::{
    Attached, Attachment, CallLookup, CallRefused, CallWatch, CancelAnswer, Polled, Waiting,
};
use crate::call_log::LogTrace;
use crate::cancellation::{CallRole, CancelReason, CancelResult, KeyCancelRefused};
use crate::stream_reader::{Batch, ChannelReader, CreditForwarder, Forward, ReadFailed};
use crate::stream_writer::{ChannelGrants, ChannelWriter, WriteRefused};
use ostrel_config::{ListenerConfig, ListenerKind};
use ostrel_gateway_proto::identifiers::{CallId, OpId};

/// What a use case answers once it has read the Backend.
type Answer<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// An admission of a call, which answers the caller it identified along with the call it admitted.
pub type Admit = Arc<
    dyn Fn(AdmissionRequest) -> Answer<Result<(Caller, AdmittedCall), AdmissionError>>
        + Send
        + Sync,
>;
/// An attach of a party on a listener, which only shows it the calls of the ops that listener exposes.
pub type AttachToCall = Arc<
    dyn Fn(
            Caller,
            CallId,
            Option<Duration>,
            Option<OpId>,
            ListenerConfig,
        ) -> Answer<Result<(Attached, Option<LogTrace>), CallRefused>>
        + Send
        + Sync,
>;
/// A watch of the call a party waits on, opened before its first read.
pub type WatchCall = Arc<dyn Fn(CallId) -> Answer<CallWatch> + Send + Sync>;
pub type PollAttachment =
    Arc<dyn Fn(Attachment) -> Answer<Result<Waiting, CallRefused>> + Send + Sync>;
/// A read of the attachment's call that also says which branches of a Broadcast to send the party, given
/// the groups it was already sent.
pub type PollAttachmentWithBranches =
    Arc<dyn Fn(Attachment, BTreeSet<String>) -> Answer<Result<Polled, CallRefused>> + Send + Sync>;
/// A read of the attachment's call that also carries the call's latest progress report, and no branch.
pub type PollAttachmentWithProgress =
    Arc<dyn Fn(Attachment) -> Answer<Result<Polled, CallRefused>> + Send + Sync>;
/// Where a call stands for a party on a listener, which only shows it the calls of the ops that listener
/// exposes.
pub type LookUpCall = Arc<
    dyn Fn(Caller, CallId, ListenerConfig) -> Answer<Result<CallLookup, CallRefused>> + Send + Sync,
>;
/// Where a call stands after a cancel the party was allowed to make: the attach rule does not apply, and the
/// listener still decides which calls it shows.
pub type LookUpAfterCancel = Arc<
    dyn Fn(Caller, CallId, ListenerConfig) -> Answer<Result<CancelAnswer, CallRefused>>
        + Send
        + Sync,
>;
/// A cancel the call's own stream sends: the stream was opened through its listener's check. What the party is to
/// the call says whether the op's cancel rule judges the cancel.
pub type RequestCancel = Arc<
    dyn Fn(
            Caller,
            CallId,
            CancelReason,
            CallRole,
            ListenerKind,
        ) -> Answer<Result<CancelResult, CallRefused>>
        + Send
        + Sync,
>;
/// The cancel of a streaming call whose caller left, which the node makes and so no party's cancel rule judges.
/// It names the Client the call was made by, which the call's record keeps as the one who cancelled it.
pub type CancelUnruled = Arc<
    dyn Fn(CallId, String, CancelReason) -> Answer<Result<CancelResult, CallRefused>> + Send + Sync,
>;
/// A standalone cancel by call id of a party on a listener, which only reaches the calls of the ops that
/// listener exposes.
pub type RequestCancelOnListener = Arc<
    dyn Fn(
            Caller,
            CallId,
            CancelReason,
            ListenerConfig,
        ) -> Answer<Result<CancelResult, CallRefused>>
        + Send
        + Sync,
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

/// The item a caller sent, appended to its channel as the caller numbered it.
pub type AppendItem =
    Arc<dyn Fn(ChannelWriter, u64, Vec<u8>) -> Answer<Result<(), WriteRefused>> + Send + Sync>;
/// The end marker a caller sent, appended to its channel as the caller numbered it.
pub type AppendEnd =
    Arc<dyn Fn(ChannelWriter, u64) -> Answer<Result<(), WriteRefused>> + Send + Sync>;
/// The credits a caller granted, added to the grants of the channel it receives on. The grants come back with
/// the total they now keep.
pub type GrantCredits = Arc<
    dyn Fn(ChannelGrants, u32, u64) -> Answer<(ChannelGrants, Result<(), WriteRefused>)>
        + Send
        + Sync,
>;

/// The next entries of a channel from the reader's position, which comes back moved past what it returned.
pub type ReadStream =
    Arc<dyn Fn(ChannelReader) -> Answer<(ChannelReader, Result<Batch, ReadFailed>)> + Send + Sync>;
/// What the grant of a channel grew by since its client was told, which the forwarder comes back remembering.
pub type TellCredits = Arc<
    dyn Fn(CreditForwarder) -> Answer<(CreditForwarder, Result<Forward, ReadFailed>)> + Send + Sync,
>;

/// Ends the stream of a call `STREAM_INTERRUPTED`, as a node does for a stream whose Session it lost, with the
/// detail code that says why where the node knows (`SEQ_GAP`). Whether the Backend took it or the call had ended is
/// no difference to the Session, which is over.
pub type InterruptStream = Arc<
    dyn Fn(CallId, Option<&'static str>) -> Answer<Result<(), crate::responders::BackendError>>
        + Send
        + Sync,
>;

/// Ends the stream of a call with the outcome the node decided for an item that broke its policy.
pub type EndStreamViolating = Arc<
    dyn Fn(
            CallId,
            ostrel_gateway_proto::ostrel::gateway::v1::Outcome,
        ) -> Answer<Result<(), crate::responders::BackendError>>
        + Send
        + Sync,
>;

/// Which channel of a stream an item was appended to: `Up` carries the caller's items, `Down` the Responder's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemDirection {
    Up,
    Down,
}

/// Says that an item of a stream of an op was appended, for the node's count of them.
pub type CountStreamItem = Arc<dyn Fn(&OpId, ItemDirection) + Send + Sync>;

/// The call lifecycle as a listener drives it: one function per use case, so the listener holds neither the
/// Backend nor the node's own configuration. The composition root binds each of them to the rules this crate
/// owns.
#[derive(Clone)]
pub struct CallUseCases {
    pub admit: Admit,
    pub attach: AttachToCall,
    pub watch: WatchCall,
    pub poll: PollAttachment,
    pub poll_branches: PollAttachmentWithBranches,
    pub poll_progress: PollAttachmentWithProgress,
    pub look_up: LookUpCall,
    pub look_up_after_cancel: LookUpAfterCancel,
    pub cancel: RequestCancel,
    pub cancel_unruled: CancelUnruled,
    pub cancel_on: RequestCancelOnListener,
    pub cancel_by_key: RequestCancelByKey,
    pub append_item: AppendItem,
    pub append_end: AppendEnd,
    pub grant_credits: GrantCredits,
    pub read_stream: ReadStream,
    pub tell_credits: TellCredits,
    pub interrupt_stream: InterruptStream,
    pub end_stream_violating: EndStreamViolating,
    pub count_stream_item: CountStreamItem,
}
