use std::num::NonZeroU32;

use ostrel_backend::types::{Channel, SweepKind};
use ostrel_backend::{BackendError, Result};
use redis::Value;

use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::keys::Keys;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// Why the Redis Backend refuses a sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SweepError {
    #[error("a sweep needs a batch of at least one")]
    NoBatch,
    #[error("sweeping needs {feature}, which the Redis backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
}

impl From<SweepError> for BackendError {
    fn from(error: SweepError) -> Self {
        match error {
            SweepError::NoBatch => Self::Invalid {
                detail: error.to_string(),
            },
            SweepError::Unsupported { feature } => {
                RedisBackendError::Unsupported { feature }.into()
            }
        }
    }
}

/// A sweep of up to a batch of expired records of one kind, by the script that deletes that kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sweeping {
    script: ScriptName,
    args: ScriptArgs,
}

impl Sweeping {
    /// None for a kind the Redis Backend never stores, as it refuses the calls that would create it: stream
    /// channels. It does not store DEKs or audit events yet either. Revision retention is a
    /// registry setting `sweep` is not given, so sweeping revisions is unsupported.
    pub(crate) fn new(
        kind: SweepKind,
        batch: u32,
        keys: &Keys,
    ) -> Result<Option<Self>, SweepError> {
        let batch = NonZeroU32::new(batch).ok_or(SweepError::NoBatch)?;
        let args = ScriptArgs::new().text(batch);
        let sweeping = |script, args| Ok(Some(Self { script, args }));
        match kind {
            SweepKind::Calls => sweeping(ScriptName::SweepCalls, args),
            SweepKind::Results => sweeping(ScriptName::SweepResults, args),
            SweepKind::Nodes => sweeping(ScriptName::SweepNodes, args),
            SweepKind::Registrations => sweeping(
                ScriptName::SweepRegistrations,
                args.text(keys.channel(&Channel::Membership)),
            ),
            SweepKind::Revisions => Err(SweepError::Unsupported {
                feature: UnsupportedFeature::RevisionRetention,
            }),
            SweepKind::Dedup => sweeping(ScriptName::SweepDedup, args),
            SweepKind::Quotas => sweeping(ScriptName::SweepQuotas, args),
            SweepKind::Streams | SweepKind::Deks | SweepKind::Audit => Ok(None),
        }
    }

    pub(crate) fn script(&self) -> ScriptName {
        self.script
    }

    pub(crate) fn args(&self) -> &ScriptArgs {
        &self.args
    }

    /// How many records the sweep deleted.
    pub(crate) fn swept(&self, reply: Value) -> Result<u64> {
        let mut reply = Fields::new(self.script, reply)?;
        let tag = reply.text()?;
        if tag != "swept" {
            return Err(reply.unknown_tag(&tag));
        }
        let swept = reply.number()?;
        reply.finish()?;
        Ok(swept)
    }
}

#[cfg(test)]
#[path = "sweeping_test.rs"]
mod sweeping_test;
