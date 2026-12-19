//! What a handler is told about the invocation it serves, and the one thing it tells back while it runs.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use tokio::sync::{Notify, watch};

use crate::codes::OutcomeCode;
use crate::responder::attributes::Attributes;
use crate::responder::handler_error::HandlerError;

/// The longest progress message, in characters.
const MAX_PROGRESS_MESSAGE_CHARACTERS: usize = 256;
const MAX_PERCENT: u8 = 100;

/// Everything the invocation told the runtime about the call, besides the request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CallDetails {
    pub(crate) attempt: AttemptRef,
    pub(crate) deadline: SystemTime,
    pub(crate) attempt_deadline: Option<SystemTime>,
    pub(crate) declared_errors: Vec<String>,
    pub(crate) request_type: String,
    pub(crate) response_type: String,
    pub(crate) idempotency_key: Option<String>,
    pub(crate) metadata: BTreeMap<String, String>,
    pub(crate) client: Identity,
    pub(crate) user: Option<Identity>,
    pub(crate) tenant: String,
    pub(crate) forwarded_token: Option<ForwardedToken>,
}

/// A client or an end user, as the node identified it.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    id: String,
    labels: BTreeMap<String, String>,
    attributes: Option<Attributes>,
}

impl Identity {
    pub(crate) fn new(
        id: String,
        labels: BTreeMap<String, String>,
        attributes: HashMap<String, wire::AttributeValue>,
    ) -> Self {
        Self {
            id,
            labels,
            attributes: (!attributes.is_empty()).then(|| Attributes::of(attributes)),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    pub fn attributes(&self) -> Option<&Attributes> {
        self.attributes.as_ref()
    }
}

/// The token of the end user a call is made for, which an op that forwards it passes on. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ForwardedToken(String);

impl ForwardedToken {
    pub(crate) fn new(token: String) -> Self {
        Self(token)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ForwardedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ForwardedToken(<redacted>)")
    }
}

/// Why an attempt is being stopped, which a handler that stops cooperates with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cancelled {
    /// The call was cancelled, or the node stopped the attempt for another reason it names.
    Requested {
        reason: String,
    },
    DeadlinePassed,
    /// The node no longer holds the attempt: its result was accepted or another attempt won, its lease
    /// expired, or the call is over.
    Gone,
    /// The responder is shutting down and waited as long as it was told to.
    DrainTimeout,
    /// The node ended the stream of the call, which no cancel it sent says: an idle timeout, an interruption
    /// or a limit the stream broke.
    StreamEnded {
        code: OutcomeCode,
        detail_code: String,
    },
    /// The Session that carried the stream was lost. A stream is never resumed, so the handler's channels are
    /// closed and its result is never sent.
    SessionLost,
}

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requested { reason } if reason.is_empty() => {
                f.write_str("the call was cancelled")
            }
            Self::Requested { reason } => write!(f, "the call was cancelled: {reason}"),
            Self::DeadlinePassed => f.write_str("the attempt's deadline passed"),
            Self::Gone => f.write_str("the attempt has ended on the node"),
            Self::DrainTimeout => f.write_str("the responder's drain timeout passed"),
            Self::StreamEnded { code, detail_code } if detail_code.is_empty() => {
                write!(f, "the node ended the stream: {}", code.as_str_name())
            }
            Self::StreamEnded { code, detail_code } => {
                write!(
                    f,
                    "the node ended the stream: {} ({detail_code})",
                    code.as_str_name()
                )
            }
            Self::SessionLost => f.write_str("the session that carried the stream was lost"),
        }
    }
}

impl std::error::Error for Cancelled {}

/// What a handler reported about how far it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Progress {
    pub(crate) percent: Option<u8>,
    pub(crate) message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ProgressError {
    #[error("a progress of {percent} percent is more than {MAX_PERCENT}")]
    PercentOver100 { percent: u8 },
    #[error(
        "a progress message of {characters} characters is longer than the {MAX_PROGRESS_MESSAGE_CHARACTERS} allowed"
    )]
    MessageTooLong { characters: usize },
}

/// The latest progress of one attempt that was not sent yet, and the wake that tells the session so.
#[derive(Debug)]
pub(crate) struct ProgressSlot {
    latest: Mutex<Option<Progress>>,
    wake: Arc<Notify>,
    refusal_logged: AtomicBool,
}

impl ProgressSlot {
    pub(crate) fn new(wake: Arc<Notify>) -> Self {
        Self {
            latest: Mutex::new(None),
            wake,
            refusal_logged: AtomicBool::new(false),
        }
    }

    fn log_first_refusal(&self, call: CallId, refused: &ProgressError) {
        if !self.refusal_logged.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "a progress report of the call {call} was dropped: {refused}; the reports of this \
                 invocation that are refused later are dropped without a log"
            );
        }
    }

    fn record(&self, progress: Progress) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(progress);
        self.wake.notify_one();
    }

    pub(crate) fn take(&self) -> Option<Progress> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

/// What a handler is told about the invocation it serves. The runtime builds one from each invocation; no
/// handler can build its own.
#[derive(Debug, Clone)]
pub struct Ctx {
    details: Arc<CallDetails>,
    stopped: watch::Receiver<Option<Cancelled>>,
    progress: Arc<ProgressSlot>,
}

impl Ctx {
    pub(crate) fn of(
        details: CallDetails,
        stopped: watch::Receiver<Option<Cancelled>>,
        progress: Arc<ProgressSlot>,
    ) -> Self {
        Self {
            details: Arc::new(details),
            stopped,
            progress,
        }
    }

    pub fn call_id(&self) -> CallId {
        self.details.attempt.call_id
    }

    pub fn attempt(&self) -> AttemptNumber {
        self.details.attempt.attempt
    }

    pub fn idempotency_key(&self) -> Option<&str> {
        self.details.idempotency_key.as_deref()
    }

    /// When the call ends whatever happens, or when the attempt does if that is sooner.
    pub fn deadline(&self) -> SystemTime {
        self.details.deadline
    }

    /// When this attempt ends if the op's attempt timeout is what ends it, whether or not the call's own
    /// deadline comes first; none where the op has no attempt timeout.
    pub fn attempt_deadline(&self) -> Option<SystemTime> {
        self.details.attempt_deadline
    }

    /// The fully-qualified protobuf names of the errors the op declares, in the order the contract lists them.
    pub fn declared_errors(&self) -> &[String] {
        &self.details.declared_errors
    }

    /// The fully-qualified protobuf name of the op's request message, as the node read it from the revision the
    /// call was admitted under; empty where the node could not read it.
    pub fn request_type(&self) -> &str {
        &self.details.request_type
    }

    /// The fully-qualified protobuf name of the op's response message, empty where the node could not read it.
    pub fn response_type(&self) -> &str {
        &self.details.response_type
    }

    pub fn client(&self) -> &Identity {
        &self.details.client
    }

    /// The end user the call is made for, if it is made for one.
    pub fn user(&self) -> Option<&Identity> {
        self.details.user.as_ref()
    }

    /// The tenant the call belongs to; empty when it belongs to none.
    pub fn tenant(&self) -> &str {
        &self.details.tenant
    }

    pub fn metadata(&self) -> &BTreeMap<String, String> {
        &self.details.metadata
    }

    pub fn forwarded_token(&self) -> Option<&ForwardedToken> {
        self.details.forwarded_token.as_ref()
    }

    pub fn is_cancelled(&self) -> bool {
        self.stopped.borrow().is_some()
    }

    /// Why the attempt is being stopped, once it is.
    pub fn cancellation(&self) -> Option<Cancelled> {
        self.stopped.borrow().clone()
    }

    /// The error a handler returns to report that it stopped because the call was cancelled, whatever the
    /// op declares. It is sent as it is, also when nothing cancelled the attempt: the node decides what a
    /// cancellation nobody asked for ends the call with.
    #[must_use]
    pub fn cancelled_error<E>(&self) -> HandlerError<E> {
        HandlerError::cancelled()
    }

    /// Waits until the attempt is stopped, whether by a cancel, by its deadline, because the node no longer
    /// holds it or because the responder is shutting down. An attempt the runtime has forgotten is one the
    /// node no longer holds.
    pub async fn cancelled(&self) -> Cancelled {
        let mut stopped = self.stopped.clone();
        let waited = stopped
            .wait_for(Option::is_some)
            .await
            .map(|stop| stop.clone());
        match waited {
            Ok(Some(why)) => why,
            Ok(None) | Err(_) => Cancelled::Gone,
        }
    }

    /// Tells the node how far the handler is. The report is sent at once, and at most once a second per
    /// attempt: reports in between are replaced by the latest. A report the node would refuse, a percentage
    /// over 100 or a message longer than 256 characters, is dropped, and the first of an invocation is
    /// logged; the handler has nothing to do about it, so no type of the sdk names the refusal:
    ///
    /// ```compile_fail,E0432
    /// use ostrel_sdk::ProgressError;
    /// ```
    pub fn progress(&self, percent: Option<u8>, message: &str) {
        if let Err(refused) = self.try_progress(percent, message) {
            self.progress.log_first_refusal(self.call_id(), &refused);
        }
    }

    fn try_progress(&self, percent: Option<u8>, message: &str) -> Result<(), ProgressError> {
        if let Some(percent) = percent.filter(|percent| *percent > MAX_PERCENT) {
            return Err(ProgressError::PercentOver100 { percent });
        }
        let characters = message.chars().count();
        if characters > MAX_PROGRESS_MESSAGE_CHARACTERS {
            return Err(ProgressError::MessageTooLong { characters });
        }
        self.progress.record(Progress {
            percent,
            message: message.to_owned(),
        });
        Ok(())
    }
}

#[cfg(test)]
#[path = "ctx_test.rs"]
mod ctx_test;
