//! A call as the dispatch needs it, whichever way the dispatch was reached.

use ostrel_backend::types::{CallRecord, CallState, SessionId, UnsupportedFeature, pinned_group};
use ostrel_proto::identifiers::{
    AttemptNumber, Branch, CallId, GroupNameError, OpId, OpIdError, Ts,
};
use ostrel_proto::ostrel::Dispatch;
use std::time::Duration;

use super::group_selection::{GroupSelection, GroupSelectionError};
use super::op_of;
use crate::admission::AdmittedCall;
use crate::node_clock::instant_after;

/// A call whose attempt can be dispatched now: unicast. Its first attempt may wait for a responder until
/// `wait_until`; a retry never waits, the wait being over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchableCall {
    call_id: CallId,
    op: OpId,
    selection: GroupSelection,
    attempt: AttemptNumber,
    wait_until: Ts,
    waits: bool,
    avoid_session: Option<SessionId>,
    retries_allowed: bool,
}

/// Why a call's attempt cannot be dispatched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotDispatchable {
    #[error("call {call_id} needs {feature}, which the core loop does not support yet")]
    Unsupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
    #[error("the record of call {call_id} names op {named:?}, which is not an op id: {error}")]
    OpNotAnOpId {
        call_id: CallId,
        named: String,
        error: OpIdError,
    },
    #[error(
        "the record of call {call_id} names pinned group {named:?}, which is not a group name: {error}"
    )]
    PinnedGroupNotAGroup {
        call_id: CallId,
        named: String,
        error: GroupNameError,
    },
    #[error("the record of call {call_id} has no policy snapshot")]
    NoPolicySnapshot { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has no group selection")]
    NoGroupSelection { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has no known dispatch: {value}")]
    UnknownDispatch { call_id: CallId, value: i32 },
    #[error("call {call_id} has no group to go to: {error}")]
    GroupSelection {
        call_id: CallId,
        error: GroupSelectionError,
    },
    #[error("the record of call {call_id} has no unicast branch")]
    NoUnicastBranch { call_id: CallId },
}

impl DispatchableCall {
    /// The call the node has just admitted, dispatched by that node. With no wait for a responder, the wait
    /// ends at the admission.
    pub fn admitted(call: &AdmittedCall) -> Result<Self, NotDispatchable> {
        let wait_until = wait_end(
            call.admitted_at,
            call.effective_wait_for_responder,
            call.deadline,
        );
        Ok(Self {
            call_id: call.call_id,
            op: call.op.clone(),
            selection: call.selection.clone(),
            attempt: AttemptNumber::FIRST,
            wait_until,
            waits: !call.effective_wait_for_responder.is_zero(),
            avoid_session: None,
            retries_allowed: call.effective_max_attempts > 1,
        })
    }

    /// Whether the record still shows the call waiting for the attempt this dispatch is for: not yet claimed,
    /// not queued, and the one the call is to make next. A party that decided on an older read finds out here
    /// that another has moved the call on.
    pub(crate) fn is_still_to_be_dispatched(&self, record: &CallRecord) -> bool {
        matches!(
            record.state,
            CallState::Admitted | CallState::Waiting | CallState::Backoff
        ) && record.branches.iter().any(|branch| {
            branch.branch == Branch::Unicast && branch.current_attempt == self.attempt
        })
    }

    /// The call as its record keeps it, dispatched by the reaper of a due `Dispatch` entry on any node, which
    /// knows the call only through the record.
    pub(crate) fn of_record(call_id: CallId, record: &CallRecord) -> Result<Self, NotDispatchable> {
        let unsupported = |feature| NotDispatchable::Unsupported { call_id, feature };
        let op = op_of(record).map_err(|error| NotDispatchable::OpNotAnOpId {
            call_id,
            named: record.init.op_id.clone(),
            error,
        })?;
        let snapshot = record
            .init
            .policy
            .as_ref()
            .ok_or(NotDispatchable::NoPolicySnapshot { call_id })?;
        match Dispatch::try_from(snapshot.dispatch) {
            Ok(Dispatch::Unicast) => {}
            Ok(Dispatch::Broadcast) => return Err(unsupported(UnsupportedFeature::Broadcast)),
            Ok(Dispatch::Unspecified) | Err(_) => {
                return Err(NotDispatchable::UnknownDispatch {
                    call_id,
                    value: snapshot.dispatch,
                });
            }
        }
        let pinned =
            pinned_group(&record.init).map_err(|error| NotDispatchable::PinnedGroupNotAGroup {
                call_id,
                named: record.init.pinned_group.clone(),
                error,
            })?;
        let selection = GroupSelection::of_record(
            snapshot
                .group_selection
                .as_ref()
                .ok_or(NotDispatchable::NoGroupSelection { call_id })?,
            pinned,
        )
        .map_err(|error| NotDispatchable::GroupSelection { call_id, error })?;
        let branch = record
            .branches
            .iter()
            .find(|branch| branch.branch == Branch::Unicast)
            .ok_or(NotDispatchable::NoUnicastBranch { call_id })?;
        let avoid_session = snapshot
            .retry
            .as_ref()
            .filter(|retry| retry.prefer_different_responder)
            .and_then(|_retry| {
                branch
                    .attempts
                    .iter()
                    .filter(|made| made.attempt < branch.current_attempt)
                    .max_by_key(|made| made.attempt)
                    .map(|made| made.session_id.clone())
            });
        let wait = Duration::from_millis(snapshot.wait_for_responder_ms);
        let first_attempt = branch.current_attempt == AttemptNumber::FIRST;
        Ok(Self {
            call_id,
            op,
            selection,
            attempt: branch.current_attempt,
            wait_until: if first_attempt {
                wait_end(record.admitted_at, wait, record.deadline)
            } else {
                record.admitted_at
            },
            waits: first_attempt && !wait.is_zero(),
            avoid_session,
            retries_allowed: snapshot
                .retry
                .as_ref()
                .is_some_and(|retry| retry.max_attempts > 1),
        })
    }

    pub fn call_id(&self) -> CallId {
        self.call_id
    }

    pub fn op(&self) -> &OpId {
        &self.op
    }

    pub fn selection(&self) -> &GroupSelection {
        &self.selection
    }

    pub fn attempt(&self) -> AttemptNumber {
        self.attempt
    }

    /// Whether the call's policy allows a second attempt, so that ending an attempt may mean a retry.
    pub fn retries_allowed(&self) -> bool {
        self.retries_allowed
    }

    /// The Session whose attempt failed, which the retry's invocation is kept from while the policy prefers
    /// another responder.
    pub fn avoid_session(&self) -> Option<&SessionId> {
        self.avoid_session.as_ref()
    }

    /// Whether the attempt may wait for a live registration when no group is usable.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// When the call stops waiting for a live registration, which its queue expiry never falls before.
    pub fn wait_until(&self) -> Ts {
        self.wait_until
    }
}

/// The earlier of the end of the wait and the deadline.
fn wait_end(admitted_at: Ts, wait: Duration, deadline: Ts) -> Ts {
    instant_after(admitted_at, wait).map_or(deadline, |end| end.min(deadline))
}

#[cfg(test)]
#[path = "dispatchable_call_test.rs"]
mod dispatchable_call_test;
