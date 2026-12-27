use crate::conformance::samples::SampleDeadline as _;
use std::collections::BTreeSet;
use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{AttemptRef, Branch, CallId, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_values::{NodeId, Ts};

use super::events::next_event;
use super::samples::{
    ATTEMPT_LEASE_TTL, LEASE_TTL, attempt_span_id, claim_request, dispatch_to, earlier, group,
    later, new_call, op, registration, rev, session, subjects, unicast_attempt,
};
use super::scenarios::queued_call;
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    AttemptRecord, CallState, Channel, ClaimId, ClaimRequest, Claimed, Event, ExpiryKind,
    ExpirySubject, Invocation, NewCall, Next, Registration, Resolve, ResolveReason, ResolveTarget,
    SpanId,
};
use crate::{Backend, BackendError};

const CLAIM_TTL: Duration = Duration::from_secs(30);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn attempt_refs(invocations: &[Invocation]) -> Vec<AttemptRef> {
    invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

fn first_attempts(calls: &[&NewCall]) -> Vec<AttemptRef> {
    calls
        .iter()
        .map(|call| unicast_attempt(call.call_id, 1))
        .collect()
}

fn responder(group_name: &str, ops: &[OpId]) -> Registration {
    registration(&session("s1"), NodeId::generate(), &group(group_name), ops)
}

pub async fn f26_claim_returns_at_most_max_invocations_oldest_first<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let r = responder("default", std::slice::from_ref(&create));
    backend.register(r.clone()).await?;
    let first = queued_call(backend, &create, "default").await?;
    let second = queued_call(backend, &create, "default").await?;
    let third = queued_call(backend, &create, "default").await?;

    let two = backend
        .claim_invocations(claim_request(&r, "claim-1", 2))
        .await?;
    let rest = backend
        .claim_invocations(claim_request(&r, "claim-2", 5))
        .await?;
    let none = backend
        .claim_invocations(claim_request(&r, "claim-3", 5))
        .await?;

    assert_eq!(
        attempt_refs(&two.invocations),
        first_attempts(&[&first, &second]),
        "a claim takes at most `max` invocations, oldest first"
    );
    assert_eq!(
        attempt_refs(&rest.invocations),
        first_attempts(&[&third]),
        "a later claim takes what is left"
    );
    assert_eq!(none, Claimed::default(), "an empty queue yields nothing");
    Ok(())
}

pub async fn f27_claim_takes_from_every_op_of_the_registration_in_turn<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let ship = op("acme.orders.v1.Orders/Ship");
    let r = responder("default", &[create.clone(), ship.clone()]);
    backend.register(r.clone()).await?;
    let create_1 = queued_call(backend, &create, "default").await?;
    let create_2 = queued_call(backend, &create, "default").await?;
    let create_3 = queued_call(backend, &create, "default").await?;
    let ship_1 = queued_call(backend, &ship, "default").await?;

    let first_round = backend
        .claim_invocations(claim_request(&r, "claim-1", 2))
        .await?;
    let second_round = backend
        .claim_invocations(claim_request(&r, "claim-2", 2))
        .await?;

    assert_eq!(
        attempt_refs(&first_round.invocations),
        first_attempts(&[&create_1, &ship_1]),
        "each round takes one invocation per op, oldest head first, so a busy op cannot starve another"
    );
    assert_eq!(
        attempt_refs(&second_round.invocations),
        first_attempts(&[&create_2, &create_3]),
        "once an op's queue is empty, the rounds continue with the others"
    );

    let create_4 = queued_call(backend, &create, "default").await?;
    let create_5 = queued_call(backend, &create, "default").await?;
    let ship_2 = queued_call(backend, &ship, "default").await?;
    let create_6 = queued_call(backend, &create, "default").await?;
    let one_at_a_time = [
        backend
            .claim_invocations(claim_request(&r, "claim-3", 1))
            .await?,
        backend
            .claim_invocations(claim_request(&r, "claim-4", 1))
            .await?,
        backend
            .claim_invocations(claim_request(&r, "claim-5", 1))
            .await?,
        backend
            .claim_invocations(claim_request(&r, "claim-6", 1))
            .await?,
    ];

    assert_eq!(
        one_at_a_time
            .iter()
            .flat_map(|claimed| attempt_refs(&claimed.invocations))
            .collect::<Vec<_>>(),
        first_attempts(&[&create_4, &create_5, &ship_2, &create_6]),
        "claims of one take the oldest head, so every op is served in turn of age"
    );
    Ok(())
}

pub async fn f32_two_claimers_never_get_the_same_invocation<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let one = registration(
        &session("s1"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );
    let other = registration(
        &session("s2"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );
    backend.register(one.clone()).await?;
    backend.register(other.clone()).await?;
    let mut queued = BTreeSet::new();
    for _ in 0..6 {
        queued.insert(queued_call(backend, &create, "default").await?.call_id);
    }

    let (by_one, by_other) = tokio::join!(
        backend.claim_invocations(claim_request(&one, "claim-1", 6)),
        backend.claim_invocations(claim_request(&other, "claim-2", 6)),
    );
    let (by_one, by_other) = (by_one?, by_other?);

    let claimed_by_one: BTreeSet<CallId> = by_one
        .invocations
        .iter()
        .map(|i| i.attempt_ref.call_id)
        .collect();
    let claimed_by_other: BTreeSet<CallId> = by_other
        .invocations
        .iter()
        .map(|i| i.attempt_ref.call_id)
        .collect();
    assert_eq!(
        claimed_by_one.intersection(&claimed_by_other).count(),
        0,
        "no invocation is claimed by both"
    );
    assert_eq!(
        by_one.invocations.len() + by_other.invocations.len(),
        queued.len(),
        "every invocation is claimed exactly once"
    );
    assert_eq!(
        claimed_by_one
            .union(&claimed_by_other)
            .copied()
            .collect::<BTreeSet<_>>(),
        queued,
        "together the claimers took every queued invocation"
    );
    for call_id in &queued {
        assert_eq!(
            backend.call(call_id).await?.map(|record| record
                .branches
                .iter()
                .map(|branch| branch.attempts.len())
                .sum::<usize>()),
            Some(1),
            "each call has exactly one claimed attempt"
        );
    }
    Ok(())
}

#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
pub async fn f33_claim_creates_the_attempt_lease_attempt_timeout_and_progress_entries<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let r = responder("default", std::slice::from_ref(&create));
    backend.register(r.clone()).await?;
    let mut timed = new_call(&create, conformance_start());
    let policy = timed
        .record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot");
    policy.attempt_timeout_ms = Some(20_000);
    policy.progress_interval_ms = Some(10_000);
    let untimed = new_call(&create, conformance_start());
    for call in [&timed, &untimed] {
        backend.admit(call.clone()).await?;
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group("default"), call.deadline()),
            )
            .await?;
    }
    let claimed_at = fixture.clock().advance(Duration::from_secs(1))?;

    let claimed = backend
        .claim_invocations(claim_request(&r, "claim-1", 10))
        .await?;

    let timed_attempt = ExpirySubject::Attempt(unicast_attempt(timed.call_id, 1));
    let untimed_attempt = ExpirySubject::Attempt(unicast_attempt(untimed.call_id, 1));
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.lease_expires_at)
            .collect::<Vec<_>>(),
        vec![later(claimed_at, ATTEMPT_LEASE_TTL); 2],
        "every claimed attempt is leased for the claim's lease ttl"
    );
    let due = async |kind: ExpiryKind, at: Ts| -> Result<_, ConformanceError> {
        fixture.clock().set(at)?;
        Ok(subjects(
            &backend
                .claim_expired(ClaimId::generate(), kind, 10, CLAIM_TTL)
                .await?,
        ))
    };
    let progress_at = later(claimed_at, Duration::from_secs(10));
    let timeout_at = later(claimed_at, Duration::from_secs(20));
    let lease_at = later(claimed_at, ATTEMPT_LEASE_TTL);

    assert_eq!(
        due(ExpiryKind::Progress, earlier(progress_at, ONE_MICROSECOND)).await?,
        Vec::new(),
        "no progress is missed before the progress interval"
    );
    assert_eq!(
        due(ExpiryKind::Progress, progress_at).await?,
        vec![(ExpiryKind::Progress, timed_attempt.clone())],
        "the Progress entry is due a progress interval after the claim, only for a call with one"
    );
    assert_eq!(
        due(
            ExpiryKind::AttemptTimeout,
            earlier(timeout_at, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "the attempt has not timed out before the attempt timeout"
    );
    assert_eq!(
        due(ExpiryKind::AttemptTimeout, timeout_at).await?,
        vec![(ExpiryKind::AttemptTimeout, timed_attempt.clone())],
        "the AttemptTimeout entry is due an attempt timeout after the claim, only for a call with one"
    );
    assert_eq!(
        due(ExpiryKind::AttemptLease, earlier(lease_at, ONE_MICROSECOND)).await?,
        Vec::new(),
        "the lease has not ended before its ttl"
    );
    let mut leases = due(ExpiryKind::AttemptLease, lease_at).await?;
    leases.sort_by_key(|(_, subject)| subject == &untimed_attempt);
    assert_eq!(
        leases,
        vec![
            (ExpiryKind::AttemptLease, timed_attempt),
            (ExpiryKind::AttemptLease, untimed_attempt),
        ],
        "every claimed attempt has an AttemptLease entry at its lease end"
    );
    assert_eq!(
        due(ExpiryKind::Queue, timed.deadline()).await?,
        Vec::new(),
        "claiming removed the invocations' Queue entries"
    );
    Ok(())
}

pub async fn f76_claim_never_hands_out_an_invocation_of_a_terminal_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let r = responder("default", std::slice::from_ref(&create));
    backend.register(r.clone()).await?;
    let short = NewCall {
        timeout: Duration::from_secs(10),
        ..new_call(&create, conformance_start())
    };
    let long = new_call(&create, conformance_start());
    for call in [&short, &long] {
        backend.admit(call.clone()).await?;
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group("default"), long.deadline()),
            )
            .await?;
    }
    fixture.clock().set(short.deadline())?;
    backend
        .resolve(Resolve {
            reason: ResolveReason::Deadline,
            target: ResolveTarget::Call(short.call_id),
            next: Next::Final,
        })
        .await?;

    let claimed = backend
        .claim_invocations(claim_request(&r, "claim-1", 10))
        .await?;

    assert_eq!(
        attempt_refs(&claimed.invocations),
        first_attempts(&[&long]),
        "the invocation of the call that completed while queued is never claimed"
    );
    assert_eq!(
        backend.call(&short.call_id).await?.map(|record| (
            record.state,
            record
                .branches
                .iter()
                .map(|branch| branch.attempts.len())
                .sum::<usize>()
        )),
        Some((CallState::Completed, 0)),
        "the completed call stays completed without an attempt"
    );
    Ok(())
}

pub async fn f80_claim_invocations_replayed_by_claim_id_returns_the_same_invocations<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let r = Registration {
        lease_ttl: REPLAY_WINDOW * 2,
        sdk: None,
        ..responder("default", std::slice::from_ref(&create))
    };
    backend.register(r.clone()).await?;
    let first = queued_call(backend, &create, "default").await?;
    let second = queued_call(backend, &create, "default").await?;
    let third = queued_call(backend, &create, "default").await?;
    let claim = claim_request(&r, "claim-1", 1);

    let claimed = backend.claim_invocations(claim.clone()).await?;
    fixture.clock().set(earlier(
        later(conformance_start(), REPLAY_WINDOW),
        ONE_MICROSECOND,
    ))?;
    let replayed = backend.claim_invocations(claim.clone()).await?;

    assert_eq!(
        attempt_refs(&claimed.invocations),
        first_attempts(&[&first]),
        "the claim takes the oldest"
    );
    assert_eq!(
        replayed, claimed,
        "a replay within 60 s returns the same invocations"
    );
    assert_eq!(
        backend.call(&first.call_id).await?.map(|record| record
            .branches
            .iter()
            .map(|branch| branch.attempts.len())
            .sum::<usize>()),
        Some(1),
        "a replay claims no attempt again"
    );

    fixture.faults().duplicate(1);
    let duplicated = backend
        .claim_invocations(claim_request(&r, "claim-2", 1))
        .await?;
    let next = backend
        .claim_invocations(claim_request(&r, "claim-3", 5))
        .await?;

    assert_eq!(
        attempt_refs(&duplicated.invocations),
        first_attempts(&[&second]),
        "a claim executed twice, as after a lost reply, returns its invocations once"
    );
    assert_eq!(
        attempt_refs(&next.invocations),
        first_attempts(&[&third]),
        "the duplicated claim took nothing more"
    );

    fixture
        .clock()
        .set(later(conformance_start(), REPLAY_WINDOW))?;
    assert_eq!(
        backend.claim_invocations(claim).await?,
        Claimed::default(),
        "after 60 s the claim id is a new claim, and nothing is left to claim"
    );
    Ok(())
}

const REPLAY_WINDOW: Duration = crate::CLAIM_REPLAY_WINDOW;

pub async fn f117_claim_takes_only_for_the_claimers_live_registration_and_rejects_bad_requests<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let mine = registration(
        &session("s1"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );
    let elsewhere = registration(
        &session("s2"),
        NodeId::generate(),
        &group("other"),
        std::slice::from_ref(&create),
    );
    backend.register(mine.clone()).await?;
    backend.register(elsewhere.clone()).await?;
    let call = queued_call(backend, &create, "default").await?;

    assert_eq!(
        backend
            .claim_invocations(claim_request(&elsewhere, "claim-1", 10))
            .await?,
        Claimed::default(),
        "a registration of another group does not claim the group's invocations"
    );
    assert_eq!(
        backend
            .claim_invocations(ClaimRequest {
                session_id: session("s2"),
                ..claim_request(&mine, "claim-2", 10)
            })
            .await?,
        Claimed::default(),
        "a Session the registration is not bound to claims nothing for it"
    );
    assert_eq!(
        backend
            .claim_invocations(ClaimRequest {
                reg_id: RegId::generate(),
                ..claim_request(&mine, "claim-3", 10)
            })
            .await?,
        Claimed::default(),
        "an unknown registration claims nothing"
    );
    let invalid = [
        (
            "a claim of no invocation",
            claim_request(&mine, "claim-4", 0),
        ),
        (
            "a zero lease ttl",
            ClaimRequest {
                lease_ttl: Duration::ZERO,
                ..claim_request(&mine, "claim-5", 10)
            },
        ),
        (
            "a lease ttl finer than a microsecond",
            ClaimRequest {
                lease_ttl: Duration::from_nanos(1),
                ..claim_request(&mine, "claim-6", 10)
            },
        ),
    ];
    for (what, request) in invalid {
        let rejected = backend.claim_invocations(request).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }

    let claimed = backend
        .claim_invocations(claim_request(&mine, "claim-7", 10))
        .await?;
    assert_eq!(
        attempt_refs(&claimed.invocations),
        first_attempts(&[&call]),
        "none of the refused claims took the invocation"
    );
    let reused = backend
        .claim_invocations(claim_request(&mine, "claim-7", 5))
        .await;
    assert!(
        matches!(reused, Err(BackendError::Conflict { .. })),
        "a claim id reused for another claim is a conflict: {reused:?}"
    );

    fixture.clock().advance(LEASE_TTL)?;
    queued_call(backend, &create, "default").await?;
    assert_eq!(
        backend
            .claim_invocations(claim_request(&mine, "claim-8", 10))
            .await?,
        Claimed::default(),
        "an expired registration claims nothing"
    );
    Ok(())
}

/// The record of the first attempt of a unicast call claimed through `r` on `node_id`.
fn claimed_attempt(
    call_id: CallId,
    r: &Registration,
    node_id: NodeId,
    (claimed_at, lease_expires_at): (Ts, Ts),
    span_id: SpanId,
) -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        client_id: r.client_id.clone(),
        attempt: unicast_attempt(call_id, 1).attempt,
        group: group("default"),
        reg_id: r.reg_id,
        session_id: r.session_id.clone(),
        node_id,
        labels: r.labels.clone(),
        claimed_at,
        lease_expires_at,
        stopping: None,
        outcome: None,
        ended_at: None,
        span_id,
    }
}

pub async fn f118_a_claimed_invocation_carries_the_call_and_records_its_attempt_running<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let r = responder("default", std::slice::from_ref(&create));
    backend.register(r.clone()).await?;
    let mut call = new_call(&create, conformance_start());
    "order-42".clone_into(&mut call.record.idempotency_key);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group("default"), call.deadline()),
        )
        .await?;
    let mut call_events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    let claimed_at = fixture.clock().advance(Duration::from_secs(1))?;
    let claim = ClaimRequest {
        node_id: NodeId::generate(),
        ..claim_request(&r, "claim-1", 10)
    };

    let claimed = backend.claim_invocations(claim.clone()).await?;

    let lease_expires_at = later(claimed_at, ATTEMPT_LEASE_TTL);
    assert_eq!(
        claimed.invocations,
        vec![Invocation {
            attempt_ref: unicast_attempt(call.call_id, 1),
            op: create,
            revision: rev(1),
            exchange_pattern: ExchangePattern::RequestResponse,
            deadline: call.deadline(),
            idempotency_key: Some("order-42".to_owned()),
            payload: Bytes::from(call.record.request.clone()),
            metadata: Bytes::from(call.record.metadata.clone()),
            forward: Bytes::from(call.record.forward.clone()),
            forwarded_token: None,
            trace: call.record.trace.clone().unwrap_or_default(),
            lease_expires_at,
            tenant: "tenant-a".to_owned(),
            declared_errors: Vec::new(),
            progress_interval: None,
            attempt_deadline: None,
            attempt_span_id: attempt_span_id(),
            encrypt_payloads: false,
        }],
        "the invocation carries the call's snapshot, request and identity"
    );
    let record = backend.call(&call.call_id).await?;
    assert_eq!(
        record.as_ref().map(|record| record.state),
        Some(CallState::Running),
        "the call is RUNNING"
    );
    assert_eq!(
        record.as_ref().map(|record| record
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.state, branch.attempts.clone()))
            .collect::<Vec<_>>()),
        Some(vec![(
            Branch::Unicast,
            CallState::Running,
            vec![claimed_attempt(
                call.call_id,
                &r,
                claim.node_id,
                (claimed_at, lease_expires_at),
                attempt_span_id(),
            )],
        )]),
        "the branch is RUNNING with the claimed attempt, on the claiming node"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Running,
        },
        "the call's channel learns that it is running"
    );

    let without_key = new_call(&op("acme.orders.v1.Orders/Create"), claimed_at);
    backend.admit(without_key.clone()).await?;
    backend
        .dispatch(
            &without_key.call_id,
            dispatch_to(&group("default"), without_key.deadline()),
        )
        .await?;
    assert_eq!(
        backend
            .claim_invocations(claim_request(&r, "claim-2", 10))
            .await?
            .invocations
            .iter()
            .map(|invocation| invocation.idempotency_key.clone())
            .collect::<Vec<_>>(),
        vec![None],
        "a call without an idempotency key is delivered without one"
    );
    Ok(())
}
