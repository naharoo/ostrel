//! A call Ostrel accepted: waiting for how it ends, re-attaching while its deadline leaves room, cancelling
//! it and stopping to wait.

use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::SystemTime;

use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{AttachHeader, CancelRequest, cancel_request};
use tokio::time::{Duration, sleep, timeout};

use crate::call::CancelReason;
use crate::conversation::Ended;
use crate::conversation::{AcceptedCall, Conversation, ProgressReport, Read};
use crate::gateway::{Gateway, RpcFailed, is_transient, remaining};
use crate::outcome::{Completion, Failure, Interruption, ProtocolViolation, StreamBroken};
use crate::snapshot::CallSnapshot;

/// One stream of a call, and whether Ostrel has already accepted the call on it. An `Invoke` stream is
/// accepted by the time a handle holds it; an `Attach` stream carries its own `Accepted` first.
struct Attachment {
    stream: Conversation,
    accepted: bool,
}

/// A call Ostrel accepted. Waiting on it re-attaches through whatever breaks, transparently, for as long as
/// the call's own deadline leaves room.
pub struct CallHandle {
    gateway: Arc<Gateway>,
    call: AcceptedCall,
    attachment: Attachment,
}

impl fmt::Debug for CallHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallHandle")
            .field("call", &self.call)
            .finish_non_exhaustive()
    }
}

impl CallHandle {
    pub(crate) fn accepted(
        gateway: Arc<Gateway>,
        call: AcceptedCall,
        stream: Conversation,
    ) -> Self {
        Self {
            gateway,
            call,
            attachment: Attachment {
                stream,
                accepted: true,
            },
        }
    }

    /// The call a re-attach names and a cancel selects.
    pub fn call_id(&self) -> CallId {
        self.call.call_id()
    }

    /// When the call ends whatever happens, which bounds every re-attach of it.
    pub fn deadline(&self) -> SystemTime {
        self.call.deadline()
    }

    /// Whether the call joined one an earlier caller had already made.
    pub fn attached(&self) -> bool {
        self.call.attached()
    }

    /// Whether the contract marks the op deprecated.
    pub fn is_deprecated(&self) -> bool {
        self.call.is_deprecated()
    }

    /// How the call ended. A stream that breaks is re-attached to by call id with what is left of the
    /// original deadline, in a window that widens with every failure, until the call answers or its deadline
    /// passes.
    pub async fn result(self) -> Completion {
        self.result_reporting(|_report| {}).await
    }

    /// [`CallHandle::result`], handing `observe` every report the call's responder makes while it is waited
    /// on, in order and never after the result. A report a re-attached stream repeats, because the node sends
    /// the latest one to every new stream, is handed over once.
    pub async fn result_reporting(self, mut observe: impl FnMut(ProgressReport)) -> Completion {
        let Self {
            gateway,
            call,
            attachment,
        } = self;
        let mut open = Some(attachment);
        let mut failures = 0_u32;
        let mut last_reported = None;
        loop {
            if let Some(attachment) = open.as_mut() {
                let mut deliver = |report: ProgressReport| {
                    if last_reported.as_ref() != Some(&report) {
                        last_reported = Some(report.clone());
                        observe(report);
                    }
                };
                match follow(attachment, call.call_id(), &mut deliver).await {
                    Ok(completion) => return completion,
                    Err(Ended::Violated(violation)) => {
                        return failed(Interruption::Protocol(violation));
                    }
                    Err(Ended::Broken(broken)) => {
                        tracing::debug!(
                            call_id = %call.call_id(),
                            "re-attaching to a call whose stream broke: {broken}"
                        );
                        open = None;
                    }
                }
            }
            failures = failures.saturating_add(1);
            match re_attach(&gateway, &call, failures).await {
                Ok(attachment) => open = Some(attachment),
                Err(Retry::Again) => {}
                Err(Retry::Never(interruption)) => return failed(interruption),
            }
        }
    }

    /// Asks Ostrel to stop the call, for every party waiting on it, and answers where it stands afterwards.
    /// The request is its own rpc, so a cancel reaches the gateway even while the call's stream is broken.
    pub async fn cancel(&self, reason: CancelReason) -> Result<CallSnapshot, RpcFailed> {
        self.gateway
            .cancel(CancelRequest {
                selector: Some(cancel_request::Selector::CallId(
                    self.call.call_id().to_string(),
                )),
                reason: reason.as_str().to_owned(),
                on_behalf_of: String::new(),
            })
            .await
    }

    /// Stops waiting for the call without affecting it: it keeps running, and another attachment can wait
    /// for it.
    pub async fn detach(self) {
        self.attachment.stream.detach().await;
    }
}

/// Opens a new stream on the call after `failures` of them have broken, having waited the window the backoff
/// drew. Nothing is ever submitted again: a re-attach names the call Ostrel accepted.
async fn re_attach(
    gateway: &Gateway,
    call: &AcceptedCall,
    failures: u32,
) -> Result<Attachment, Retry> {
    let left = left_of(gateway, call)?;
    let drawn = NonZeroU32::new(failures)
        .map_or(Duration::ZERO, |failures| gateway.backoff().after(failures))
        .min(left);
    sleep(drawn).await;
    let left = left_of(gateway, call)?;
    let header = AttachHeader {
        call_id: call.call_id().to_string(),
        timeout: prost_types::Duration::try_from(left).ok(),
        trace: None,
        on_behalf_of: String::new(),
    };
    match timeout(left, gateway.attach(header)).await {
        Err(_elapsed) => Err(Retry::Never(Interruption::DeadlinePassed)),
        Ok(Ok(stream)) => Ok(Attachment {
            stream,
            accepted: false,
        }),
        Ok(Err(failed)) => Err(retry_of(failed)),
    }
}

/// What is left of the call's deadline, in whole microseconds: the unit of every time on the wire, so a node
/// refuses a finer attach timeout as `INVALID_ARGUMENT`.
fn left_of(gateway: &Gateway, call: &AcceptedCall) -> Result<Duration, Retry> {
    remaining(call.deadline(), &gateway.now())
        .and_then(whole_microseconds)
        .ok_or(Retry::Never(Interruption::DeadlinePassed))
}

/// `left` without its sub-microsecond digits, or nothing if less than a microsecond is left.
pub(crate) fn whole_microseconds(left: Duration) -> Option<Duration> {
    u64::try_from(left.as_micros())
        .ok()
        .filter(|micros| *micros > 0)
        .map(Duration::from_micros)
}

/// Whether a re-attach that did not open a stream is worth another one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    Again,
    Never(Interruption),
}

/// Whether a re-attach the gateway did not answer is worth another one: only a status a later attempt may
/// pass is, and every other refusal reaches the caller as the interruption it is.
pub(crate) fn retry_of(failed: RpcFailed) -> Retry {
    match failed {
        RpcFailed::Refused { code, message } if is_transient(code) => {
            tracing::debug!("a re-attach the gateway refused {code:?} is tried again: {message}");
            Retry::Again
        }
        RpcFailed::Refused { code, message } => Retry::Never(Interruption::Reattach {
            cause: StreamBroken::Rpc { code, message },
        }),
        RpcFailed::NoToken(cause) => Retry::Never(Interruption::Unauthenticated { cause }),
        RpcFailed::Violated(violation) => Retry::Never(Interruption::Protocol(violation)),
    }
}

/// Reads one stream of the call to its end. An `Attach` stream carries an `Accepted` of its own first; a
/// second one on the same stream is the gateway accepting one call twice, and one of another call is a
/// result this caller must never read.
async fn follow(
    attachment: &mut Attachment,
    call: CallId,
    deliver: &mut impl FnMut(ProgressReport),
) -> Result<Completion, Ended> {
    loop {
        match attachment.stream.read().await? {
            Read::Progress(report) => deliver(report),
            Read::Accepted(_) if attachment.accepted => {
                return Err(Ended::Violated(ProtocolViolation::AcceptedTwice));
            }
            Read::Accepted(accepted) if accepted.call_id() != call => {
                return Err(Ended::Violated(ProtocolViolation::AttachedAnotherCall {
                    call_id: accepted.call_id().to_string(),
                }));
            }
            Read::Accepted(_first) => attachment.accepted = true,
            Read::Completed(completion) => return Ok(completion),
        }
    }
}

fn failed(interruption: Interruption) -> Completion {
    Completion::Failed(Failure::interrupted(interruption))
}

#[cfg(test)]
#[path = "handle_test.rs"]
mod handle_test;
