//! `dispatch_and_claim`: the rules the first rows leave open. What it holds back for, in which order, which calls
//! it takes for the same registration as a claim does, and how it answers a step that is sent again.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::{NodeId, Ts};

use super::scenarios::CLAIM_TTL;

use super::dedup::concurrently;
use super::dispatch_and_claim::{
    admitted, claimed, combined, only_dispatched, responder, state_of,
};
use super::group_concurrency::{amend, finish, limited, place};
use super::samples::{
    attempt_span_id, claim_request, dispatch_to, group, later, local_claim, registration, session,
    unicast_attempt,
};
use super::scenarios::GROUP as GROUP_NAME;
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{
    CallState, ClaimContinuation, ClaimId, DispatchSpec, DispatchedClaim, ExpiryKind,
    ExpirySubject, InstancePreference, MAX_BACKEND_TIME_MICROS, Made, NewCall, NotClaimed,
    Registration, Target, Transition,
};
use crate::{Backend, BackendError, CLAIM_PASS_BOUND, CLAIM_REPLAY_WINDOW};

fn is_applied_from(transition: &Transition, left: CallState) -> bool {
    matches!(transition, Transition::Applied(moved)
        if (moved.call.left, moved.call.entered) == (left, CallState::Queued))
}

fn prefers_zone(zone: &str, call: &NewCall, r: &Registration) -> DispatchSpec {
    DispatchSpec {
        prefer: Some(InstancePreference {
            labels: [("zone".to_owned(), zone.to_owned())].into(),
            wait: Duration::from_secs(10),
        }),
        ..dispatch_to(&r.group, call.deadline())
    }
}

async fn queued_depth<B: Backend>(backend: &FaultyBackend<B>) -> Result<u64, ConformanceError> {
    Ok(backend.cluster_counts().await?.queue_depth.values().sum())
}

pub async fn f444_an_older_invocation_of_any_op_the_registration_serves_holds_the_step<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (placing, amending) = (place(), amend());
    let both = responder(
        backend,
        "s1",
        GROUP_NAME,
        &[placing.clone(), amending.clone()],
        5,
    )
    .await?;
    let only_placing =
        responder(backend, "s2", GROUP_NAME, std::slice::from_ref(&placing), 5).await?;
    let older = admitted(backend, &amending).await?;
    backend
        .dispatch(&older.call_id, dispatch_to(&both.group, older.deadline()))
        .await?;

    let first = admitted(backend, &placing).await?;
    claimed(combined(backend, &first, &only_placing, "claim-1").await?)?;
    let second = admitted(backend, &placing).await?;
    let (transition, because) =
        only_dispatched(combined(backend, &second, &both, "claim-2").await?)?;

    assert!(
        is_applied_from(&transition, CallState::Admitted),
        "the call is queued as a plain dispatch queues it: {transition:?}"
    );
    assert_eq!(
        because,
        NotClaimed::OlderInvocationWaits,
        "a registration of both ops would claim the older invocation of the other op first; one that does not serve it is not held by it"
    );
    let taken = backend
        .claim_invocations(claim_request(&both, "plain-claim", 1))
        .await?;
    assert_eq!(
        taken
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(older.call_id, 1)],
        "and the claim path does take the older one first"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let both = responder(
        backend,
        "s1",
        GROUP_NAME,
        &[placing.clone(), amending.clone()],
        5,
    )
    .await?;
    let in_unassigned = admitted(backend, &amending).await?;
    backend
        .dispatch(
            &in_unassigned.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: attempt_span_id(),
                },
                ..dispatch_to(&both.group, in_unassigned.deadline())
            },
        )
        .await?;
    let behind_it = admitted(backend, &placing).await?;
    let (_, because) = only_dispatched(combined(backend, &behind_it, &both, "claim-3").await?)?;
    assert_eq!(
        because,
        NotClaimed::OlderInvocationWaits,
        "an older invocation of the other op in the unassigned queue holds the step as well"
    );
    let taken = backend
        .claim_invocations(claim_request(&both, "plain-claim-2", 1))
        .await?;
    assert_eq!(
        taken
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(in_unassigned.call_id, 1)],
        "and the claim path does take it first"
    );
    Ok(())
}

pub async fn f445_an_older_invocation_that_is_held_back_by_labels_a_full_group_or_its_expiry_does_not_hold_the_step<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 10).await?;

    let preferring = admitted(backend, &create).await?;
    backend
        .dispatch(&preferring.call_id, prefers_zone("b", &preferring, &r))
        .await?;
    let call = admitted(backend, &create).await?;
    let invocation = claimed(combined(backend, &call, &r, "claim-1").await?)?;
    assert_eq!(
        invocation.attempt_ref,
        unicast_attempt(call.call_id, 1),
        "an older invocation that prefers labels the registration lacks waits for its preference, not for the step"
    );
    finish(backend, &invocation.attempt_ref).await?;

    let running = limited(&create, backend.now().await?, 1);
    backend.admit(running.clone()).await?;
    claimed(combined(backend, &running, &r, "claim-2").await?)?;
    let full = limited(&create, backend.now().await?, 1);
    backend.admit(full.clone()).await?;
    backend
        .dispatch(&full.call_id, dispatch_to(&r.group, full.deadline()))
        .await?;
    let call = admitted(backend, &create).await?;
    let invocation = claimed(combined(backend, &call, &r, "claim-3").await?)?;
    assert_eq!(
        invocation.attempt_ref,
        unicast_attempt(call.call_id, 1),
        "an older invocation whose own call has no room in the group does not hold a call that has"
    );

    let expiring = admitted(backend, &create).await?;
    let expires_at = later(backend.now().await?, Duration::from_secs(5));
    backend
        .dispatch(&expiring.call_id, dispatch_to(&r.group, expires_at))
        .await?;
    fixture.clock().advance(Duration::from_secs(6))?;
    let call = admitted(backend, &create).await?;
    let invocation = claimed(combined(backend, &call, &r, "claim-4").await?)?;
    assert_eq!(
        invocation.attempt_ref,
        unicast_attempt(call.call_id, 1),
        "an older invocation whose queue expiry has come stays for its Queue reaper and holds nobody"
    );
    Ok(())
}

pub async fn f446_a_call_whose_queue_expiry_has_come_is_only_dispatched_and_left_to_the_queue_reaper<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let call = admitted(backend, &create).await?;
    let now = backend.now().await?;

    let (transition, because) = only_dispatched(
        backend
            .dispatch_and_claim(
                &call.call_id,
                dispatch_to(&r.group, now),
                local_claim(&r, "claim-1"),
            )
            .await?,
    )?;

    assert!(
        is_applied_from(&transition, CallState::Admitted),
        "queued as a plain dispatch queues it: {transition:?}"
    );
    assert_eq!(because, NotClaimed::QueueExpired);
    let taken = backend
        .claim_invocations(claim_request(&r, "plain-claim", 5))
        .await?;
    assert_eq!(
        taken.invocations,
        Vec::new(),
        "a claim does not take it either: it stays queued for its Queue reaper"
    );
    assert_eq!(state_of(backend, &call.call_id).await?, CallState::Queued);
    let due = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 100, CLAIM_TTL)
        .await?;
    assert_eq!(
        due.iter()
            .map(|entry| entry.subject().clone())
            .collect::<Vec<_>>(),
        vec![ExpirySubject::Attempt(unicast_attempt(call.call_id, 1))],
        "and the Queue reaper is handed the call"
    );

    let still_open = admitted(backend, &create).await?;
    let one_microsecond = later(backend.now().await?, Duration::from_micros(1));
    claimed(
        backend
            .dispatch_and_claim(
                &still_open.call_id,
                dispatch_to(&r.group, one_microsecond),
                local_claim(&r, "claim-2"),
            )
            .await?,
    )?;
    Ok(())
}

async fn misused<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    target: &str,
    by: &Registration,
    claim_id: &str,
    what: &str,
) -> Result<(), ConformanceError> {
    let refused = backend
        .dispatch_and_claim(
            &call.call_id,
            dispatch_to(&group(target), call.deadline()),
            local_claim(by, claim_id),
        )
        .await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{what} is invalid: {refused:?}"
    );
    Ok(())
}

pub async fn f447_a_group_or_an_op_the_registration_does_not_have_is_invalid_whatever_the_call_or_the_registration_is_in<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (placing, amending) = (place(), amend());
    let elsewhere = responder(
        backend,
        "s1",
        "elsewhere",
        std::slice::from_ref(&placing),
        5,
    )
    .await?;
    let narrow = responder(
        backend,
        "s2",
        GROUP_NAME,
        std::slice::from_ref(&amending),
        5,
    )
    .await?;
    let waiting = admitted(backend, &placing).await?;
    let until = later(backend.now().await?, Duration::from_secs(20));
    backend.wait_one(&waiting.call_id, until, None).await?;

    misused(
        backend,
        &waiting,
        GROUP_NAME,
        &elsewhere,
        "claim-1",
        "a waiting call for another group's registration",
    )
    .await?;
    misused(
        backend,
        &waiting,
        GROUP_NAME,
        &narrow,
        "claim-2",
        "a waiting call of an op the registration does not serve",
    )
    .await?;
    assert_eq!(
        state_of(backend, &waiting.call_id).await?,
        CallState::Waiting,
        "which left the waiting call waiting"
    );

    let admitted_call = admitted(backend, &placing).await?;
    let held_by_another_session = Registration {
        session_id: session("intruder"),
        ..elsewhere.clone()
    };
    misused(
        backend,
        &admitted_call,
        GROUP_NAME,
        &held_by_another_session,
        "claim-3",
        "a registration held by another Session, of another group",
    )
    .await?;
    assert_eq!(
        state_of(backend, &admitted_call.call_id).await?,
        CallState::Admitted
    );
    assert_eq!(
        queued_depth(backend).await?,
        0,
        "none of them queued anything"
    );

    let lapsing = responder(
        backend,
        "s3",
        "lapse-group",
        std::slice::from_ref(&placing),
        5,
    )
    .await?;
    fixture.clock().advance(Duration::from_secs(31))?;
    let late = admitted(backend, &placing).await?;
    misused(
        backend,
        &late,
        GROUP_NAME,
        &lapsing,
        "claim-4",
        "a registration whose lease ended, of another group",
    )
    .await?;
    assert_eq!(state_of(backend, &late.call_id).await?, CallState::Admitted);
    assert_eq!(queued_depth(backend).await?, 0);

    a_call_in_any_state_is_refused_for_a_registration_that_is_not_its_own(
        backend, &placing, &elsewhere, &narrow,
    )
    .await?;
    a_registration_the_backend_no_longer_holds_cannot_be_checked(backend, &placing).await
}

/// A queued, a running and a completed call, each misdirected by a registration of another group and by one
/// that does not serve its op.
async fn a_call_in_any_state_is_refused_for_a_registration_that_is_not_its_own<B: Backend>(
    backend: &FaultyBackend<B>,
    placing: &OpId,
    elsewhere: &Registration,
    narrow: &Registration,
) -> Result<(), ConformanceError> {
    let serving = responder(backend, "s4", GROUP_NAME, std::slice::from_ref(placing), 9).await?;
    let running = admitted(backend, placing).await?;
    backend
        .dispatch(
            &running.call_id,
            dispatch_to(&serving.group, running.deadline()),
        )
        .await?;
    let taken = backend
        .claim_invocations(claim_request(&serving, "claim-run", 1))
        .await?;
    assert_eq!(
        taken.invocations.len(),
        1,
        "the registration claims the call"
    );
    let finished = admitted(backend, placing).await?;
    backend
        .dispatch(
            &finished.call_id,
            dispatch_to(&serving.group, finished.deadline()),
        )
        .await?;
    let taken = backend
        .claim_invocations(claim_request(&serving, "claim-finish", 1))
        .await?;
    let [attempt] = taken.invocations.as_slice() else {
        return Err(ConformanceError::Setup {
            what: "the registration claims the second call",
        });
    };
    finish(backend, &attempt.attempt_ref).await?;
    let queued = admitted(backend, placing).await?;
    backend
        .dispatch(
            &queued.call_id,
            dispatch_to(&serving.group, queued.deadline()),
        )
        .await?;
    for (state, call) in [
        (CallState::Queued, &queued),
        (CallState::Running, &running),
        (CallState::Completed, &finished),
    ] {
        misused(
            backend,
            call,
            GROUP_NAME,
            elsewhere,
            &format!("claim-group-{state:?}"),
            &format!("a {state:?} call for another group's registration"),
        )
        .await?;
        misused(
            backend,
            call,
            GROUP_NAME,
            narrow,
            &format!("claim-op-{state:?}"),
            &format!("a {state:?} call of an op the registration does not serve"),
        )
        .await?;
        assert_eq!(
            state_of(backend, &call.call_id).await?,
            state,
            "which left the call as it was"
        );
    }
    Ok(())
}

/// A registration that was deregistered is not the one the step is checked against: the call is dispatched as it is.
async fn a_registration_the_backend_no_longer_holds_cannot_be_checked<B: Backend>(
    backend: &FaultyBackend<B>,
    placing: &OpId,
) -> Result<(), ConformanceError> {
    let leaving = responder(backend, "s5", "leaving", std::slice::from_ref(placing), 5).await?;
    backend.deregister(&leaving.reg_id).await?;
    let after = admitted(backend, placing).await?;
    let (transition, because) = only_dispatched(
        backend
            .dispatch_and_claim(
                &after.call_id,
                dispatch_to(&group(GROUP_NAME), after.deadline()),
                local_claim(&leaving, "claim-gone"),
            )
            .await?,
    )?;
    assert!(
        is_applied_from(&transition, CallState::Admitted),
        "a registration the Backend no longer holds cannot be checked: the call is dispatched as it is: {transition:?}"
    );
    assert_eq!(because, NotClaimed::RegistrationNotLive);
    Ok(())
}

pub async fn f448_a_claim_id_used_by_claim_invocations_or_by_the_step_is_a_conflict_for_the_other<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 9).await?;
    let queued = admitted(backend, &create).await?;
    backend
        .dispatch(&queued.call_id, dispatch_to(&r.group, queued.deadline()))
        .await?;
    let by_claim = backend
        .claim_invocations(claim_request(&r, "shared-1", 1))
        .await?;
    assert_eq!(by_claim.invocations.len(), 1);

    let call = admitted(backend, &create).await?;
    let refused = backend
        .dispatch_and_claim(
            &call.call_id,
            dispatch_to(&r.group, call.deadline()),
            local_claim(&r, "shared-1"),
        )
        .await;
    assert!(
        matches!(refused, Err(BackendError::Conflict { .. })),
        "a claim id that claim_invocations used is a conflict for the step: {refused:?}"
    );
    assert_eq!(
        state_of(backend, &call.call_id).await?,
        CallState::Admitted,
        "which wrote nothing"
    );

    claimed(combined(backend, &call, &r, "shared-2").await?)?;
    let refused = backend
        .claim_invocations(claim_request(&r, "shared-2", 1))
        .await;
    assert!(
        matches!(refused, Err(BackendError::Conflict { .. })),
        "and one the step used is a conflict for claim_invocations: {refused:?}"
    );
    Ok(())
}

pub async fn f449_a_step_that_is_sent_again_is_validated_before_it_is_recognised<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let call = admitted(backend, &create).await?;
    claimed(combined(backend, &call, &r, "claim-1").await?)?;
    let beyond_range = DispatchSpec {
        queue_expires_at: Ts::try_from(MAX_BACKEND_TIME_MICROS + 1).map_err(
            |_unrepresentable| ConformanceError::Setup {
                what: "an instant beyond Backend time is representable",
            },
        )?,
        ..dispatch_to(&r.group, call.deadline())
    };
    let no_wait = DispatchSpec {
        prefer: Some(InstancePreference {
            labels: [("zone".to_owned(), "a".to_owned())].into(),
            wait: Duration::ZERO,
        }),
        ..dispatch_to(&r.group, call.deadline())
    };
    for (what, spec) in [
        ("a queue expiry beyond Backend time", beyond_range),
        ("a preference wait of no time", no_wait),
    ] {
        let refused = backend
            .dispatch_and_claim(&call.call_id, spec, local_claim(&r, "claim-1"))
            .await;
        assert!(
            matches!(refused, Err(BackendError::Invalid { .. })),
            "{what} is invalid also as a repeat of a claimed step: {refused:?}"
        );
    }
    let mut zero_lease = local_claim(&r, "claim-1");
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
        "and so is a lease of no time: {refused:?}"
    );
    Ok(())
}

pub async fn f450_a_step_sent_again_after_its_attempt_completed_answers_the_claim_without_an_outcome<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    let call = admitted(backend, &create).await?;
    let first = claimed(combined(backend, &call, &r, "claim-1").await?)?;
    finish(backend, &first.attempt_ref).await?;

    let again = combined(backend, &call, &r, "claim-1").await?;

    let DispatchedClaim::Claimed { moved, invocation } = again else {
        return Err(ConformanceError::Setup {
            what: "a repeat after the attempt completed is answered as the step was",
        });
    };
    assert_eq!(invocation.attempt_ref, first.attempt_ref);
    assert_eq!(moved.made, Made::Replay);
    assert_eq!(
        moved.call.outcome, None,
        "the outcome of the call travels the result path, never the claim's answer"
    );
    Ok(())
}

pub async fn f451_a_step_sent_again_is_answered_by_what_it_did_and_a_degrade_is_not_remembered<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let stale = (Transition::Stale, NotClaimed::CallNotAdmitted);

    let none = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 0).await?;
    let first = admitted(backend, &create).await?;
    let (_, because) = only_dispatched(combined(backend, &first, &none, "degrade-1").await?)?;
    assert_eq!(because, NotClaimed::NoCredits);
    assert_eq!(
        only_dispatched(combined(backend, &first, &none, "degrade-1").await?)?,
        stale,
        "the repeat of a degrade is the plain dispatch's own: stale, the call being queued already"
    );
    backend
        .renew(
            &none.session_id,
            &[crate::types::RegRenewal {
                reg_id: none.reg_id,
                advertised_credits: 3,
            }],
        )
        .await?;
    let second = admitted(backend, &create).await?;
    let (_, because) = only_dispatched(combined(backend, &second, &none, "degrade-1").await?)?;
    assert_eq!(
        because,
        NotClaimed::OlderInvocationWaits,
        "the claim id of a degrade is free for another call: the degrade was not remembered, and the first call now waits"
    );

    let other = responder(backend, "s2", "other", std::slice::from_ref(&create), 4).await?;
    let third = admitted(backend, &create).await?;
    let one = claimed(combined(backend, &third, &other, "claim-1").await?)?;
    fixture.clock().advance(Duration::from_secs(1))?;
    for _ in 0..2 {
        let repeat = combined(backend, &third, &other, "claim-1").await?;
        let DispatchedClaim::Claimed { moved, invocation } = repeat else {
            return Err(ConformanceError::Setup {
                what: "a repeat of a claimed step is answered as the step was, any number of times",
            });
        };
        assert_eq!((moved.made, invocation), (Made::Replay, one.clone()));
    }

    let free = |counts: crate::types::ClusterCounts| {
        counts
            .free_credits
            .get(&(create.clone(), other.group.clone()))
            .copied()
    };
    assert_eq!(
        free(backend.cluster_counts().await?),
        Some(3),
        "the credit was used once"
    );

    fixture.clock().advance(
        CLAIM_REPLAY_WINDOW.saturating_sub(Duration::from_secs(1) + Duration::from_micros(1)),
    )?;
    assert!(
        matches!(
            combined(backend, &third, &other, "claim-1").await?,
            DispatchedClaim::Claimed { moved, .. } if moved.made == Made::Replay
        ),
        "a microsecond before the window ends it is still a repeat"
    );
    fixture.clock().advance(Duration::from_micros(1))?;
    assert_eq!(
        only_dispatched(combined(backend, &third, &other, "claim-1").await?)?,
        stale,
        "when the window has ended it is a step of its own, which finds the call running or gone"
    );
    Ok(())
}

pub async fn f452_a_step_sent_twice_at_once_claims_once_and_a_lost_reply_is_answered_by_the_repeat<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = place();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 4).await?;
    let call = admitted(backend, &create).await?;

    let answers = concurrently(vec![
        combined(backend, &call, &r, "claim-1"),
        combined(backend, &call, &r, "claim-1"),
    ])
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;

    let mut made = Vec::new();
    let mut invocations = Vec::new();
    for answer in answers {
        let DispatchedClaim::Claimed { moved, invocation } = answer else {
            return Err(ConformanceError::Setup {
                what: "both of two identical parallel steps are answered as claimed",
            });
        };
        made.push(format!("{:?}", moved.made));
        invocations.push(invocation);
    }
    made.sort();
    assert_eq!(
        made,
        vec!["New".to_owned(), "Replay".to_owned()],
        "whichever ran first made the claim and the other found it made"
    );
    let [first, second] = invocations.as_slice() else {
        return Err(ConformanceError::Setup {
            what: "two answers were made",
        });
    };
    assert_eq!(first, second);
    let free = backend
        .cluster_counts()
        .await?
        .free_credits
        .get(&(create.clone(), r.group.clone()))
        .copied();
    assert_eq!(free, Some(3), "and one credit is used");

    let lost = admitted(backend, &create).await?;
    fixture.faults().duplicate(1);
    let answer = claimed(combined(backend, &lost, &r, "claim-2").await?)?;
    assert_eq!(answer.attempt_ref, unicast_attempt(lost.call_id, 1));
    let free = backend
        .cluster_counts()
        .await?
        .free_credits
        .get(&(create.clone(), r.group.clone()))
        .copied();
    assert_eq!(
        free,
        Some(2),
        "a step executed twice, as after a lost reply, used one credit and made one attempt"
    );
    Ok(())
}

/// One pair of conditions that both hold, and the reason the step gives.
enum Pair {
    NotAdmittedBeforeNotLive,
    NotLiveBeforeNoCredits,
    NoCreditsBeforeAtLimit,
    AtLimitBeforeQueueExpired,
    QueueExpiredBeforeKept,
    KeptBeforeOlderWaits,
}

impl Pair {
    const ALL: [Self; 6] = [
        Self::NotAdmittedBeforeNotLive,
        Self::NotLiveBeforeNoCredits,
        Self::NoCreditsBeforeAtLimit,
        Self::AtLimitBeforeQueueExpired,
        Self::QueueExpiredBeforeKept,
        Self::KeptBeforeOlderWaits,
    ];

    fn wins(&self) -> NotClaimed {
        match self {
            Self::NotAdmittedBeforeNotLive => NotClaimed::CallNotAdmitted,
            Self::NotLiveBeforeNoCredits => NotClaimed::RegistrationNotLive,
            Self::NoCreditsBeforeAtLimit => NotClaimed::NoCredits,
            Self::AtLimitBeforeQueueExpired => NotClaimed::GroupAtLimit,
            Self::QueueExpiredBeforeKept => NotClaimed::QueueExpired,
            Self::KeptBeforeOlderWaits => NotClaimed::KeptFromTheRegistration,
        }
    }

    async fn answer<F: BackendFactory>(&self, factory: &F) -> Result<NotClaimed, ConformanceError> {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let create = place();
        let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
        let none = responder(backend, "s2", GROUP_NAME, std::slice::from_ref(&create), 0).await?;
        let now = backend.now().await?;
        let call = limited(&create, now, 1);
        backend.admit(call.clone()).await?;
        let to_group = dispatch_to(&r.group, call.deadline());
        let at_limit = async {
            let running = limited(&create, now, 1);
            backend.admit(running.clone()).await?;
            claimed(combined(backend, &running, &r, "running").await?)?;
            Ok::<(), ConformanceError>(())
        };
        let (spec, by) = match self {
            Self::NotAdmittedBeforeNotLive => {
                let until = later(now, Duration::from_secs(20));
                backend.wait_one(&call.call_id, until, None).await?;
                let unknown = registration(
                    &session("s9"),
                    NodeId::generate(),
                    &group(GROUP_NAME),
                    std::slice::from_ref(&create),
                );
                (to_group, unknown)
            }
            Self::NotLiveBeforeNoCredits => {
                let wrong_session = Registration {
                    session_id: session("another-session"),
                    ..none.clone()
                };
                (to_group, wrong_session)
            }
            Self::NoCreditsBeforeAtLimit => {
                at_limit.await?;
                (to_group, none)
            }
            Self::AtLimitBeforeQueueExpired => {
                at_limit.await?;
                let spec = DispatchSpec {
                    queue_expires_at: now,
                    ..to_group
                };
                (spec, r.clone())
            }
            Self::QueueExpiredBeforeKept => {
                let spec = DispatchSpec {
                    queue_expires_at: now,
                    avoid_session: Some(r.session_id.clone()),
                    ..to_group
                };
                (spec, r.clone())
            }
            Self::KeptBeforeOlderWaits => {
                let older = admitted(backend, &create).await?;
                backend
                    .dispatch(&older.call_id, dispatch_to(&r.group, older.deadline()))
                    .await?;
                let spec = DispatchSpec {
                    avoid_session: Some(r.session_id.clone()),
                    ..to_group
                };
                (spec, r.clone())
            }
        };
        let (_, because) = only_dispatched(
            backend
                .dispatch_and_claim(&call.call_id, spec, local_claim(&by, "claim-1"))
                .await?,
        )?;
        Ok(because)
    }
}

pub async fn f453_when_two_refusals_hold_the_earlier_one_in_the_documented_order_is_the_answer<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for pair in Pair::ALL {
        assert_eq!(
            pair.answer(factory).await?,
            pair.wins(),
            "of two refusals that hold, the earlier in the documented order answers"
        );
    }
    Ok(())
}

async fn kept_from_by<B: Backend>(
    backend: &FaultyBackend<B>,
    r: &Registration,
    how_many: u32,
) -> Result<(), ConformanceError> {
    let create = place();
    for _ in 0..how_many {
        let call = admitted(backend, &create).await?;
        backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    avoid_session: Some(r.session_id.clone()),
                    ..dispatch_to(&r.group, call.deadline())
                },
            )
            .await?;
    }
    Ok(())
}

pub async fn f454_a_check_that_reaches_the_pass_bound_only_dispatches_and_loses_no_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = place();
    let bound = CLAIM_PASS_BOUND;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    kept_from_by(backend, &r, bound).await?;
    let call = admitted(backend, &create).await?;
    claimed(combined(backend, &call, &r, "claim-1").await?)?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let r = responder(backend, "s1", GROUP_NAME, std::slice::from_ref(&create), 5).await?;
    kept_from_by(backend, &r, bound + 1).await?;
    let call = admitted(backend, &create).await?;
    let (transition, because) = only_dispatched(combined(backend, &call, &r, "claim-1").await?)?;
    assert!(is_applied_from(&transition, CallState::Admitted));
    assert_eq!(
        because,
        NotClaimed::OlderInvocationWaits,
        "behind more entries than a claim passes over it cannot be shown that none may be claimed; exactly the bound can"
    );
    assert_eq!(state_of(backend, &call.call_id).await?, CallState::Queued);
    let mut continuation: Option<ClaimContinuation> = None;
    let mut taken = Vec::new();
    for round in 0..3 {
        let mut request = claim_request(&r, &format!("drain-{round}"), 1);
        request.continuation = continuation.take();
        let answer = backend.claim_invocations(request).await?;
        taken.extend(answer.invocations);
        continuation = answer.continuation;
        if !taken.is_empty() {
            break;
        }
    }
    assert_eq!(
        taken
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(call.call_id, 1)],
        "the claim path, with its continuation, reaches the call the step queued"
    );
    Ok(())
}
