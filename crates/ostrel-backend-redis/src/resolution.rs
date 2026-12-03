use ostrel_backend::types::{Next, Resolve, ResolveReason, ResolveTarget, Transition};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::CallId;
use redis::Value;

use crate::error::RedisBackendError;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// The one resolution the Redis Backend implements yet: the deadline of a call none of whose attempts was
/// claimed, which completes it `DEADLINE_EXCEEDED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeadlineOfCall(CallId);

fn not_implemented() -> BackendError {
    RedisBackendError::NotImplemented { method: "resolve" }.into()
}

impl DeadlineOfCall {
    pub(crate) fn new(resolve: &Resolve) -> Result<Self> {
        match (&resolve.reason, &resolve.target, &resolve.next) {
            (ResolveReason::Deadline, ResolveTarget::Call(call_id), Next::Final) => {
                Ok(Self(*call_id))
            }
            _ => Err(not_implemented()),
        }
    }

    pub(crate) fn args(self) -> ScriptArgs {
        ScriptArgs::new().text(self.0)
    }

    /// Stale while Backend time is before the deadline and for an unknown or completed call. A call with a
    /// claimed attempt is stopped rather than completed, which is not implemented yet.
    #[expect(
        clippy::unused_self,
        reason = "a resolution's reply is read only through the resolution that sent it, never as another script's"
    )]
    pub(crate) fn transition(self, reply: Value) -> Result<Transition, BackendError> {
        let mut reply = Fields::new(ScriptName::Resolve, reply)?;
        let tag = reply.text()?;
        let transition = match tag.as_str() {
            "applied" => Transition::Applied,
            "stale" => Transition::Stale,
            "attempt_running" => return Err(not_implemented()),
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(transition)
    }
}

#[cfg(test)]
#[path = "resolution_test.rs"]
mod resolution_test;
