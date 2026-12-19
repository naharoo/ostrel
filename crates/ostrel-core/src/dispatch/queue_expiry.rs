//! The expiry of an invocation nobody claimed.

use std::time::Duration;

use ostrel_backend::types::{CallRecord, ClaimId, GroupInfo, GroupLimits, pinned_group};
use ostrel_backend::types::{
    ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{
    AttemptRef, Branch, CallId, GroupName, GroupNameError, OpIdError,
};
use ostrel_values::NodeId;

use super::group_selection::{GroupDraw, GroupSelection, GroupSelectionError};
use super::op_of;
use super::pre_claim::PreClaimOutcome;
use super::retry_timers::RetryTimers;
use crate::attempt_end::{allows_retries, next_after};
use crate::call_log::LogTrace;
use crate::node_clock::instant_after;
use crate::retry_decision::BackoffDraw;

/// What the expiry of an unclaimed invocation did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueExpiry {
    /// The attempt ended with the outcome of an invocation nobody claimed.
    Ended(PreClaimOutcome),
    /// The attempt ended with the outcome of an invocation nobody claimed, and its call waits for the retry its
    /// policy asks for.
    Retried(PreClaimOutcome),
    /// No registration of the group claimed the invocation, and another live group of the op was selected for it:
    /// it waits in that group's queue as the same attempt.
    Reselected { group: GroupName },
    /// The invocation has moved on, or Backend time has reached the call's deadline, which then decides the
    /// outcome alone. The entry is acknowledged and nothing else changed.
    Stale,
}

/// What a node needs to select a group again for an invocation nobody claimed: the draw of its group selection
/// and the claim grace the new queue expiry is a grace after.
#[derive(Clone, Copy)]
pub struct Reselection<'a> {
    draw: &'a GroupDraw<'a>,
    claim_grace: Duration,
    node: NodeId,
}

impl<'a> Reselection<'a> {
    pub const fn new(draw: &'a GroupDraw<'a>, claim_grace: Duration, node: NodeId) -> Self {
        Self {
            draw,
            claim_grace,
            node,
        }
    }
}

/// Why the expiry of an invocation could not be handled. The entry stays due in every case, so a reaper claims
/// it again; only a Backend failure is worth another run, while a record no node can read leaves the outcome to
/// the call's deadline.
#[derive(Debug, thiserror::Error)]
pub enum QueueExpiryError {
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
    #[error("the record of call {call_id} has a group selection no node can read: {error}")]
    Selection {
        call_id: CallId,
        error: GroupSelectionError,
    },
    #[error(transparent)]
    Backend(#[from] BackendError),
}

/// Ends the attempt of an invocation nobody claimed before its queue expiry, with the pre-claim outcome of the
/// groups it could have been claimed from: the group whose queue holds it, or, for the unassigned queue, the groups
/// the call allows. The Backend answers `Stale` once its clock has reached
/// the call's deadline, which keeps a redelivery whose queue expiry is the deadline from deciding the outcome
/// twice. `draw` decides the jitter of the backoff of a retry.
pub async fn expire_unclaimed(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
    reselection: &Reselection<'_>,
    timers: &RetryTimers,
) -> Result<QueueExpiry, QueueExpiryError> {
    let call_id = attempt.call_id;
    let Some(record) = backend.call(&call_id).await? else {
        return acknowledge(backend, entry, claim_id).await;
    };
    let op = op_of(&record).map_err(|error| QueueExpiryError::OpNotAnOpId {
        call_id,
        named: record.init.op_id.clone(),
        error,
    })?;
    let pinned =
        pinned_group(&record.init).map_err(|error| QueueExpiryError::PinnedGroupNotAGroup {
            call_id,
            named: record.init.pinned_group.clone(),
            error,
        })?;
    let members = backend.members(&op, &reselection.node).await?;
    let queued_in = record
        .branches
        .iter()
        .find(|branch| branch.branch == attempt.branch)
        .and_then(|branch| branch.queued_group.clone());
    if let Some(group) = reselected_group(
        &record,
        pinned.clone(),
        &members,
        attempt,
        queued_in.as_ref(),
        reselection,
    ) && let Some(reselected) = reselect(
        backend,
        entry,
        claim_id,
        attempt,
        group,
        reselection.claim_grace,
    )
    .await?
    {
        return Ok(reselected);
    }
    let claimable_from = match (queued_in, &attempt.branch) {
        (Some(group), _) => Some(vec![group]),
        (None, Branch::Group(group)) => Some(vec![group.clone()]),
        (None, Branch::Unicast) => unicast_selection(&record, pinned)
            .map_err(|error| QueueExpiryError::Selection { call_id, error })?
            .and_then(|selection| selection.claimable_from().map(<[GroupName]>::to_vec)),
    };
    let outcome = PreClaimOutcome::unclaimed(&members, claimable_from.as_deref());
    let next = if allows_retries(&record) {
        next_after(
            &record,
            &attempt.branch,
            attempt.attempt,
            &outcome.outcome(),
            backend.now().await?,
            draw,
        )
    } else {
        Next::Final
    };
    let retried = matches!(next, Next::RetryAt(_));
    let expired = Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: outcome.outcome(),
        },
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    };
    let transition = backend.resolve(expired.clone()).await?;
    timers.after_resolve(&expired, &transition, LogTrace::of_record(&record));
    match transition {
        Transition::Applied(_) if retried => Ok(QueueExpiry::Retried(outcome)),
        Transition::Applied(_) => Ok(QueueExpiry::Ended(outcome)),
        Transition::Stale => acknowledge(backend, entry, claim_id).await,
    }
}

/// The group an unclaimed invocation of a unicast call is selected into again: the call's selection over the op's
/// groups, leaving out the group whose queue holds the invocation and every group that already did not claim it,
/// and only a group that advertises credit, since waiting behind none is no better than ending the attempt. A call
/// pinned to its group, an invocation of the unassigned queue and the invocation of a Broadcast's branch are not
/// selected again.
fn reselected_group(
    record: &CallRecord,
    pinned: Option<GroupName>,
    members: &[GroupInfo],
    attempt: &AttemptRef,
    queued_in: Option<&GroupName>,
    reselection: &Reselection<'_>,
) -> Option<GroupName> {
    let left = queued_in.filter(|_| attempt.branch == Branch::Unicast)?;
    let selection = unicast_selection(record, pinned).ok().flatten()?;
    if matches!(selection, GroupSelection::Targeted(_)) {
        return None;
    }
    let limits =
        GroupLimits::parse(record.init.policy.as_ref()?.group_max_in_flight.as_ref()).ok()?;
    let passed_over = &record
        .branches
        .iter()
        .find(|branch| branch.branch == Branch::Unicast)?
        .passed_over;
    let others: Vec<GroupInfo> = members
        .iter()
        .filter(|info| info.group != *left && !passed_over.contains(&info.group))
        .cloned()
        .collect();
    selection
        .select(&others, &limits, reselection.draw)
        .filter(|selected| selected.advertised_credits > 0)
        .map(|selected| selected.group.clone())
}

/// Moves the invocation to `group` with a queue expiry a claim grace after Backend time. `None` when the new
/// expiry cannot be represented, which leaves the attempt to end as an unclaimed one does.
async fn reselect(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
    group: GroupName,
    claim_grace: Duration,
) -> Result<Option<QueueExpiry>, QueueExpiryError> {
    let Some(queue_expires_at) = instant_after(backend.now().await?, claim_grace) else {
        return Ok(None);
    };
    let moved = Resolve {
        reason: ResolveReason::QueueReselected {
            group: group.clone(),
            queue_expires_at,
        },
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    };
    match backend.resolve(moved).await? {
        Transition::Applied(_) => Ok(Some(QueueExpiry::Reselected { group })),
        Transition::Stale => acknowledge(backend, entry, claim_id).await.map(Some),
    }
}

fn unicast_selection(
    record: &CallRecord,
    pinned: Option<GroupName>,
) -> Result<Option<GroupSelection>, GroupSelectionError> {
    record
        .init
        .policy
        .as_ref()
        .and_then(|snapshot| snapshot.group_selection.as_ref())
        .map(|snapshot| GroupSelection::of_record(snapshot, pinned))
        .transpose()
}

async fn acknowledge(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
) -> Result<QueueExpiry, QueueExpiryError> {
    backend
        .ack_expired(ExpiryKind::Queue, claim_id, std::slice::from_ref(entry))
        .await?;
    Ok(QueueExpiry::Stale)
}

#[cfg(test)]
#[path = "queue_expiry_test.rs"]
mod queue_expiry_test;
