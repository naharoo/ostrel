//! The span id of an attempt is the one the dispatch that created it carried: the invocation holds it, the claim
//! copies it into the attempt's record, and an attempt that ends in the queue is read with it.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_values::NodeId;

use super::broadcast::{broadcast_call, broadcast_to};
use super::retrying::{
    BACKOFF, SHORT_LEASE, branch_of, deadline_of, lost, number, of_attempt, queue_expired,
    timed_out,
};
use super::samples::{
    claim_request, dispatch_to, group, later, new_call, op, registration, session, span_id,
    unicast_attempt,
};
use super::scenarios::{GROUP, app_error, call_with_timers, record_of};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{
    BranchTarget, CallSelector, CallState, CancelRequest, CancelResult, ClaimRequest, CollectRule,
    DispatchSpec, Invocation, Next, Registration, ResolveReason, SpanId, Target, Transition,
};

const LONG_LEASE: Duration = Duration::from_secs(600);
const QUEUE_FOR: Duration = Duration::from_secs(30);

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

/// The id a test gives the attempt it names.
fn given(what: &str) -> SpanId {
    span_id(&format!("the dispatch of {what}"))
}

fn responder_in(name: &str, lease_ttl: Duration, op: &OpId) -> Registration {
    Registration {
        lease_ttl,
        sdk: None,
        ..registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(op),
        )
    }
}

fn unicast_to_group(attempt: u32, queue_expires_at: ostrel_values::Ts, id: SpanId) -> DispatchSpec {
    DispatchSpec {
        target: Target::Group {
            branch: Branch::Unicast,
            group: group(GROUP),
            span_id: id,
        },
        attempt: number(attempt),
        ..dispatch_to(&group(GROUP), queue_expires_at)
    }
}

fn branch_attempt(
    call_id: CallId,
    name: &str,
    attempt: u32,
) -> Result<AttemptRef, ConformanceError> {
    Ok(AttemptRef {
        call_id,
        branch: Branch::Group(group(name)),
        attempt: AttemptNumber::try_from(attempt).map_err(|_zero| ConformanceError::Setup {
            what: "an attempt number is positive",
        })?,
    })
}

async fn claim_next<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
) -> Result<Invocation, ConformanceError> {
    backend
        .claim_invocations(ClaimRequest {
            lease_ttl: SHORT_LEASE,
            ..claim_request(responder, claim_id, 1)
        })
        .await?
        .invocations
        .pop()
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the next attempt",
        })
}

/// What the attempt `attempt` of `branch` of the call is read with: from the call, then from its claim.
async fn read_ids<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &Branch,
    attempt: u32,
) -> Result<(Option<SpanId>, Option<SpanId>), ConformanceError> {
    let record = record_of(backend, call_id).await?;
    let branch = record
        .branches
        .iter()
        .find(|candidate| candidate.branch == *branch)
        .ok_or(ConformanceError::Setup {
            what: "the call has the branch",
        })?;
    let number = number(attempt);
    Ok((
        branch.span_id_of(number),
        branch
            .attempts
            .iter()
            .find(|record| record.attempt == number)
            .map(|record| record.span_id),
    ))
}

async fn assert_attempt<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &Branch,
    attempt: u32,
    expected: SpanId,
    claimed: Option<&Invocation>,
    what: &str,
) -> Result<(), ConformanceError> {
    let (dispatched, stored) = read_ids(backend, call_id, branch, attempt).await?;
    assert_eq!(
        dispatched,
        Some(expected),
        "{what}: the call reads the id of the dispatch"
    );
    if let Some(invocation) = claimed {
        assert_eq!(
            invocation.attempt_span_id, expected,
            "{what}: the invocation carries the id of the dispatch"
        );
        assert_eq!(
            stored,
            Some(expected),
            "{what}: the attempt's record holds the id of the dispatch"
        );
    }
    Ok(())
}

pub async fn f264_a_first_dispatch_gives_its_attempt_the_id_it_carried_into_a_group_queue_and_the_unassigned_queue<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;
    let in_group = new_call(&create(), conformance_start());
    let in_unassigned = new_call(&create(), conformance_start());
    backend.admit(in_group.clone()).await?;
    backend.admit(in_unassigned.clone()).await?;
    backend
        .dispatch(
            &in_group.call_id,
            unicast_to_group(1, in_group.deadline(), given("the group queue")),
        )
        .await?;
    backend
        .dispatch(
            &in_unassigned.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: given("the unassigned queue"),
                },
                ..dispatch_to(&group(GROUP), in_unassigned.deadline())
            },
        )
        .await?;

    for (call, id, what) in [
        (
            &in_group,
            given("the group queue"),
            "a queued attempt of a group",
        ),
        (
            &in_unassigned,
            given("the unassigned queue"),
            "a queued attempt of the unassigned queue",
        ),
    ] {
        assert_attempt(backend, &call.call_id, &Branch::Unicast, 1, id, None, what).await?;
    }
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 2))
        .await?;
    assert_eq!(claimed.invocations.len(), 2, "both invocations are claimed");
    for invocation in &claimed.invocations {
        let (call, id) = if invocation.attempt_ref.call_id == in_group.call_id {
            (&in_group, given("the group queue"))
        } else {
            (&in_unassigned, given("the unassigned queue"))
        };
        assert_attempt(
            backend,
            &call.call_id,
            &Branch::Unicast,
            1,
            id,
            Some(invocation),
            "a claimed attempt",
        )
        .await?;
    }
    Ok(())
}

pub async fn f265_a_retry_and_every_redelivery_of_a_unicast_call_give_their_attempts_the_id_their_own_dispatch_carried<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call_id,
            unicast_to_group(1, call.deadline(), given("attempt 1")),
        )
        .await?;
    let first = claim_next(backend, &responder, "claim-1").await?;

    fixture.clock().advance(SHORT_LEASE)?;
    let from_resolve = backend
        .resolve(lost(
            &unicast_attempt(call_id, 1),
            Next::Redeliver {
                queue_expires_at: call.deadline(),
                span_id: given("attempt 2"),
            },
        ))
        .await?;
    assert!(
        matches!(from_resolve, Transition::Applied(_)),
        "{from_resolve:?}"
    );
    let second = claim_next(backend, &responder, "claim-2").await?;

    backend
        .complete(
            &unicast_attempt(call_id, 2),
            app_error(true),
            Next::Redeliver {
                queue_expires_at: call.deadline(),
                span_id: given("attempt 3"),
            },
        )
        .await?;
    let third = claim_next(backend, &responder, "claim-3").await?;

    fixture.clock().advance(SHORT_LEASE)?;
    let retry_at = later(backend.now().await?, BACKOFF);
    let retried = backend
        .resolve(lost(&unicast_attempt(call_id, 3), Next::RetryAt(retry_at)))
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    fixture.clock().set(retry_at)?;
    let dispatched = backend
        .dispatch(
            &call_id,
            unicast_to_group(4, call.deadline(), given("attempt 4")),
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    let fourth = claim_next(backend, &responder, "claim-4").await?;

    for (number, claimed, what) in [
        (1, &first, "the first dispatch"),
        (2, &second, "a redelivery after a lost attempt"),
        (3, &third, "a redelivery after a completion"),
        (4, &fourth, "the dispatch of a retry"),
    ] {
        assert_attempt(
            backend,
            &call_id,
            &Branch::Unicast,
            number,
            given(&format!("attempt {number}")),
            Some(claimed),
            what,
        )
        .await?;
    }
    Ok(())
}

pub async fn f266_each_branch_of_a_broadcast_and_each_retry_or_redelivery_of_a_branch_has_the_id_its_own_dispatch_carried<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    let call_id = call.call_id;
    backend.admit(call.clone()).await?;
    let names = ["eu", "us", "ap"];
    let mut responders = Vec::new();
    for name in names {
        let responder = responder_in(name, LONG_LEASE, &call.op);
        backend.register(responder.clone()).await?;
        responders.push(responder);
    }
    backend
        .dispatch(
            &call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: names
                        .iter()
                        .map(|name| BranchTarget {
                            group: group(name),
                            span_id: given(&format!("the first attempt of {name}")),
                        })
                        .collect(),
                },
                ..broadcast_to(&names, Some(CollectRule::All), call.deadline())
            },
        )
        .await?;
    for name in names {
        assert_attempt(
            backend,
            &call_id,
            &Branch::Group(group(name)),
            1,
            given(&format!("the first attempt of {name}")),
            None,
            "a queued branch",
        )
        .await?;
    }
    let mut firsts = Vec::new();
    for (name, responder) in names.iter().zip(&responders) {
        firsts.push(claim_next(backend, responder, &format!("claim-{name}-1")).await?);
    }

    backend
        .complete(
            &branch_attempt(call_id, "ap", 1)?,
            app_error(true),
            Next::Redeliver {
                queue_expires_at: call.deadline(),
                span_id: given("the redelivery of ap after a completion"),
            },
        )
        .await?;
    fixture.clock().advance(SHORT_LEASE)?;
    let redelivered = backend
        .resolve(lost(
            &branch_attempt(call_id, "us", 1)?,
            Next::Redeliver {
                queue_expires_at: call.deadline(),
                span_id: given("the redelivery of us after a lost attempt"),
            },
        ))
        .await?;
    assert!(
        matches!(redelivered, Transition::Applied(_)),
        "{redelivered:?}"
    );
    let retry_at = later(backend.now().await?, BACKOFF);
    let retried = backend
        .resolve(lost(
            &branch_attempt(call_id, "eu", 1)?,
            Next::RetryAt(retry_at),
        ))
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    fixture.clock().set(retry_at)?;
    let retry = backend
        .dispatch(
            &call_id,
            DispatchSpec {
                target: Target::Group {
                    branch: Branch::Group(group("eu")),
                    group: group("eu"),
                    span_id: given("the retry of eu"),
                },
                attempt: number(2),
                ..dispatch_to(&group("eu"), call.deadline())
            },
        )
        .await?;
    assert!(matches!(retry, Transition::Applied(_)), "{retry:?}");

    second_attempts_of_branches(backend, call_id, &names, &responders, &firsts).await
}

async fn second_attempts_of_branches<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: CallId,
    names: &[&'static str],
    responders: &[Registration],
    firsts: &[Invocation],
) -> Result<(), ConformanceError> {
    let second_of = |name: &'static str| {
        names
            .iter()
            .position(|candidate| *candidate == name)
            .and_then(|at| responders.get(at))
    };
    for (name, what) in [
        ("eu", "the retry of eu"),
        ("us", "the redelivery of us after a lost attempt"),
        ("ap", "the redelivery of ap after a completion"),
    ] {
        let responder = second_of(name).ok_or(ConformanceError::Setup {
            what: "the branch has a responder",
        })?;
        let claimed = claim_next(backend, responder, &format!("claim-{name}-2")).await?;
        let (_, first_id) = (name, given(&format!("the first attempt of {name}")));
        assert_attempt(
            backend,
            &call_id,
            &Branch::Group(group(name)),
            2,
            given(what),
            Some(&claimed),
            what,
        )
        .await?;
        assert_attempt(
            backend,
            &call_id,
            &Branch::Group(group(name)),
            1,
            first_id,
            firsts
                .iter()
                .find(|first| first.attempt_ref.branch == Branch::Group(group(name))),
            "the first attempt of the branch keeps its id",
        )
        .await?;
    }
    Ok(())
}

pub async fn f267_an_attempt_that_ends_unclaimed_is_read_with_the_id_of_its_dispatch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;

    a_queue_expiry_ends_an_unclaimed_attempt(&fixture).await?;
    a_queue_expiry_ends_an_unclaimed_attempt_of_the_unassigned_queue(&fixture).await?;
    a_queue_expiry_ends_an_unclaimed_branch_of_a_broadcast(&fixture).await?;
    a_cancel_while_queued_ends_an_unclaimed_attempt(&fixture).await?;
    the_deadline_while_queued_ends_an_unclaimed_attempt(&fixture).await?;
    the_deadline_ends_a_redelivery_nobody_claimed(&fixture, &responder).await
}

async fn a_queue_expiry_ends_an_unclaimed_attempt<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let expiring = new_call(&create(), conformance_start());
    let expiry = later(conformance_start(), QUEUE_FOR);
    backend.admit(expiring.clone()).await?;
    backend
        .dispatch(
            &expiring.call_id,
            unicast_to_group(1, expiry, given("the expiring call")),
        )
        .await?;
    fixture.clock().set(expiry)?;
    let expired = backend
        .resolve(queue_expired(
            &unicast_attempt(expiring.call_id, 1),
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    assert_unclaimed_and_read(
        backend,
        &expiring.call_id,
        1,
        "the expiring call",
        "its queue expiry",
    )
    .await?;
    Ok(())
}

async fn a_queue_expiry_ends_an_unclaimed_attempt_of_the_unassigned_queue<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let expiring = new_call(&create(), backend.now().await?);
    let expiry = later(backend.now().await?, QUEUE_FOR);
    backend.admit(expiring.clone()).await?;
    backend
        .dispatch(
            &expiring.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: given("the expiring unassigned call"),
                },
                queue_expires_at: expiry,
                ..dispatch_to(&group(GROUP), expiring.deadline())
            },
        )
        .await?;
    fixture.clock().set(expiry)?;
    let expired = backend
        .resolve(queue_expired(
            &unicast_attempt(expiring.call_id, 1),
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    assert_unclaimed_and_read(
        backend,
        &expiring.call_id,
        1,
        "the expiring unassigned call",
        "the queue expiry of the unassigned queue",
    )
    .await
}

async fn a_queue_expiry_ends_an_unclaimed_branch_of_a_broadcast<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let call = broadcast_call(backend.now().await?);
    let call_id = call.call_id;
    let expiry = later(backend.now().await?, QUEUE_FOR);
    backend.admit(call.clone()).await?;
    let names = ["eu", "us"];
    for name in names {
        backend
            .register(responder_in(name, LONG_LEASE, &call.op))
            .await?;
    }
    backend
        .dispatch(
            &call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: names
                        .iter()
                        .map(|name| BranchTarget {
                            group: group(name),
                            span_id: given(&format!("the unclaimed branch {name}")),
                        })
                        .collect(),
                },
                queue_expires_at: expiry,
                ..broadcast_to(&names, Some(CollectRule::All), call.deadline())
            },
        )
        .await?;
    fixture.clock().set(expiry)?;
    let expired = backend
        .resolve(queue_expired(
            &branch_attempt(call_id, "eu", 1)?,
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    for name in names {
        assert_branch_unclaimed_and_read(
            backend,
            &call_id,
            &Branch::Group(group(name)),
            &format!("the unclaimed branch {name}"),
            "the queue expiry of a branch",
        )
        .await?;
    }
    Ok(())
}

async fn a_cancel_while_queued_ends_an_unclaimed_attempt<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let cancelled = new_call(&create(), backend.now().await?);
    backend.admit(cancelled.clone()).await?;
    backend
        .dispatch(
            &cancelled.call_id,
            unicast_to_group(1, cancelled.deadline(), given("the cancelled call")),
        )
        .await?;
    let answer = backend
        .cancel(
            CallSelector::CallId(cancelled.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    assert!(
        matches!(answer, CancelResult::Finished { .. }),
        "{answer:?}"
    );
    assert_unclaimed_and_read(
        backend,
        &cancelled.call_id,
        1,
        "the cancelled call",
        "a cancel while queued",
    )
    .await?;
    Ok(())
}

async fn the_deadline_while_queued_ends_an_unclaimed_attempt<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let late = new_call(&create(), backend.now().await?);
    backend.admit(late.clone()).await?;
    backend
        .dispatch(
            &late.call_id,
            unicast_to_group(1, late.deadline(), given("the late call")),
        )
        .await?;
    fixture.clock().set(late.deadline())?;
    let ended = backend.resolve(deadline_of(late.call_id)).await?;
    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    assert_unclaimed_and_read(
        backend,
        &late.call_id,
        1,
        "the late call",
        "the deadline while queued",
    )
    .await?;
    Ok(())
}

async fn the_deadline_ends_a_redelivery_nobody_claimed<B: Backend>(
    fixture: &ConformanceFixture<B>,
    responder: &Registration,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let redelivered = new_call(&create(), backend.now().await?);
    backend.admit(redelivered.clone()).await?;
    backend
        .dispatch(
            &redelivered.call_id,
            unicast_to_group(1, redelivered.deadline(), given("the redelivered call")),
        )
        .await?;
    claim_next(backend, responder, "claim-redelivered").await?;
    fixture.clock().advance(SHORT_LEASE)?;
    backend
        .resolve(of_attempt(
            ResolveReason::AttemptLost,
            &unicast_attempt(redelivered.call_id, 1),
            Next::Redeliver {
                queue_expires_at: redelivered.deadline(),
                span_id: given("the redelivery that is never claimed"),
            },
        ))
        .await?;
    fixture.clock().set(redelivered.deadline())?;
    backend.resolve(deadline_of(redelivered.call_id)).await?;
    assert_unclaimed_and_read(
        backend,
        &redelivered.call_id,
        2,
        "the redelivery that is never claimed",
        "the deadline while the redelivery queued",
    )
    .await?;
    Ok(())
}

async fn assert_unclaimed_and_read<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    attempt: u32,
    what: &str,
    ended_by: &str,
) -> Result<(), ConformanceError> {
    let record = record_of(backend, call_id).await?;
    assert_eq!(
        record.state,
        CallState::Completed,
        "{ended_by} ended the call"
    );
    assert_attempt_unclaimed_and_read(backend, call_id, &Branch::Unicast, attempt, what, ended_by)
        .await
}

/// A branch of a Broadcast whose first attempt nobody claimed: the one that ended in its queue and the one
/// that still waits there are each read with the id of their dispatch.
async fn assert_branch_unclaimed_and_read<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &Branch,
    what: &str,
    ended_by: &str,
) -> Result<(), ConformanceError> {
    assert_attempt_unclaimed_and_read(backend, call_id, branch, 1, what, ended_by).await
}

async fn assert_attempt_unclaimed_and_read<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &Branch,
    attempt: u32,
    what: &str,
    ended_by: &str,
) -> Result<(), ConformanceError> {
    let (dispatched, stored) = read_ids(backend, call_id, branch, attempt).await?;
    assert_eq!(
        stored, None,
        "the attempt never claimed has no record made by a claim"
    );
    assert_eq!(
        dispatched,
        Some(given(what)),
        "an attempt left unclaimed ({ended_by}) is read with the id of its dispatch"
    );
    Ok(())
}

pub async fn f268_a_dispatch_sent_again_is_stale_and_changes_nothing_the_id_included<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let first = backend
        .dispatch(
            &call.call_id,
            unicast_to_group(1, call.deadline(), given("the first send")),
        )
        .await?;
    assert!(matches!(first, Transition::Applied(_)), "{first:?}");
    let again = backend
        .dispatch(
            &call.call_id,
            unicast_to_group(1, call.deadline(), given("the send again")),
        )
        .await?;
    assert_eq!(
        again,
        Transition::Stale,
        "the send again finds the call queued"
    );
    let claimed = claim_next(backend, &responder, "claim-1").await?;
    assert_attempt(
        backend,
        &call.call_id,
        &Branch::Unicast,
        1,
        given("the first send"),
        Some(&claimed),
        "a dispatch sent again",
    )
    .await?;

    let broadcast = broadcast_call(conformance_start());
    backend.admit(broadcast.clone()).await?;
    let eu = responder_in("eu", LONG_LEASE, &broadcast.op);
    backend.register(eu.clone()).await?;
    let spec = |seed: &str| DispatchSpec {
        target: Target::Broadcast {
            branches: vec![BranchTarget {
                group: group("eu"),
                span_id: given(seed),
            }],
        },
        ..broadcast_to(&["eu"], Some(CollectRule::All), broadcast.deadline())
    };
    backend
        .dispatch(&broadcast.call_id, spec("the first broadcast send"))
        .await?;
    let again = backend
        .dispatch(&broadcast.call_id, spec("the broadcast send again"))
        .await?;
    assert_eq!(
        again,
        Transition::Stale,
        "the Broadcast send again finds it dispatched"
    );
    assert_attempt(
        backend,
        &broadcast.call_id,
        &Branch::Group(group("eu")),
        1,
        given("the first broadcast send"),
        None,
        "a Broadcast dispatch sent again",
    )
    .await
}

pub async fn f269_a_redelivery_sent_again_is_stale_and_makes_no_attempt_and_changes_nothing_the_id_included<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call_id,
            unicast_to_group(1, call.deadline(), given("attempt 1")),
        )
        .await?;
    claim_next(backend, &responder, "claim-1").await?;
    fixture.clock().advance(SHORT_LEASE)?;
    let redeliver = |seed: &str| Next::Redeliver {
        queue_expires_at: call.deadline(),
        span_id: given(seed),
    };
    let first = backend
        .resolve(lost(
            &unicast_attempt(call_id, 1),
            redeliver("the first resolve"),
        ))
        .await?;
    assert!(matches!(first, Transition::Applied(_)), "{first:?}");
    let again = backend
        .resolve(lost(
            &unicast_attempt(call_id, 1),
            redeliver("the resolve again"),
        ))
        .await?;
    assert_eq!(
        again,
        Transition::Stale,
        "the resolve again finds the attempt ended"
    );
    let second = claim_next(backend, &responder, "claim-2").await?;
    assert_attempt(
        backend,
        &call_id,
        &Branch::Unicast,
        2,
        given("the first resolve"),
        Some(&second),
        "a redelivery from a resolve sent again",
    )
    .await?;

    backend
        .complete(
            &unicast_attempt(call_id, 2),
            app_error(true),
            redeliver("the first completion"),
        )
        .await?;
    backend
        .complete(
            &unicast_attempt(call_id, 2),
            app_error(true),
            redeliver("the completion again"),
        )
        .await?;
    let third = claim_next(backend, &responder, "claim-3").await?;
    assert_attempt(
        backend,
        &call_id,
        &Branch::Unicast,
        3,
        given("the first completion"),
        Some(&third),
        "a redelivery from a completion sent again",
    )
    .await?;
    assert_eq!(
        branch_of(backend, &call_id).await?.attempts.len(),
        3,
        "the sends again made no attempt"
    );
    Ok(())
}

pub async fn f281_a_retry_dispatched_while_the_attempt_it_stopped_still_stops_has_an_id_of_its_own<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder_in(GROUP, LONG_LEASE, &create());
    backend.register(responder.clone()).await?;
    let call = call_with_timers(backend, &create(), Some(10_000), None).await?;
    let call_id = call.call_id;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call_id,
            unicast_to_group(1, call.deadline(), given("attempt 1")),
        )
        .await?;
    let first = backend
        .claim_invocations(ClaimRequest {
            lease_ttl: LONG_LEASE,
            ..claim_request(&responder, "claim-1", 1)
        })
        .await?
        .invocations
        .pop()
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the first attempt",
        })?;

    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(11)))?;
    let retry_at = later(backend.now().await?, BACKOFF);
    let stopped = backend
        .resolve(timed_out(
            &unicast_attempt(call_id, 1),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    fixture.clock().set(retry_at)?;
    let dispatched = backend
        .dispatch(
            &call_id,
            unicast_to_group(2, call.deadline(), given("attempt 2")),
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    let record = record_of(backend, &call_id).await?;
    assert!(
        record
            .branches
            .iter()
            .flat_map(|branch| &branch.attempts)
            .any(|attempt| {
                attempt.attempt == number(1)
                    && attempt.stopping.is_some()
                    && attempt.outcome.is_none()
            }),
        "the first attempt is still stopping when the second is dispatched"
    );
    let second = claim_next(backend, &responder, "claim-2").await?;

    assert_attempt(
        backend,
        &call_id,
        &Branch::Unicast,
        2,
        given("attempt 2"),
        Some(&second),
        "the retry dispatched while the first attempt stops",
    )
    .await?;
    assert_attempt(
        backend,
        &call_id,
        &Branch::Unicast,
        1,
        given("attempt 1"),
        Some(&first),
        "the stopping attempt keeps the id of its own dispatch",
    )
    .await
}
