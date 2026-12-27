//! The reselection of an invocation no registration of its group claimed: it moves, whole, to the queue of
//! another group.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_values::{NodeId, Ts};

use super::dedup::concurrently;
use super::events::{await_event, next_event};
use super::retrying::number;
use super::samples::{
    DISPATCH_GRACE, attempt_span_id, claim_request, dispatch_to, earlier, group, later, new_call,
    op, registration, session, unicast_attempt,
};
use super::scenarios::{CLAIM_TTL, decided, record_of};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    BranchRecord, CallRecord, CallState, Channel, ClaimId, DispatchSpec, Event, EventStream,
    ExpiryKind, ExpirySubject, LedTo, NewCall, Next, QueueGroup, Resolve, ResolveReason,
    ResolveTarget, Target, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const ANOTHER_GRACE: Duration = Duration::from_secs(5);

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

pub(super) fn first_expiry() -> Ts {
    later(conformance_start(), DISPATCH_GRACE)
}

pub(super) fn reselect(attempt: AttemptRef, to: &str, queue_expires_at: Ts) -> Resolve {
    Resolve {
        reason: ResolveReason::QueueReselected {
            group: group(to),
            queue_expires_at,
        },
        target: ResolveTarget::Attempt(attempt),
        next: Next::Final,
    }
}

/// A call admitted now and queued for `queued_in` until `first_expiry`, with a registration of each of `groups`.
pub(super) async fn queued_for<B: Backend>(
    backend: &FaultyBackend<B>,
    queued_in: &str,
    groups: &[&str],
) -> Result<(NewCall, Vec<crate::types::Registration>), ConformanceError> {
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let mut registrations = Vec::new();
    for name in groups {
        let registration = registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(&call.op),
        );
        backend.register(registration.clone()).await?;
        registrations.push(registration);
    }
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(queued_in), first_expiry()),
        )
        .await?;
    Ok((call, registrations))
}

fn branch_of(record: &CallRecord) -> Result<&BranchRecord, ConformanceError> {
    record.branches.first().ok_or(ConformanceError::Setup {
        what: "the call record has its unicast branch",
    })
}

fn registration_at(
    registrations: &[crate::types::Registration],
    index: usize,
) -> Result<&crate::types::Registration, ConformanceError> {
    registrations.get(index).ok_or(ConformanceError::Setup {
        what: "the scenario registered a responder for the group",
    })
}

fn queued_in(record: &CallRecord) -> Result<Option<GroupName>, ConformanceError> {
    Ok(branch_of(record)?.queued_group.clone())
}

fn passed_over(record: &CallRecord) -> Result<Vec<GroupName>, ConformanceError> {
    Ok(branch_of(record)?.passed_over.clone())
}

fn where_it_waits(
    record: &CallRecord,
) -> Result<(Option<GroupName>, Vec<GroupName>), ConformanceError> {
    Ok((queued_in(record)?, passed_over(record)?))
}

pub(super) fn first_attempt(call_id: CallId) -> AttemptRef {
    unicast_attempt(call_id, 1)
}

pub async fn f319_a_reselected_invocation_leaves_the_queue_of_its_group_for_the_queue_of_another_whole<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, registrations) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let before = record_of(backend, &call.call_id).await?;
    fixture.clock().set(first_expiry())?;
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);

    let Transition::Applied(moved) = backend
        .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
        .await?
    else {
        return Err(ConformanceError::Setup {
            what: "a reselection of an invocation whose queue expiry has come applies",
        });
    };
    assert_eq!(
        (moved.call.left, moved.call.entered, &moved.call.led_to),
        (CallState::Queued, CallState::Queued, &LedTo::Nothing),
        "a reselection leaves the call queued and leads to nothing"
    );
    assert!(
        moved.attempts.is_empty(),
        "a reselection ends and begins no attempt"
    );

    let after = record_of(backend, &call.call_id).await?;
    assert_eq!(queued_in(&after)?, Some(group("beta")));
    assert_eq!(passed_over(&after)?, vec![group("alpha")]);
    let (branch_before, branch_after) = (branch_of(&before)?, branch_of(&after)?);
    assert_eq!(
        (
            branch_after.state,
            branch_after.current_attempt,
            branch_after.retries,
            branch_after.redeliveries,
            &branch_after.dispatched,
            branch_after.attempts.len(),
            after.deadline,
        ),
        (
            CallState::Queued,
            branch_before.current_attempt,
            0,
            0,
            &branch_before.dispatched,
            0,
            before.deadline,
        ),
        "attempts, retries, redeliveries, the span of the attempt and the deadline are the ones it had"
    );

    let from_alpha = backend
        .claim_invocations(claim_request(
            registration_at(&registrations, 0)?,
            "claim-alpha",
            1,
        ))
        .await?;
    assert!(
        from_alpha.invocations.is_empty(),
        "the group it left no longer holds the invocation"
    );
    let from_beta = backend
        .claim_invocations(claim_request(
            registration_at(&registrations, 1)?,
            "claim-beta",
            1,
        ))
        .await?;
    assert_eq!(
        from_beta
            .invocations
            .iter()
            .map(|invocation| (invocation.attempt_ref.clone(), invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![(first_attempt(call.call_id), attempt_span_id())],
        "the group it entered claims it once, as the same attempt with the same span"
    );
    Ok(())
}

pub async fn f320_a_reselection_is_stale_before_the_queue_expiry_at_the_deadline_after_a_claim_for_another_attempt_and_when_sent_again<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    fixture
        .clock()
        .set(earlier(first_expiry(), ONE_MICROSECOND))?;
    assert_eq!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Stale,
        "one microsecond before the queue expiry the invocation is still its group's to claim"
    );
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("alpha")), Vec::new()),
        "a stale reselection changes nothing"
    );

    fixture.clock().set(first_expiry())?;
    assert!(matches!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Applied(_)
    ));
    assert_eq!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Stale,
        "a reselection sent again finds its invocation moved and changes nothing"
    );
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("beta")), vec![group("alpha")])
    );

    let other_attempt = AttemptRef {
        attempt: number(2),
        ..first_attempt(call.call_id)
    };
    fixture.clock().set(new_expiry)?;
    assert_eq!(
        backend
            .resolve(reselect(
                other_attempt,
                "alpha",
                later(new_expiry, ANOTHER_GRACE)
            ))
            .await?,
        Transition::Stale,
        "a reselection names the current attempt"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    fixture.clock().set(call.deadline())?;
    assert_eq!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Stale,
        "at the call deadline only the deadline decides"
    );
    assert_eq!(
        queued_in(&record_of(backend, &call.call_id).await?)?,
        Some(group("alpha"))
    );
    Ok(())
}

pub async fn f321_an_invocation_claimed_before_its_queue_expiry_is_not_reselected_and_one_reselected_before_it_cannot_be_claimed_from_its_old_group<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, registrations) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    fixture
        .clock()
        .set(earlier(first_expiry(), ONE_MICROSECOND))?;
    let claimed = backend
        .claim_invocations(claim_request(
            registration_at(&registrations, 0)?,
            "claim-alpha",
            1,
        ))
        .await?;
    assert_eq!(
        claimed.invocations.len(),
        1,
        "a claim one microsecond before the queue expiry takes the invocation"
    );
    fixture.clock().set(first_expiry())?;
    assert_eq!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Stale,
        "a claim that won leaves nothing to reselect"
    );
    assert_eq!(
        branch_of(&record_of(backend, &call.call_id).await?)?.state,
        CallState::Running
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, registrations) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    fixture.clock().set(first_expiry())?;
    let late = backend
        .claim_invocations(claim_request(
            registration_at(&registrations, 0)?,
            "claim-alpha",
            1,
        ))
        .await?;
    assert!(
        late.invocations.is_empty(),
        "a claim at the queue expiry takes nothing"
    );
    assert!(matches!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Applied(_)
    ));
    Ok(())
}

pub async fn f322_a_reselection_that_names_a_branch_the_same_or_no_group_queue_a_continuation_or_a_time_out_of_range_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let marker_op = op("acme.orders.v1.Orders/Lookup");
    let mut events = backend
        .subscribe(&[
            Channel::Queue {
                op: call.op.clone(),
                group: QueueGroup::Group(group("beta")),
            },
            Channel::Queue {
                op: marker_op.clone(),
                group: QueueGroup::Group(group("beta")),
            },
        ])
        .await?;
    fixture.clock().set(first_expiry())?;

    let of_a_branch = AttemptRef {
        branch: Branch::Group(group("alpha")),
        ..first_attempt(call.call_id)
    };
    let with_a_continuation = Resolve {
        next: Next::RetryAt(new_expiry),
        ..reselect(first_attempt(call.call_id), "beta", new_expiry)
    };
    let past_the_range = Resolve {
        reason: ResolveReason::QueueReselected {
            group: group("beta"),
            queue_expires_at: Ts::try_from(crate::types::MAX_BACKEND_TIME_MICROS + 1).map_err(
                |_out_of_range| ConformanceError::Setup {
                    what: "a time past the Backend range",
                },
            )?,
        },
        ..reselect(first_attempt(call.call_id), "beta", new_expiry)
    };
    for (what, resolve) in [
        (
            "the branch of a Broadcast belongs to its group",
            reselect(of_a_branch, "beta", new_expiry),
        ),
        (
            "the group the invocation already waits in",
            reselect(first_attempt(call.call_id), "alpha", new_expiry),
        ),
        ("a continuation", with_a_continuation),
        (
            "a queue expiry past the Backend's time range",
            past_the_range,
        ),
    ] {
        assert!(
            matches!(
                backend.resolve(resolve).await,
                Err(BackendError::Invalid { .. })
            ),
            "a reselection with {what} is invalid"
        );
    }
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("alpha")), Vec::new()),
        "an invalid reselection writes nothing"
    );
    let reaper = ClaimId::generate();
    let due = backend
        .claim_expired(reaper.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        due.iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![ExpirySubject::Attempt(first_attempt(call.call_id))],
        "an invalid reselection leaves the Queue entry due where it was, not at the new expiry"
    );
    backend.release_expired(ExpiryKind::Queue, &reaper).await?;

    refused_for_an_unassigned_invocation_and_announced_to_none(
        backend,
        new_expiry,
        marker_op,
        &mut events,
    )
    .await
}

/// An invocation of the unassigned queue has no group to leave: the reselection is refused and writes nothing,
/// and none of the refused ones announced anything, which the marker call dispatched last shows.
async fn refused_for_an_unassigned_invocation_and_announced_to_none<B: Backend>(
    backend: &FaultyBackend<B>,
    new_expiry: Ts,
    marker_op: ostrel_gateway_proto::identifiers::OpId,
    events: &mut EventStream,
) -> Result<(), ConformanceError> {
    let unassigned = new_call(&create(), conformance_start());
    backend.admit(unassigned.clone()).await?;
    backend
        .dispatch(
            &unassigned.call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: attempt_span_id(),
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: first_expiry(),
                avoid_session: None,
                collect: None,
            },
        )
        .await?;
    assert!(
        matches!(
            backend
                .resolve(reselect(
                    first_attempt(unassigned.call_id),
                    "beta",
                    new_expiry
                ))
                .await,
            Err(BackendError::Invalid { .. })
        ),
        "an invocation of the unassigned queue has no group to leave"
    );
    let unassigned_record = record_of(backend, &unassigned.call_id).await?;
    assert_eq!(
        where_it_waits(&unassigned_record)?,
        (None, Vec::new()),
        "the refused reselection of an unassigned invocation writes nothing"
    );
    let due = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert!(
        due.iter().any(|entry| {
            *entry.subject() == ExpirySubject::Attempt(first_attempt(unassigned.call_id))
        }),
        "the unassigned invocation's Queue entry is still due where it was"
    );

    let marker = new_call(&marker_op, conformance_start());
    backend.admit(marker.clone()).await?;
    backend
        .dispatch(
            &marker.call_id,
            dispatch_to(&group("beta"), later(first_expiry(), ANOTHER_GRACE)),
        )
        .await?;
    let announced = Event::Enqueued {
        op: marker_op,
        group: QueueGroup::Group(group("beta")),
    };
    assert_eq!(
        next_event(events).await?,
        announced,
        "no refused reselection announced its invocation: the first notification of beta is the marker call's"
    );
    Ok(())
}

pub async fn f323_every_group_an_invocation_left_is_kept_in_order_and_a_new_attempt_starts_with_none<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta", "gamma"]).await?;
    let second_expiry = later(first_expiry(), ANOTHER_GRACE);
    let third_expiry = later(second_expiry, ANOTHER_GRACE);

    fixture.clock().set(first_expiry())?;
    backend
        .resolve(reselect(first_attempt(call.call_id), "beta", second_expiry))
        .await?;
    fixture.clock().set(second_expiry)?;
    backend
        .resolve(reselect(first_attempt(call.call_id), "gamma", third_expiry))
        .await?;
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("gamma")), vec![group("alpha"), group("beta")]),
        "the groups it left, in the order it left them"
    );

    fixture.clock().set(third_expiry)?;
    let retry_at = later(third_expiry, ANOTHER_GRACE);
    assert!(matches!(
        backend
            .resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: decided(OutcomeCode::Overloaded, ""),
                },
                target: ResolveTarget::Attempt(first_attempt(call.call_id)),
                next: Next::RetryAt(retry_at),
            })
            .await?,
        Transition::Applied(_)
    ));
    fixture.clock().set(retry_at)?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer: None,
                target: Target::Group {
                    branch: Branch::Unicast,
                    group: group("alpha"),
                    span_id: attempt_span_id(),
                },
                attempt: number(2),
                queue_expires_at: later(retry_at, DISPATCH_GRACE),
                avoid_session: None,
                collect: None,
            },
        )
        .await?;
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("alpha")), Vec::new()),
        "the next attempt of the call starts with no group passed over"
    );
    Ok(())
}

pub async fn f324_a_reselection_moves_the_queue_entry_to_the_new_expiry_and_an_acknowledgement_of_the_old_one_leaves_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);
    fixture.clock().set(first_expiry())?;

    let reaper = ClaimId::generate();
    let held = backend
        .claim_expired(reaper.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        held.iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![ExpirySubject::Attempt(first_attempt(call.call_id))],
        "a reaper claims the entry of the invocation nobody claimed"
    );
    assert!(matches!(
        backend
            .resolve(reselect(first_attempt(call.call_id), "beta", new_expiry))
            .await?,
        Transition::Applied(_)
    ));
    let ids: Vec<_> = held.iter().map(|entry| entry.id().clone()).collect();
    backend
        .ack_expired(ExpiryKind::Queue, &reaper, &ids)
        .await?;

    fixture.clock().set(earlier(new_expiry, ONE_MICROSECOND))?;
    assert!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
            .await?
            .is_empty(),
        "the entry is not due before the new queue expiry"
    );
    fixture.clock().set(new_expiry)?;
    let due = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        due.iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![ExpirySubject::Attempt(first_attempt(call.call_id))],
        "the acknowledgement of the entry the reselection moved did not remove it, and it is due at the new queue expiry"
    );
    Ok(())
}

pub async fn f325_a_reselection_announces_the_invocation_to_the_group_it_entered<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let mut events = backend
        .subscribe(&[Channel::Queue {
            op: call.op.clone(),
            group: QueueGroup::Group(group("beta")),
        }])
        .await?;
    fixture.clock().set(first_expiry())?;
    backend
        .resolve(reselect(
            first_attempt(call.call_id),
            "beta",
            later(first_expiry(), ANOTHER_GRACE),
        ))
        .await?;
    await_event(
        &mut events,
        &Event::Enqueued {
            op: call.op.clone(),
            group: QueueGroup::Group(group("beta")),
        },
    )
    .await
}

pub async fn f326_twenty_reselections_of_one_invocation_apply_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const PARALLEL: usize = 20;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    fixture.clock().set(first_expiry())?;
    let new_expiry = later(first_expiry(), ANOTHER_GRACE);

    let answers = concurrently(
        (0..PARALLEL)
            .map(|_| backend.resolve(reselect(first_attempt(call.call_id), "beta", new_expiry)))
            .collect(),
    )
    .await;
    let mut applied = 0;
    for answer in answers {
        match answer? {
            Transition::Applied(_) => applied += 1,
            Transition::Stale => {}
        }
    }
    assert_eq!(applied, 1, "exactly one of the reselections applies");
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        where_it_waits(&record)?,
        (Some(group("beta")), vec![group("alpha")])
    );
    Ok(())
}

pub async fn f332_an_acknowledgement_or_a_release_acts_on_an_entry_only_while_its_claim_is_the_holder_and_a_reselection_ends_that_hold<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let attempt = first_attempt(call.call_id);
    let held_until = later(first_expiry(), CLAIM_TTL);
    let first_claim = ClaimId::generate();
    let second_claim = ClaimId::generate();
    let due_entries = |claimed: &[crate::types::Expired]| {
        claimed
            .iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>()
    };
    fixture.clock().set(first_expiry())?;

    let first = backend
        .claim_expired(first_claim.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        due_entries(&first),
        vec![ExpirySubject::Attempt(attempt.clone())],
        "the first claim holds the entry of the invocation nobody claimed"
    );
    assert!(
        matches!(
            backend
                .resolve(reselect(attempt.clone(), "beta", held_until))
                .await?,
            Transition::Applied(_)
        ),
        "the reselection moves the entry to the instant the first claim holds it until"
    );

    backend
        .ack_expired(ExpiryKind::Queue, &first_claim, &ids_of(&first))
        .await?;
    backend
        .release_expired(ExpiryKind::Queue, &first_claim)
        .await?;
    assert!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
            .await?
            .is_empty(),
        "the release of the first claim did not make the moved entry due"
    );

    fixture.clock().set(held_until)?;
    let second = backend
        .claim_expired(second_claim.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        due_entries(&second),
        vec![ExpirySubject::Attempt(attempt.clone())],
        "the acknowledgement of the first claim did not remove the moved entry, and the second claim takes it at its new expiry"
    );

    backend
        .ack_expired(ExpiryKind::Queue, &first_claim, &ids_of(&first))
        .await?;
    let still_held = backend
        .claim_expired(second_claim.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        due_entries(&still_held),
        vec![ExpirySubject::Attempt(attempt)],
        "a second acknowledgement of the first claim leaves the entry the second claim holds"
    );

    backend
        .ack_expired(ExpiryKind::Queue, &second_claim, &ids_of(&second))
        .await?;
    assert!(
        backend
            .claim_expired(second_claim, ExpiryKind::Queue, 10, CLAIM_TTL)
            .await?
            .is_empty(),
        "the acknowledgement of the claim that holds the entry removes it"
    );
    fixture.clock().set(later(held_until, CLAIM_TTL))?;
    assert!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
            .await?
            .is_empty(),
        "the removed entry does not come due again"
    );
    Ok(())
}

fn ids_of(claimed: &[crate::types::Expired]) -> Vec<crate::types::ExpiryId> {
    claimed.iter().map(|entry| entry.id().clone()).collect()
}
