use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::NodeId;

/// Who closed ops to admission: one deletion of their contract. Only the owner of a closure reopens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureOwner(String);

impl ClosureOwner {
    pub fn of_deletion(deletion: &NodeId) -> Self {
        Self(deletion.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What closing ops to admission found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpsClosing {
    /// Every op is closed to admission for the closer, until its lease passes.
    Closed,
    /// Another owner's closure of one of the ops is within its lease: nothing was changed.
    Occupied,
}

/// What one page of the look for a call of an op that is not terminal found on a shard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveCallLook {
    /// A call of the op that is not terminal and has not expired.
    Found,
    /// No call of the op that is in flight, past the page asked for or anywhere.
    Clear,
    /// Every call of the page had ended or was gone, and more follow: the look goes on after the call named.
    More {
        after: ostrel_gateway_proto::identifiers::CallId,
    },
}

/// Why a shard did not admit a call of an op that a deletion has closed: the call was not written. It is the source of
/// a [`crate::BackendError::NotExecuted`], so that a node answers the caller as unavailable and a router tells a
/// closure that lapsed from one that holds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpClosureRefusal {
    #[error("the contract of op {op} is being deleted: the call was not admitted")]
    Closed { op: OpId },
    #[error(
        "a deletion of the contract of op {op} closed it and did not reopen it in its lease: the call was not admitted"
    )]
    Lapsed { op: OpId },
    #[error("the contract of op {op} was deleted: the call was not admitted")]
    Deleted { op: OpId },
}

impl OpClosureRefusal {
    /// The refusal a failed admission names, if it names one.
    pub fn of(error: &crate::BackendError) -> Option<&Self> {
        match error {
            crate::BackendError::NotExecuted { source } => source.downcast_ref::<Self>(),
            crate::BackendError::Ambiguous { .. }
            | crate::BackendError::Conflict { .. }
            | crate::BackendError::Invalid { .. }
            | crate::BackendError::Internal { .. } => None,
        }
    }

    pub fn into_error(self) -> crate::BackendError {
        crate::BackendError::NotExecuted {
            source: Box::new(self),
        }
    }
}
