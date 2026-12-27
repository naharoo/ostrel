//! `dispatch_and_claim`: the dispatch of a call and the claim of it for one named local registration in one
//! atomic step, which leaves what a `dispatch` followed by a `claim_invocations` leaves, or else only dispatches
//! and says why.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::{NodeId, Ts};

use super::dedup::concurrently;
use super::events::next_event;
use super::group_concurrency::{amend, limited, place};
use super::samples::{
    ATTEMPT_LEASE_TTL, dispatch_to, group, local_claim, new_call, registration, session,
    unicast_attempt,
};
use super::scenarios::GROUP as GROUP_NAME;
use super::scenarios::record_of;
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{
    CallState, Channel, ClaimId, DispatchedClaim, Event, ExpiryKind, ExpirySubject,
    InstancePreference, Invocation, MAX_BACKEND_TIME_MICROS, Made, NewCall, NotClaimed, QueueGroup,
    RegRenewal, Registration, Target, Transition,
};
use crate::{Backend, BackendError};

/// A registration of `ops` in `group_name` on a node of its own that has advertised exactly `credits`.
pub(super) async fn responder<B: Backend>(
    backend: &FaultyBackend<B>,
    session_name: &str,
    group_name: &str,
    ops: &[OpId],
    credits: u32,
) -> Result<Registration, ConformanceError> {
    let s = session(session_name);
    let r = registration(&s, NodeId::generate(), &group(group_name), ops);
    backend.register(r.clone()).await?;
    backend
        .renew(
            &s,
            &[RegRenewal {
                reg_id: r.reg_id,
                advertised_credits: credits,
            }],
        )
        .await?;
    Ok(r)
}

pub(super) async fn admitted<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(op, backend.now().await?);
    backend.admit(call.clone()).await?;
    Ok(call)
}

pub(super) async fn combined<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    r: &Registration,
    claim_id: &str,
) -> Result<DispatchedClaim, ConformanceError> {
    Ok(backend
        .dispatch_and_claim(
            &call.call_id,
            dispatch_to(&r.group, call.deadline()),
            local_claim(r, claim_id),
        )
        .await?)
}

pub(super) fn claimed(outcome: DispatchedClaim) -> Result<Invocation, ConformanceError> {
    match outcome {
        DispatchedClaim::Claimed { invocation, .. } => Ok(invocation),
        DispatchedClaim::Dispatched { .. } => Err(ConformanceError::Setup {
            what: "the combined step claims the call",
        }),
    }
}

pub(super) fn only_dispatched(
    outcome: DispatchedClaim,
) -> Result<(Transition, NotClaimed), ConformanceError> {
    match outcome {
        DispatchedClaim::Dispatched {
            transition,
            because,
        } => Ok((transition, because)),
        DispatchedClaim::Claimed { .. } => Err(ConformanceError::Setup {
            what: "the combined step only dispatches the call",
        }),
    }
}

pub(super) async fn state_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<CallState, ConformanceError> {
    Ok(record_of(backend, call_id).await?.state)
}

async fn every_due_entry<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<Vec<(ExpiryKind, ExpirySubject)>, ConformanceError> {
    let mut due: Vec<(ExpiryKind, ExpirySubject)> = Vec::new();
    for kind in ExpiryKind::ALL {
        for expired in backend
            .claim_expired(ClaimId::generate(), kind, 100, super::scenarios::CLAIM_TTL)
            .await?
        {
            due.push((expired.kind(), expired.subject().clone()));
        }
    }
    Ok(due)
}

pub async fn f432_dispatch_and_claim_leaves_what_a_dispatch_and_a_claim_leave<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 3).await?;
    let twin = admitted(backend, &create).await?;
    backend
        .dispatch(&twin.call_id, dispatch_to(&r.group, twin.deadline()))
        .await?;
    backend
        .claim_invocations(super::samples::claim_request(&r, "twin-claim", 1))
        .await?;
    let entered_at = backend.now().await?;
    let call = admitted(backend, &create).await?;

    let outcome = combined(backend, &call, &r, "claim-1").await?;

    let DispatchedClaim::Claimed { moved, invocation } = outcome else {
        return Err(ConformanceError::Setup {
            what: "the combined step claims the call",
        });
    };
    assert_eq!(moved.made, Made::New, "the step made the change itself");
    assert_eq!(
        (
            moved.call.left,
            moved.call.entered,
            moved.call.op.clone(),
            moved.call.exchange_pattern,
            moved.call.admitted_at,
            moved.attempts.len()
        ),
        (
            CallState::Admitted,
            CallState::Running,
            create.clone(),
            ExchangePattern::RequestResponse,
            entered_at,
            0
        ),
        "the call went from admitted to running in one step, ending no attempt"
    );
    assert_eq!(
        invocation.attempt_ref,
        unicast_attempt(call.call_id, 1),
        "the invocation is the first attempt of the call"
    );
    let now = backend.now().await?;
    assert_eq!(
        invocation.lease_expires_at,
        super::samples::later(now, ATTEMPT_LEASE_TTL),
        "the attempt's lease runs from the step"
    );
    assert_eq!(
        backend
            .cluster_counts()
            .await?
            .queue_depth
            .values()
            .sum::<u64>(),
        0,
        "no queue entry is left behind by the step, nor by the twin that was claimed"
    );
    let record = record_of(backend, &call.call_id).await?;
    let twin_record = record_of(backend, &twin.call_id).await?;
    assert_eq!(record.state, CallState::Running);
    assert_eq!(
        record.branches, twin_record.branches,
        "the attempt, its lease and the dispatch record are those of a dispatch followed by a claim"
    );
    fixture
        .clock()
        .set(super::samples::later(now, ATTEMPT_LEASE_TTL * 2))?;
    let due = every_due_entry(backend).await?;
    let kinds_of = |call_id: CallId| {
        let mut kinds: Vec<ExpiryKind> = due
            .iter()
            .filter(|(_, subject)| match subject {
                ExpirySubject::Call(id) | ExpirySubject::Branch { call_id: id, .. } => {
                    *id == call_id
                }
                ExpirySubject::Attempt(attempt) => attempt.call_id == call_id,
                ExpirySubject::Node(_) => false,
            })
            .map(|(kind, _)| *kind)
            .collect();
        kinds.sort_by_key(|kind| format!("{kind:?}"));
        kinds
    };
    assert_eq!(
        kinds_of(call.call_id),
        kinds_of(twin.call_id),
        "the same expiry entries are scheduled: an attempt lease and its timers, and no Dispatch or Queue entry"
    );
    assert_ne!(
        kinds_of(call.call_id),
        Vec::<ExpiryKind>::new(),
        "and there are some"
    );
    Ok(())
}

pub async fn f433_dispatch_and_claim_uses_one_credit_and_wakes_nobody_with_a_queue_notification<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 2).await?;
    let call = admitted(backend, &create).await?;
    let mut queue = backend
        .subscribe(&[Channel::Queue {
            op: create.clone(),
            group: QueueGroup::Group(r.group.clone()),
        }])
        .await?;
    let mut changes = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    claimed(combined(backend, &call, &r, "claim-1").await?)?;

    assert_eq!(
        next_event(&mut changes).await?,
        Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Running
        },
        "the call's watchers are told it runs"
    );
    let free = backend.cluster_counts().await?.free_credits;
    assert_eq!(
        free.get(&(create.clone(), r.group.clone())).copied(),
        Some(1),
        "one of the two advertised credits is used"
    );
    let later = admitted(backend, &create).await?;
    backend
        .dispatch(&later.call_id, dispatch_to(&r.group, later.deadline()))
        .await?;
    assert_eq!(
        next_event(&mut queue).await?,
        Event::Enqueued {
            op: create,
            group: QueueGroup::Group(r.group.clone())
        },
        "the first queue notification is the later plain dispatch's: the combined step published none"
    );
    Ok(())
}

pub async fn f434_dispatch_and_claim_is_idempotent_by_its_claim_id<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 2).await?;
    let other = responder(backend, "s2", GROUP_NAME, std::slice::from_ref(&create), 2).await?;
    let call = admitted(backend, &create).await?;
    let first = claimed(combined(backend, &call, &r, "claim-1").await?)?;
    fixture.clock().advance(Duration::from_secs(1))?;

    let again = combined(backend, &call, &r, "claim-1").await?;

    let DispatchedClaim::Claimed { moved, invocation } = again else {
        return Err(ConformanceError::Setup {
            what: "a repeat of the step is answered as the step was",
        });
    };
    assert_eq!(invocation, first, "the same invocation, lease included");
    assert_eq!(moved.made, Made::Replay, "found made already");
    assert_eq!(
        backend
            .cluster_counts()
            .await?
            .free_credits
            .get(&(create.clone(), r.group.clone()))
            .copied(),
        Some(3),
        "the credit is used once: 1 of its 2 and 2 of the other's 2"
    );
    let for_another_registration = backend
        .dispatch_and_claim(
            &call.call_id,
            dispatch_to(&other.group, call.deadline()),
            local_claim(&other, "claim-1"),
        )
        .await;
    assert!(
        matches!(for_another_registration, Err(BackendError::Conflict { .. })),
        "a claim id reused for another registration is a conflict: {for_another_registration:?}"
    );
    let second_call = admitted(backend, &create).await?;
    let for_another_call = backend
        .dispatch_and_claim(
            &second_call.call_id,
            dispatch_to(&r.group, second_call.deadline()),
            local_claim(&r, "claim-1"),
        )
        .await;
    assert!(
        matches!(for_another_call, Err(BackendError::Conflict { .. })),
        "and so is one reused for another call: {for_another_call:?}"
    );
    assert_eq!(
        state_of(backend, &second_call.call_id).await?,
        CallState::Admitted,
        "which wrote nothing"
    );
    Ok(())
}

pub async fn f435_a_call_that_is_not_admitted_is_only_dispatched<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 3).await?;
    let call = admitted(backend, &create).await?;
    let until = super::samples::later(backend.now().await?, Duration::from_secs(60));
    backend.wait_one(&call.call_id, until, None).await?;

    let (transition, because) = only_dispatched(combined(backend, &call, &r, "claim-1").await?)?;

    assert!(
        matches!(transition, Transition::Applied(ref moved)
            if (moved.call.left, moved.call.entered) == (CallState::Waiting, CallState::Queued)),
        "a waiting call is queued as a plain dispatch queues it: {transition:?}"
    );
    assert_eq!(because, NotClaimed::CallNotAdmitted);
    assert_eq!(
        state_of(backend, &call.call_id).await?,
        CallState::Queued,
        "and stays queued for the claim path"
    );
    let gone = new_call(&create, backend.now().await?);
    let (transition, because) = only_dispatched(combined(backend, &gone, &r, "claim-2").await?)?;
    assert_eq!(
        (transition, because),
        (Transition::Stale, NotClaimed::CallNotAdmitted),
        "a call the Backend does not hold is stale, as a dispatch of it is"
    );
    let again = only_dispatched(combined(backend, &call, &r, "claim-3").await?)?;
    assert_eq!(
        again,
        (Transition::Stale, NotClaimed::CallNotAdmitted),
        "and so is a call that is queued already"
    );
    Ok(())
}

pub async fn f436_a_registration_that_is_not_live_for_the_session_is_not_claimed_for<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 3).await?;
    let unknown = registration(
        &session("s9"),
        NodeId::generate(),
        &group(GROUP_NAME),
        std::slice::from_ref(&create),
    );
    let wrong_session = Registration {
        session_id: session("another-session"),
        ..r.clone()
    };
    let removed = responder(backend, "s3", GROUP_NAME, std::slice::from_ref(&create), 3).await?;
    backend.deregister(&removed.reg_id).await?;
    for (number, who) in [&unknown, &wrong_session, &removed].into_iter().enumerate() {
        let call = admitted(backend, &create).await?;

        let (transition, because) =
            only_dispatched(combined(backend, &call, who, &format!("claim-{number}")).await?)?;

        assert!(
            matches!(transition, Transition::Applied(_)),
            "the call is queued all the same: {transition:?}"
        );
        assert_eq!(
            because,
            NotClaimed::RegistrationNotLive,
            "a registration that is unknown, held by another Session or removed is not claimed for"
        );
        assert_eq!(state_of(backend, &call.call_id).await?, CallState::Queued);
    }
    let lapsing = admitted(backend, &create).await?;
    fixture.clock().advance(Duration::from_secs(31))?;
    let (_, because) = only_dispatched(combined(backend, &lapsing, &r, "claim-lapsed").await?)?;
    assert_eq!(
        because,
        NotClaimed::RegistrationNotLive,
        "a registration whose lease has ended is not live"
    );
    Ok(())
}

pub async fn f437_a_registration_without_a_free_credit_is_not_claimed_for<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let none = responder(backend, "s1", "empty", std::slice::from_ref(&create), 0).await?;
    let one = responder(backend, "s2", GROUP_NAME, std::slice::from_ref(&create), 1).await?;
    let first = admitted(backend, &create).await?;
    let (_, because) = only_dispatched(combined(backend, &first, &none, "claim-0").await?)?;
    assert_eq!(because, NotClaimed::NoCredits, "none advertised");

    let second = admitted(backend, &create).await?;
    claimed(combined(backend, &second, &one, "claim-1").await?)?;
    let third = admitted(backend, &create).await?;
    let (_, because) = only_dispatched(combined(backend, &third, &one, "claim-2").await?)?;

    assert_eq!(
        because,
        NotClaimed::NoCredits,
        "the one credit is used by the first step; the claim path counts it as a step does"
    );
    Ok(())
}

pub async fn f438_a_group_at_its_limit_is_not_claimed_for<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let admit_limited = || async {
        let call = limited(&create, backend.now().await?, 1);
        backend.admit(call.clone()).await?;
        Ok::<_, ConformanceError>(call)
    };
    let first = admit_limited().await?;
    claimed(combined(backend, &first, &r, "claim-1").await?)?;
    let second = admit_limited().await?;

    let (_, because) = only_dispatched(combined(backend, &second, &r, "claim-2").await?)?;

    assert_eq!(
        because,
        NotClaimed::GroupAtLimit,
        "the group runs its one attempt already, which the step counts as a claim does"
    );
    assert_eq!(state_of(backend, &second.call_id).await?, CallState::Queued);
    Ok(())
}

pub async fn f439_a_call_does_not_jump_an_older_invocation_the_registration_may_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let older = admitted(backend, &create).await?;
    backend
        .dispatch(&older.call_id, dispatch_to(&r.group, older.deadline()))
        .await?;
    let newer = admitted(backend, &create).await?;

    let (transition, because) = only_dispatched(combined(backend, &newer, &r, "claim-1").await?)?;

    assert_eq!(because, NotClaimed::OlderInvocationWaits);
    assert!(matches!(transition, Transition::Applied(_)));
    let claimed_in_order = backend
        .claim_invocations(super::samples::claim_request(&r, "plain-claim", 2))
        .await?;
    assert_eq!(
        claimed_in_order
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![
            unicast_attempt(older.call_id, 1),
            unicast_attempt(newer.call_id, 1)
        ],
        "the claim path takes the older one first, then the one the step only queued"
    );

    let other_group = responder(backend, "s2", "other", std::slice::from_ref(&create), 5).await?;
    let in_unassigned = admitted(backend, &create).await?;
    backend
        .dispatch(
            &in_unassigned.call_id,
            crate::types::DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: super::samples::attempt_span_id(),
                },
                ..dispatch_to(&other_group.group, in_unassigned.deadline())
            },
        )
        .await?;
    let behind_it = admitted(backend, &create).await?;
    let (_, because) =
        only_dispatched(combined(backend, &behind_it, &other_group, "claim-2").await?)?;
    assert_eq!(
        because,
        NotClaimed::OlderInvocationWaits,
        "an older invocation in the unassigned queue the group may claim from counts too"
    );
    Ok(())
}

pub async fn f440_an_older_invocation_the_registration_may_not_claim_does_not_hold_the_step<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let avoiding = admitted(backend, &create).await?;
    backend
        .dispatch(
            &avoiding.call_id,
            crate::types::DispatchSpec {
                avoid_session: Some(r.session_id.clone()),
                ..dispatch_to(&r.group, avoiding.deadline())
            },
        )
        .await?;
    let for_another_group = admitted(backend, &create).await?;
    backend
        .dispatch(
            &for_another_group.call_id,
            crate::types::DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: Some(vec![group("elsewhere")]),
                    span_id: super::samples::attempt_span_id(),
                },
                ..dispatch_to(&r.group, for_another_group.deadline())
            },
        )
        .await?;
    let call = admitted(backend, &create).await?;

    let invocation = claimed(combined(backend, &call, &r, "claim-1").await?)?;

    assert_eq!(
        invocation.attempt_ref,
        unicast_attempt(call.call_id, 1),
        "an older invocation that avoids this Session, and one that only another group may claim, wait for others"
    );
    Ok(())
}

pub async fn f441_a_call_the_registration_is_kept_from_is_only_dispatched<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let avoiding = admitted(backend, &create).await?;
    let (_, because) = only_dispatched(
        backend
            .dispatch_and_claim(
                &avoiding.call_id,
                crate::types::DispatchSpec {
                    avoid_session: Some(r.session_id.clone()),
                    ..dispatch_to(&r.group, avoiding.deadline())
                },
                local_claim(&r, "claim-1"),
            )
            .await?,
    )?;
    assert_eq!(
        because,
        NotClaimed::KeptFromTheRegistration,
        "the previous attempt's Session may not claim it for a second"
    );

    let preferring = admitted(backend, &create).await?;
    let spec = crate::types::DispatchSpec {
        prefer: Some(InstancePreference {
            labels: [("zone".to_owned(), "b".to_owned())].into(),
            wait: Duration::from_secs(10),
        }),
        ..dispatch_to(&r.group, preferring.deadline())
    };
    let (_, because) = only_dispatched(
        backend
            .dispatch_and_claim(&preferring.call_id, spec, local_claim(&r, "claim-2"))
            .await?,
    )?;
    assert_eq!(
        because,
        NotClaimed::KeptFromTheRegistration,
        "a registration without the preferred labels is kept from the call for the wait"
    );
    let matching = admitted(backend, &create).await?;
    let spec = crate::types::DispatchSpec {
        prefer: Some(InstancePreference {
            labels: [("zone".to_owned(), "a".to_owned())].into(),
            wait: Duration::from_secs(10),
        }),
        ..dispatch_to(&r.group, matching.deadline())
    };
    let older_in_queue = backend
        .claim_invocations(super::samples::claim_request(&r, "drain", 10))
        .await?;
    assert_eq!(
        older_in_queue.invocations.len(),
        0,
        "the two kept calls wait"
    );
    claimed(
        backend
            .dispatch_and_claim(&matching.call_id, spec, local_claim(&r, "claim-3"))
            .await?,
    )?;
    Ok(())
}

/// A call that is a Broadcast, admitted, is refused by the step whatever group it is dispatched to.
async fn refuse_a_broadcast_call<B: Backend>(
    backend: &FaultyBackend<B>,
    r: &Registration,
    create: &OpId,
) -> Result<(), ConformanceError> {
    let mut broadcast = new_call(create, backend.now().await?);
    if let Some(policy) = broadcast.record.policy.as_mut() {
        policy.dispatch = ostrel_gateway_proto::ostrel::Dispatch::Broadcast.into();
    }
    backend.admit(broadcast.clone()).await?;
    let refused = backend
        .dispatch_and_claim(
            &broadcast.call_id,
            dispatch_to(&r.group, broadcast.deadline()),
            local_claim(r, "claim-4"),
        )
        .await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "a call that is a Broadcast is invalid whatever it is dispatched to: {refused:?}"
    );
    assert_eq!(
        state_of(backend, &broadcast.call_id).await?,
        CallState::Admitted,
        "and the Broadcast call was not written to"
    );
    Ok(())
}

pub async fn f442_a_step_that_cannot_be_meant_is_invalid_and_writes_nothing<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 3).await?;
    let call = admitted(backend, &create).await?;
    let to_every_group = crate::types::DispatchSpec {
        target: Target::Broadcast {
            branches: vec![crate::types::BranchTarget {
                group: r.group.clone(),
                span_id: super::samples::span_id("broadcast"),
            }],
        },
        collect: Some(crate::types::CollectRule::All),
        ..dispatch_to(&r.group, call.deadline())
    };
    let to_the_unassigned_queue = crate::types::DispatchSpec {
        target: Target::Unassigned {
            allowed_groups: None,
            span_id: super::samples::attempt_span_id(),
        },
        ..dispatch_to(&r.group, call.deadline())
    };
    let to_another_group = dispatch_to(&group("another"), call.deadline());
    let beyond_range = crate::types::DispatchSpec {
        queue_expires_at: Ts::try_from(MAX_BACKEND_TIME_MICROS + 1).map_err(
            |_unrepresentable| ConformanceError::Setup {
                what: "an instant beyond Backend time is representable",
            },
        )?,
        ..dispatch_to(&r.group, call.deadline())
    };
    for (what, spec) in [
        ("a Broadcast", to_every_group),
        ("the unassigned queue", to_the_unassigned_queue),
        ("a group that is not the registration's", to_another_group),
        ("a queue expiry beyond Backend time", beyond_range),
    ] {
        let refused = backend
            .dispatch_and_claim(&call.call_id, spec, local_claim(&r, "claim-1"))
            .await;
        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {refused:?}"
        );
    }
    let mut zero_lease = local_claim(&r, "claim-2");
    zero_lease.lease_ttl = Duration::ZERO;
    let refused = backend
        .dispatch_and_claim(
            &call.call_id,
            dispatch_to(&r.group, call.deadline()),
            zero_lease,
        )
        .await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "a lease of no time is invalid: {refused:?}"
    );
    refuse_a_broadcast_call(backend, &r, &create).await?;
    assert_eq!(
        state_of(backend, &call.call_id).await?,
        CallState::Admitted,
        "and nothing was written by any of them"
    );
    let another_op = admitted(backend, &amend()).await?;
    let refused = backend
        .dispatch_and_claim(
            &another_op.call_id,
            dispatch_to(&r.group, another_op.deadline()),
            local_claim(&r, "claim-3"),
        )
        .await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "an op the registration does not serve is invalid: {refused:?}"
    );
    assert_eq!(
        state_of(backend, &another_op.call_id).await?,
        CallState::Admitted,
        "and the call of that op was not written to"
    );
    Ok(())
}

pub async fn f443_parallel_steps_for_one_group_hold_its_limit_exactly<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const STEPS: usize = 20;
    const LIMIT: u32 = 3;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 50).await?;
    let mut calls = Vec::new();
    for _ in 0..STEPS {
        let call = limited(&create, backend.now().await?, LIMIT);
        backend.admit(call.clone()).await?;
        calls.push(call);
    }

    let outcomes = concurrently(
        calls
            .iter()
            .enumerate()
            .map(|(number, call)| {
                backend.dispatch_and_claim(
                    &call.call_id,
                    dispatch_to(&r.group, call.deadline()),
                    local_claim(&r, &format!("claim-{number}")),
                )
            })
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;

    let claimed_count = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, DispatchedClaim::Claimed { .. }))
        .count();
    let at_limit = outcomes
        .iter()
        .filter(|outcome| {
            matches!(
                outcome,
                DispatchedClaim::Dispatched {
                    because: NotClaimed::GroupAtLimit,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        (claimed_count, at_limit),
        (3, STEPS - 3),
        "exactly the limit is claimed whatever the order, and every other step only dispatched, held by the limit"
    );
    Ok(())
}
