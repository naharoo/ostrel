use crate::{BackendError, BoxError, ShardIndex};

/// The cause of a failure that a sharded Backend traces to one shard, for a reader that names what did not answer.
#[derive(Debug, thiserror::Error)]
#[error("shard {shard} did not answer")]
pub struct ShardUnanswered {
    shard: ShardIndex,
    #[source]
    source: BoxError,
}

impl ShardUnanswered {
    pub fn new(shard: ShardIndex, source: BoxError) -> Self {
        Self { shard, source }
    }

    pub fn shard(&self) -> ShardIndex {
        self.shard
    }

    /// The shard `error` is traced to, if it is a failure to answer that a sharded Backend traced.
    pub fn of(error: &BackendError) -> Option<ShardIndex> {
        match error {
            BackendError::NotExecuted { source } | BackendError::Ambiguous { source } => {
                source.downcast_ref::<Self>().map(Self::shard)
            }
            BackendError::Conflict { .. }
            | BackendError::Invalid { .. }
            | BackendError::Internal { .. } => None,
        }
    }
}

/// `error` with the shard it came from named when it is a failure to answer; any other failure unchanged.
pub(crate) fn traced_to(shard: ShardIndex, error: BackendError) -> BackendError {
    match error {
        BackendError::NotExecuted { source } => BackendError::NotExecuted {
            source: ShardUnanswered::new(shard, source).into(),
        },
        BackendError::Ambiguous { source } => BackendError::Ambiguous {
            source: ShardUnanswered::new(shard, source).into(),
        },
        other @ (BackendError::Conflict { .. }
        | BackendError::Invalid { .. }
        | BackendError::Internal { .. }) => other,
    }
}

#[cfg(test)]
#[path = "unanswered_test.rs"]
mod unanswered_test;
