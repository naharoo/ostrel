//! A call as the dispatch needs it, whichever way the dispatch was reached.

use ostrel_backend::types::{
    BranchRecord, CallRecord, CallState, CollectRule, GroupLimits, GroupLimitsError,
    InstancePreference, SessionId, pinned_group,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, Branch, CallId, GroupName, GroupNameError, OpId, OpIdError,
};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::collect::Policy;
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;
use ostrel_values::Ts;
use std::num::NonZeroU32;
use std::time::Duration;

use super::group_selection::{GroupSelection, GroupSelectionError, preference_of};
use super::op_of;
use crate::admission::AdmittedCall;
use crate::call_log::{CallLogContext, LogTrace};

/// What a dispatch is of: a unicast call, a Broadcast that has no branch yet, or one branch of a Broadcast that
/// backed off for a retry, which goes to its own group alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchPlan {
    Unicast,
    Branch(GroupName),
    Broadcast(CollectRule),
}

impl DispatchPlan {
    /// The plan of a call dispatched for the first time, as its policy snapshot describes it.
    pub fn of_snapshot(
        call_id: CallId,
        snapshot: &PolicySnapshot,
    ) -> Result<Self, NotDispatchable> {
        match Dispatch::try_from(snapshot.dispatch) {
            Ok(Dispatch::Unicast) => Ok(Self::Unicast),
            Ok(Dispatch::Broadcast) => collect_rule(snapshot)
                .map(Self::Broadcast)
                .ok_or(NotDispatchable::NoCollectRule { call_id }),
            Ok(Dispatch::Unspecified) | Err(_) => Err(NotDispatchable::UnknownDispatch {
                call_id,
                value: snapshot.dispatch,
            }),
        }
    }
}

fn collect_rule(snapshot: &PolicySnapshot) -> Option<CollectRule> {
    let collect = snapshot.collect.as_ref()?;
    match Policy::try_from(collect.policy).ok()? {
        Policy::All => Some(CollectRule::All),
        Policy::FirstOk => Some(CollectRule::FirstOk),
        Policy::Quorum => NonZeroU32::new(collect.quorum).map(CollectRule::Quorum),
        Policy::Unspecified => None,
    }
}

/// A call whose attempt can be dispatched now. Its first attempt may wait for a responder until
/// `wait_until`; a retry never waits, the wait being over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchableCall {
    plan: DispatchPlan,
    call_id: CallId,
    op: OpId,
    selection: GroupSelection,
    prefer: Option<InstancePreference>,
    group_limits: GroupLimits,
    attempt: AttemptNumber,
    wait_until: Ts,
    deadline: Ts,
    waits: bool,
    already_waiting: bool,
    avoid_session: Option<SessionId>,
    retries_allowed: bool,
    log_trace: Option<LogTrace>,
}

/// Why a call's attempt cannot be dispatched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotDispatchable {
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
    #[error(
        "the policy snapshot of call {call_id} has group limits that cannot be enforced: {error}"
    )]
    GroupLimits {
        call_id: CallId,
        error: GroupLimitsError,
    },
    #[error("the record of call {call_id} has no unicast branch")]
    NoUnicastBranch { call_id: CallId },
    #[error("the record of call {call_id} has no branch {branch:?}")]
    NoSuchBranch { call_id: CallId, branch: Branch },
    #[error("the policy snapshot of call {call_id} has no usable collect rule")]
    NoCollectRule { call_id: CallId },
}

/// The instance preference a call dispatched under `plan` takes from its policy snapshot: a unicast call's, and none
/// for a Broadcast or a branch of one, which the Backend refuses a preference for.
pub(crate) fn preference_for(
    plan: &DispatchPlan,
    snapshot: &PolicySnapshot,
) -> Option<InstancePreference> {
    match plan {
        DispatchPlan::Unicast => snapshot.group_selection.as_ref().and_then(preference_of),
        DispatchPlan::Branch(_) | DispatchPlan::Broadcast(_) => None,
    }
}

impl DispatchableCall {
    /// The call the node has just admitted, dispatched by that node. With no wait for a responder, the wait
    /// ends at the admission.
    pub fn admitted(call: &AdmittedCall) -> Result<Self, NotDispatchable> {
        let wait_until = wait_end(
            call.deadline,
            call.effective_timeout,
            call.effective_wait_for_responder,
        );
        Ok(Self {
            plan: call.plan.clone(),
            call_id: call.call_id,
            op: call.op.clone(),
            selection: call.selection.clone(),
            prefer: call.prefer.clone(),
            group_limits: call.group_limits.clone(),
            attempt: AttemptNumber::FIRST,
            wait_until,
            deadline: call.deadline,
            waits: !call.effective_wait_for_responder.is_zero(),
            already_waiting: false,
            avoid_session: None,
            retries_allowed: call.effective_max_attempts > 1,
            log_trace: call.log_trace,
        })
    }

    /// The call as its record keeps it, dispatched by the reaper of a due `Dispatch` or `Wait` entry on any node,
    /// which knows the call only through the record: a unicast call, or a Broadcast with no branch yet.
    pub(crate) fn of_record(call_id: CallId, record: &CallRecord) -> Result<Self, NotDispatchable> {
        Self::of_record_branch(call_id, record, None)
    }

    /// The branch of the call a due `RetryDue` entry names, which goes to its own group alone.
    pub(crate) fn of_branch(
        call_id: CallId,
        record: &CallRecord,
        branch: &Branch,
    ) -> Result<Self, NotDispatchable> {
        Self::of_record_branch(call_id, record, Some(branch))
    }

    fn of_record_branch(
        call_id: CallId,
        record: &CallRecord,
        wanted: Option<&Branch>,
    ) -> Result<Self, NotDispatchable> {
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
        let plan = plan_of(call_id, snapshot, wanted)?;
        let pinned =
            pinned_group(&record.init).map_err(|error| NotDispatchable::PinnedGroupNotAGroup {
                call_id,
                named: record.init.pinned_group.clone(),
                error,
            })?;
        let selection = match &plan {
            DispatchPlan::Branch(group) => GroupSelection::Targeted(group.clone()),
            DispatchPlan::Unicast | DispatchPlan::Broadcast(_) => GroupSelection::of_record(
                snapshot
                    .group_selection
                    .as_ref()
                    .ok_or(NotDispatchable::NoGroupSelection { call_id })?,
                pinned,
            )
            .map_err(|error| NotDispatchable::GroupSelection { call_id, error })?,
        };
        let prefer = preference_for(&plan, snapshot);
        let group_limits = GroupLimits::parse(snapshot.group_max_in_flight.as_ref())
            .map_err(|error| NotDispatchable::GroupLimits { call_id, error })?;
        let branch = branch_of(call_id, record, &plan)?;
        let attempt = branch.map_or(AttemptNumber::FIRST, |branch| branch.current_attempt);
        let avoid_session = branch.and_then(|branch| {
            snapshot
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
                })
        });
        let wait = Duration::from_millis(snapshot.wait_for_responder_ms);
        let retries_allowed = snapshot
            .retry
            .as_ref()
            .is_some_and(|retry| retry.max_attempts > 1);
        let first_attempt = attempt == AttemptNumber::FIRST;
        let already_waiting = record.state == CallState::Waiting;
        Ok(Self {
            plan,
            call_id,
            op,
            prefer,
            selection,
            group_limits,
            attempt,
            wait_until: if first_attempt {
                record
                    .wait_until
                    .filter(|_kept| already_waiting)
                    .unwrap_or_else(|| {
                        let timeout = Duration::from_millis(snapshot.timeout_ms);
                        wait_end(record.deadline, timeout, wait)
                    })
            } else {
                record.admitted_at
            },
            deadline: record.deadline,
            waits: first_attempt && !wait.is_zero(),
            already_waiting,
            avoid_session,
            retries_allowed,
            log_trace: LogTrace::of_record(record),
        })
    }

    pub fn plan(&self) -> &DispatchPlan {
        &self.plan
    }

    /// The branch the attempt belongs to: the one of a unicast call, or the group of the branch being dispatched.
    pub fn branch(&self) -> Branch {
        match &self.plan {
            DispatchPlan::Branch(group) => Branch::Group(group.clone()),
            DispatchPlan::Unicast | DispatchPlan::Broadcast(_) => Branch::Unicast,
        }
    }

    pub fn call_id(&self) -> CallId {
        self.call_id
    }

    /// The trace the call is in, where it is in one.
    pub(crate) fn log_trace(&self) -> Option<LogTrace> {
        self.log_trace
    }

    /// The context the lines about this call carry.
    pub(crate) fn log_context(&self) -> CallLogContext {
        let context = CallLogContext::of(self.call_id).op(&self.op);
        match &self.log_trace {
            Some(trace) => context.in_call_trace(trace),
            None => context,
        }
    }

    pub fn op(&self) -> &OpId {
        &self.op
    }

    pub fn selection(&self) -> &GroupSelection {
        &self.selection
    }

    /// The instance labels the call prefers its claimer to carry, for a unicast call that names some.
    pub fn prefer(&self) -> Option<&InstancePreference> {
        self.prefer.as_ref()
    }

    /// How many attempts of the call's op each group may run at once, which selection weighs.
    pub fn group_limits(&self) -> &GroupLimits {
        &self.group_limits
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

    /// Whether the call's record is `WAITING`, so that only the end of its wait, which the Backend checks against
    /// its own time, ends it.
    pub fn is_waiting(&self) -> bool {
        self.already_waiting
    }

    /// The instant from which only the deadline handling decides what becomes of the call.
    pub fn deadline(&self) -> Ts {
        self.deadline
    }

    /// When the call stops waiting for a live registration, which its queue expiry never falls before.
    pub fn wait_until(&self) -> Ts {
        self.wait_until
    }
}

fn plan_of(
    call_id: CallId,
    snapshot: &PolicySnapshot,
    wanted: Option<&Branch>,
) -> Result<DispatchPlan, NotDispatchable> {
    let no_such = |branch: &Branch| NotDispatchable::NoSuchBranch {
        call_id,
        branch: branch.clone(),
    };
    match (DispatchPlan::of_snapshot(call_id, snapshot)?, wanted) {
        (DispatchPlan::Broadcast(_), Some(Branch::Group(group))) => {
            Ok(DispatchPlan::Branch(group.clone()))
        }
        (DispatchPlan::Unicast, Some(named @ Branch::Group(_))) => Err(no_such(named)),
        (plan, _) => Ok(plan),
    }
}

/// The branch of the record the plan dispatches an attempt of. A Broadcast that is not dispatched yet is the one
/// Unicast branch whose attempt a retry dispatches; one that is has none, its branches being its groups'.
fn branch_of<'r>(
    call_id: CallId,
    record: &'r CallRecord,
    plan: &DispatchPlan,
) -> Result<Option<&'r BranchRecord>, NotDispatchable> {
    let find = |wanted: &Branch| {
        record
            .branches
            .iter()
            .find(|branch| branch.branch == *wanted)
    };
    match plan {
        DispatchPlan::Unicast => find(&Branch::Unicast)
            .map(Some)
            .ok_or(NotDispatchable::NoUnicastBranch { call_id }),
        DispatchPlan::Branch(group) => {
            let named = Branch::Group(group.clone());
            find(&named).map(Some).ok_or(NotDispatchable::NoSuchBranch {
                call_id,
                branch: named,
            })
        }
        DispatchPlan::Broadcast(_) => Ok(find(&Branch::Unicast)),
    }
}

/// The earlier of the end of the wait and the deadline, both counted from the instant the deadline is counted
/// from: the call's timeout before the deadline.
fn wait_end(deadline: Ts, timeout: Duration, wait: Duration) -> Ts {
    let wait_left_of_timeout = timeout.saturating_sub(wait);
    let end = i64::try_from(wait_left_of_timeout.as_micros())
        .ok()
        .and_then(|micros| deadline.unix_micros().checked_sub(micros))
        .and_then(|micros| Ts::try_from(micros).ok());
    end.unwrap_or(deadline)
}

#[cfg(test)]
#[path = "dispatchable_call_test.rs"]
mod dispatchable_call_test;
