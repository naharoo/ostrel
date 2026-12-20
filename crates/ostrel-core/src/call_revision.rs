//! The revision a call ran under, which is the one its result and its declared error are told in: the latest
//! revision may no longer have a field the call was made under.

use std::sync::Arc;

use ostrel_backend::types::RevisionNumber;
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::AppError;
use ostrel_registry::latest_revisions::{LatestRevisions, LoadedOp, LoadedRevision};
use prost_reflect::MethodDescriptor;

use crate::json_transcoding::{TranscodeError, protobuf_to_json};

/// Why no revision of a call can be read.
#[derive(Debug, thiserror::Error)]
pub enum RevisionUnread {
    #[error("the Backend holds no such call")]
    NoSuchCall,
    #[error("the record of the call cannot be read: {0}")]
    BadRecord(String),
    #[error("the Backend could not be read: {0}")]
    Backend(#[from] BackendError),
    /// The revision is not held, does not load, or declares no method for the op: never the latest in its place,
    /// as a result told by another revision would silently lose what the call was made under.
    #[error("revision {revision} of {op} cannot be read")]
    Unreadable { op: OpId, revision: u32 },
}

/// Why a result or a declared error cannot be told as JSON.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TellingRefused {
    #[error("the revision does not declare the error type {0}")]
    UnknownErrorType(String),
    #[error("the bytes are not the message: {0}")]
    Undecodable(TranscodeError),
}

/// The revisions a node reads for the calls it holds.
pub struct CallRevisions<'a> {
    backend: &'a dyn Backend,
    latest: &'a LatestRevisions,
}

impl<'a> CallRevisions<'a> {
    pub fn new(backend: &'a dyn Backend, latest: &'a LatestRevisions) -> Self {
        Self { backend, latest }
    }

    /// The revision the call's record says it was admitted under.
    pub async fn of_call(&self, call_id: CallId) -> Result<RevisionOfCall, RevisionUnread> {
        let record = self
            .backend
            .call(&call_id)
            .await?
            .ok_or(RevisionUnread::NoSuchCall)?;
        let op: OpId =
            record.init.op_id.parse().map_err(|_not_an_op| {
                RevisionUnread::BadRecord(format!("op {}", record.init.op_id))
            })?;
        self.of_op(&op, record.init.revision).await
    }

    /// `revision` of the contract that declares `op`.
    pub async fn of_op(&self, op: &OpId, revision: u32) -> Result<RevisionOfCall, RevisionUnread> {
        let unread = || RevisionUnread::Unreadable {
            op: op.clone(),
            revision,
        };
        let number = RevisionNumber::try_from(revision).map_err(|_zero| unread())?;
        let loaded = self
            .latest
            .admitted_revision(self.backend, op.package(), number)
            .await?
            .ok_or_else(unread)?;
        if method_of(&loaded, op).is_none() {
            return Err(unread());
        }
        Ok(RevisionOfCall {
            op: op.clone(),
            revision: loaded,
        })
    }
}

/// The method of the revision's descriptor pool that `op` names, which a revision declares for an op whatever the
/// op's validity: a policy that changed since the call ran may have made the op INVALID, and its response type
/// is still the method's.
fn method_of(revision: &LoadedRevision, op: &OpId) -> Option<MethodDescriptor> {
    revision
        .pool()
        .get_service_by_name(&format!("{}.{}", op.package(), op.service()))?
        .methods()
        .find(|method| method.name() == op.method())
}

/// An op of the revision its call ran under, which tells what the call produced.
#[derive(Debug, Clone)]
pub struct RevisionOfCall {
    op: OpId,
    revision: Arc<LoadedRevision>,
}

impl RevisionOfCall {
    /// Whether the op is deprecated in this revision.
    pub fn deprecated(&self) -> bool {
        self.revision
            .op(&self.op)
            .is_some_and(LoadedOp::is_deprecated)
    }

    /// The canonical JSON of the request message of the op.
    pub fn request_json(&self, payload: &[u8]) -> Result<Vec<u8>, TellingRefused> {
        let method = self.method()?;
        protobuf_to_json(&method.input(), payload).map_err(TellingRefused::Undecodable)
    }

    /// The canonical JSON of the response message of the op.
    pub fn result_json(&self, payload: &[u8]) -> Result<Vec<u8>, TellingRefused> {
        let method = self.method()?;
        protobuf_to_json(&method.output(), payload).map_err(TellingRefused::Undecodable)
    }

    fn method(&self) -> Result<MethodDescriptor, TellingRefused> {
        method_of(&self.revision, &self.op).ok_or_else(|| {
            TellingRefused::Undecodable(TranscodeError::Invalid(
                "the revision declares no method for the op".to_owned(),
            ))
        })
    }

    /// The canonical JSON of the message a declared error carries, by the type it names.
    pub fn declared_error_json(&self, error: &AppError) -> Result<Vec<u8>, TellingRefused> {
        let message = self
            .revision
            .pool()
            .get_message_by_name(&error.r#type)
            .ok_or_else(|| TellingRefused::UnknownErrorType(error.r#type.clone()))?;
        protobuf_to_json(&message, &error.payload).map_err(TellingRefused::Undecodable)
    }
}

type TellsResult = dyn Fn(&[u8]) -> Result<Vec<u8>, TellingRefused> + Send + Sync;
type TellsError = dyn Fn(&AppError) -> Result<Vec<u8>, TellingRefused> + Send + Sync;

/// What a listener holds of the revision a call ran under: whether the op is deprecated there, and how its
/// result and its declared error are told as JSON. A listener never holds the revision itself.
#[derive(Clone)]
pub struct CallTelling {
    deprecated: bool,
    result: Arc<TellsResult>,
    error: Arc<TellsError>,
}

impl CallTelling {
    pub fn new(
        deprecated: bool,
        result: impl Fn(&[u8]) -> Result<Vec<u8>, TellingRefused> + Send + Sync + 'static,
        error: impl Fn(&AppError) -> Result<Vec<u8>, TellingRefused> + Send + Sync + 'static,
    ) -> Self {
        Self {
            deprecated,
            result: Arc::new(result),
            error: Arc::new(error),
        }
    }

    pub fn deprecated(&self) -> bool {
        self.deprecated
    }

    /// The canonical JSON of the response message of the op.
    pub fn result_json(&self, payload: &[u8]) -> Result<Vec<u8>, TellingRefused> {
        (self.result)(payload)
    }

    /// The canonical JSON of the message a declared error carries.
    pub fn declared_error_json(&self, error: &AppError) -> Result<Vec<u8>, TellingRefused> {
        (self.error)(error)
    }
}

impl From<RevisionOfCall> for CallTelling {
    fn from(revision: RevisionOfCall) -> Self {
        let for_result = revision.clone();
        let for_error = revision.clone();
        Self::new(
            revision.deprecated(),
            move |payload| for_result.result_json(payload),
            move |error| for_error.declared_error_json(error),
        )
    }
}

#[cfg(test)]
#[path = "call_revision_test.rs"]
mod call_revision_test;
