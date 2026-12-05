use ostrel_backend::types::{DispatchSpec, QueueGroup, SessionId, Target, Transition};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName, Ts};
use redis::Value;

use crate::moved::moved;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::is_within_time_range;

/// Why a dispatch cannot apply to a unicast call, whatever the call's state.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DispatchError {
    #[error("call {call_id} is unicast: it has no Broadcast target")]
    BroadcastTarget { call_id: CallId },
    #[error("call {call_id} is unicast: it has no branch {branch}")]
    BroadcastBranch { call_id: CallId, branch: Branch },
    #[error("call {call_id} is unicast: it takes no Collect Policy")]
    Collect { call_id: CallId },
    #[error(
        "the queue expiry {queue_expires_at} of call {call_id} is beyond the backend time range"
    )]
    QueueExpiryBeyondRange {
        call_id: CallId,
        queue_expires_at: Ts,
    },
}

impl From<DispatchError> for BackendError {
    fn from(error: DispatchError) -> Self {
        match error {
            DispatchError::BroadcastTarget { .. }
            | DispatchError::BroadcastBranch { .. }
            | DispatchError::Collect { .. }
            | DispatchError::QueueExpiryBeyondRange { .. } => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// The dispatch of a unicast call's attempt into one group's queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dispatching {
    call_id: CallId,
    group: QueueGroup,
    /// The groups that may claim from the unassigned queue, as JSON; empty when any may.
    allowed_groups: String,
    attempt: AttemptNumber,
    queue_expires_at: Ts,
    /// The Session of the previous attempt, which may not claim the invocation for a second.
    avoid_session: Option<SessionId>,
}

impl Dispatching {
    /// Checked before the call is looked up: a target a unicast call cannot take is rejected whatever its state.
    pub(crate) fn new(call_id: CallId, spec: &DispatchSpec) -> Result<Self, DispatchError> {
        if spec.collect.is_some() {
            return Err(DispatchError::Collect { call_id });
        }
        let (group, allowed_groups) = match &spec.target {
            Target::Group {
                branch: Branch::Unicast,
                group,
            } => (QueueGroup::Group(group.clone()), String::new()),
            Target::Group { branch, .. } => {
                return Err(DispatchError::BroadcastBranch {
                    call_id,
                    branch: branch.clone(),
                });
            }
            Target::Broadcast { .. } => return Err(DispatchError::BroadcastTarget { call_id }),
            Target::Unassigned { allowed_groups } => (
                QueueGroup::Unassigned,
                allowed_groups
                    .as_deref()
                    .map_or_else(String::new, encode_groups),
            ),
        };
        if !is_within_time_range(spec.queue_expires_at) {
            return Err(DispatchError::QueueExpiryBeyondRange {
                call_id,
                queue_expires_at: spec.queue_expires_at,
            });
        }
        Ok(Self {
            call_id,
            group,
            allowed_groups,
            attempt: spec.attempt,
            queue_expires_at: spec.queue_expires_at,
            avoid_session: spec.avoid_session.clone(),
        })
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new()
            .text(self.call_id)
            .text(Branch::Unicast)
            .text(&self.group)
            .text(self.attempt)
            .text(self.queue_expires_at)
            .text(
                self.avoid_session
                    .as_ref()
                    .map_or(String::new(), ToString::to_string),
            )
            .text(&self.allowed_groups)
    }

    pub(crate) fn transition(&self, reply: Value) -> Result<Transition> {
        let mut reply = Fields::new(ScriptName::Dispatch, reply)?;
        let tag = reply.text()?;
        let transition = match tag.as_str() {
            "applied" => Transition::Applied(moved(&mut reply, self.call_id)?),
            "stale" => Transition::Stale,
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(transition)
    }
}

/// The groups as the JSON list the script reads, which is never empty text, so that a list of no group stays a list.
fn encode_groups(groups: &[GroupName]) -> String {
    serde_json::Value::from(groups.iter().map(ToString::to_string).collect::<Vec<_>>()).to_string()
}

#[cfg(test)]
#[path = "dispatch_test.rs"]
mod dispatch_test;
