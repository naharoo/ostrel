//! The span ids a Backend stores: one on each call and one on each attempt, drawn by the node and kept as given.

use std::collections::BTreeSet;

use ostrel_proto::identifiers::NodeId;

use super::broadcast::{broadcast_call, broadcast_to};
use super::dedup::{concurrently, idempotent};
use super::retrying::{SHORT_LEASE, attempt_of, branch_of, dispatch_attempt, lost};
use super::samples::{
    claim_request, claim_span_array, claim_span_id, group, later, new_call, op, registration,
    session, span_id, unicast_attempt,
};
use super::scenarios::{GROUP, ok_result, queue, queued_call, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    Admission, CallState, ClaimRequest, Invocation, Made, NewCall, Next, Registration, SpanId,
    Transition,
};
use crate::{Backend, BackendError};

const LONG_LEASE: std::time::Duration = std::time::Duration::from_secs(600);
const BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);

fn create() -> ostrel_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

fn span_ids_of_attempts(record: &crate::types::CallRecord) -> Vec<Option<SpanId>> {
    record
        .branches
        .iter()
        .flat_map(|branch| branch.attempts.iter().map(|attempt| attempt.span_id))
        .collect()
}

pub async fn f252_a_call_keeps_the_span_id_its_admission_was_given_in_every_state<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let other = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    backend.admit(other.clone()).await?;

    assert_eq!(
        record_of(backend, &call.call_id).await?.span_id,
        Some(call.span_id),
        "an admitted call reads back the id it was admitted with"
    );
    assert_eq!(
        record_of(backend, &other.call_id).await?.span_id,
        Some(other.span_id),
        "each call has its own"
    );
    assert_ne!(call.span_id, other.span_id);

    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.span_id,
        Some(running.call.span_id),
        "a running call keeps it"
    );
    backend
        .complete(&running.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &running.call_id()).await?.span_id,
        Some(running.call.span_id),
        "a completed call keeps it"
    );
    Ok(())
}

pub async fn f253_an_admission_that_replays_or_joins_a_call_leaves_the_span_id_stored_first<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = new_call(&create(), conformance_start());
    let repeat = NewCall {
        span_id: span_id("the repeat of the admission"),
        ..first.clone()
    };
    assert_ne!(first.span_id, repeat.span_id);

    let admitted = backend.admit(first.clone()).await?;
    let replayed = backend.admit(repeat).await?;

    assert_eq!(
        admitted,
        Admission::Admitted {
            call_id: first.call_id,
            made: Made::New
        }
    );
    assert_eq!(
        replayed,
        Admission::Admitted {
            call_id: first.call_id,
            made: Made::Replay
        },
        "the repeat made nothing"
    );
    assert_eq!(
        record_of(backend, &first.call_id).await?.span_id,
        Some(first.span_id),
        "the id stored first wins over the one the repeat carried"
    );

    let original = idempotent(conformance_start(), "request-1");
    let joining = NewCall {
        span_id: span_id("the call that joins"),
        ..idempotent(conformance_start(), "request-1")
    };
    let conflicting = NewCall {
        span_id: span_id("the call that conflicts"),
        ..idempotent(conformance_start(), "request-2")
    };
    backend.admit(original.clone()).await?;
    let attached = backend.admit(joining.clone()).await?;
    let conflict = backend.admit(conflicting.clone()).await?;
    assert!(
        matches!(attached, Admission::Attached { call_id, .. } if call_id == original.call_id),
        "an equal request joins the original: {attached:?}"
    );
    assert!(
        matches!(conflict, Admission::Conflict { call_id, .. } if call_id == original.call_id),
        "another request conflicts with the original: {conflict:?}"
    );
    assert_eq!(
        record_of(backend, &original.call_id).await?.span_id,
        Some(original.span_id),
        "a call that joins or conflicts leaves the original's id"
    );
    assert_eq!(backend.call(&joining.call_id).await?, None);
    assert_eq!(backend.call(&conflicting.call_id).await?, None);

    replays_with_another_span_id(backend, "the joined admission", &joining, &attached).await?;
    replays_with_another_span_id(
        backend,
        "the conflicting admission",
        &conflicting,
        &conflict,
    )
    .await?;
    assert_eq!(
        record_of(backend, &original.call_id).await?.span_id,
        Some(original.span_id),
        "the replays left the original's id"
    );
    assert_eq!(backend.call(&joining.call_id).await?, None);
    assert_eq!(backend.call(&conflicting.call_id).await?, None);
    Ok(())
}

async fn replays_with_another_span_id<B: Backend>(
    backend: &B,
    what: &str,
    sent: &NewCall,
    answer: &Admission,
) -> Result<(), ConformanceError> {
    let again = NewCall {
        span_id: span_id(&format!("{what} sent again")),
        ..sent.clone()
    };
    assert_ne!(again.span_id, sent.span_id);
    let replay = backend.admit(again).await?;
    let expected = match answer {
        Admission::Attached {
            call_id,
            record_state,
            ..
        } => Admission::Attached {
            call_id: *call_id,
            record_state: *record_state,
            made: Made::Replay,
        },
        Admission::Conflict { call_id, .. } => Admission::Conflict {
            call_id: *call_id,
            made: Made::Replay,
        },
        Admission::Admitted { .. } | Admission::Throttled { .. } => {
            return Err(ConformanceError::Setup {
                what: "the answer to replay is an attach or a conflict",
            });
        }
    };
    assert_eq!(
        replay, expected,
        "{what}, sent again with another span id, replays its original answer"
    );
    Ok(())
}

pub async fn f254_each_attempt_of_a_call_has_the_span_id_of_its_own_claim_across_a_redelivery_and_a_retry<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    let responder = Registration {
        lease_ttl: LONG_LEASE,
        ..registration(
            &session("s1"),
            NodeId::generate(),
            &group(GROUP),
            std::slice::from_ref(&create()),
        )
    };
    backend.register(responder.clone()).await?;
    queue(backend, &call).await?;
    let first = claim_one_with(backend, &responder, "claim-of-the-first-attempt").await?;
    let first_id = claim_span_id("claim-of-the-first-attempt", 0);
    assert_eq!(first.attempt_span_id, Some(first_id));
    assert_ne!(Some(call.span_id), Some(first_id));

    fixture.clock().advance(SHORT_LEASE)?;
    let redelivered = backend
        .resolve(lost(
            &unicast_attempt(call_id, 1),
            Next::Redeliver {
                queue_expires_at: call.deadline,
            },
        ))
        .await?;
    assert!(
        matches!(redelivered, Transition::Applied(_)),
        "{redelivered:?}"
    );
    let second = claim_one_with(backend, &responder, "claim-of-the-redelivery").await?;
    let second_id = claim_span_id("claim-of-the-redelivery", 0);
    assert_eq!(second.attempt_span_id, Some(second_id));

    fixture.clock().advance(SHORT_LEASE)?;
    let retry_at = later(backend.now().await?, BACKOFF);
    let retried = backend
        .resolve(lost(&unicast_attempt(call_id, 2), Next::RetryAt(retry_at)))
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    fixture.clock().set(retry_at)?;
    let dispatched = backend
        .dispatch(&call_id, dispatch_attempt(3, call.deadline))
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    let third = claim_one_with(backend, &responder, "claim-of-the-retry").await?;
    let third_id = claim_span_id("claim-of-the-retry", 0);
    assert_eq!(third.attempt_span_id, Some(third_id));

    let record = record_of(backend, &call_id).await?;
    assert_eq!(
        span_ids_of_attempts(&record),
        vec![Some(first_id), Some(second_id), Some(third_id)],
        "each attempt holds the id its own claim carried, and the earlier ones did not change"
    );
    assert_eq!(
        [first_id, second_id, third_id]
            .into_iter()
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    assert_eq!(record.span_id, Some(call.span_id), "the call keeps its own");
    assert_eq!(
        branch_of(backend, &call_id)
            .await?
            .attempts
            .iter()
            .map(|attempt| attempt.attempt.get())
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(attempt_of(&branch_of(backend, &call_id).await?, 2).is_some());
    Ok(())
}

async fn claim_one_with<B: Backend>(
    backend: &B,
    responder: &Registration,
    claim_id: &str,
) -> Result<Invocation, ConformanceError> {
    backend
        .claim_invocations(ClaimRequest {
            lease_ttl: SHORT_LEASE,
            ..claim_request(responder, claim_id, 1)
        })
        .await?
        .pop()
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the next attempt",
        })
}

pub async fn f255_a_claim_of_several_invocations_gives_each_the_next_span_id_and_drops_the_ones_left<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    backend.register(responder.clone()).await?;
    let first = queued_call(backend, &create(), GROUP).await?;
    let second = queued_call(backend, &create(), GROUP).await?;
    let third = queued_call(backend, &create(), GROUP).await?;

    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 3))
        .await?;
    let ids = claim_span_array::<3>("claim-1");
    assert_eq!(
        claimed
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        ids.iter().copied().map(Some).collect::<Vec<_>>(),
        "the invocations take the ids in the order of the claim"
    );
    assert_eq!(
        claimed
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![first.call_id, second.call_id, third.call_id]
    );
    for (call, id) in [&first, &second, &third].into_iter().zip(&ids) {
        assert_eq!(
            span_ids_of_attempts(&record_of(backend, &call.call_id).await?),
            vec![Some(*id)],
            "the stored attempt holds the id its invocation was given"
        );
    }

    let fourth = queued_call(backend, &create(), GROUP).await?;
    let fifth = queued_call(backend, &create(), GROUP).await?;
    let partial = backend
        .claim_invocations(claim_request(&responder, "claim-2", 5))
        .await?;
    let [
        partial_first,
        partial_second,
        dropped_third,
        dropped_fourth,
        dropped_fifth,
    ] = claim_span_array::<5>("claim-2");
    assert_eq!(
        partial
            .iter()
            .map(|invocation| (invocation.attempt_ref.call_id, invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![
            (fourth.call_id, Some(partial_first)),
            (fifth.call_id, Some(partial_second))
        ],
        "a claim that takes fewer invocations than it may uses the first ids and drops the rest"
    );

    let sixth = queued_call(backend, &create(), GROUP).await?;
    let next = backend
        .claim_invocations(claim_request(&responder, "claim-3", 1))
        .await?;
    assert_eq!(
        next.iter()
            .map(|invocation| (invocation.attempt_ref.call_id, invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![(sixth.call_id, Some(claim_span_id("claim-3", 0)))],
        "a dropped id is not carried over to a later claim"
    );
    let dropped = [dropped_third, dropped_fourth, dropped_fifth];
    for call in [&first, &second, &third, &fourth, &fifth, &sixth] {
        let stored = span_ids_of_attempts(&record_of(backend, &call.call_id).await?);
        assert!(
            stored
                .iter()
                .flatten()
                .all(|stored| !dropped.contains(stored)),
            "no attempt holds an id a claim did not use"
        );
    }
    Ok(())
}

pub async fn f256_a_claim_sent_again_returns_the_attempts_and_span_ids_of_its_first_send<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    backend.register(responder.clone()).await?;
    let one = queued_call(backend, &create(), GROUP).await?;
    let two = queued_call(backend, &create(), GROUP).await?;
    let sent = claim_request(&responder, "claim-1", 2);
    let again = ClaimRequest {
        attempt_span_ids: vec![span_id("another one"), span_id("and another")],
        ..sent.clone()
    };

    let first = backend.claim_invocations(sent).await?;
    let replay = backend.claim_invocations(again).await?;

    let ids = claim_span_array::<2>("claim-1");
    assert_eq!(
        first
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        ids.iter().copied().map(Some).collect::<Vec<_>>()
    );
    assert_eq!(replay, first, "the repeat returns what the first send took");
    for (call, id) in [&one, &two].into_iter().zip(&ids) {
        assert_eq!(
            span_ids_of_attempts(&record_of(backend, &call.call_id).await?),
            vec![Some(*id)],
            "the repeat gave no attempt another id"
        );
    }

    let lost_answer_call = queued_call(backend, &create(), GROUP).await?;
    fixture.faults().drop_claims(1);
    let unseen = backend
        .claim_invocations(claim_request(&responder, "claim-2", 1))
        .await?;
    assert_eq!(unseen, Vec::new(), "the answer is lost");
    let repeat = backend
        .claim_invocations(ClaimRequest {
            attempt_span_ids: vec![span_id("the repeat after the lost answer")],
            ..claim_request(&responder, "claim-2", 1)
        })
        .await?;
    assert_eq!(
        repeat
            .iter()
            .map(|invocation| (invocation.attempt_ref.call_id, invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![(lost_answer_call.call_id, Some(claim_span_id("claim-2", 0)))],
        "a claim whose answer was lost returns the id the first send gave"
    );

    let reused = backend
        .claim_invocations(claim_request(&responder, "claim-1", 3))
        .await;
    assert!(
        matches!(reused, Err(BackendError::Conflict { .. })),
        "a claim id used for another claim is still refused: {reused:?}"
    );
    Ok(())
}

pub async fn f257_each_branch_attempt_of_a_broadcast_has_its_own_span_id<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = broadcast_call(conformance_start());
    backend.admit(call.clone()).await?;
    let mut claims = Vec::new();
    for name in ["eu", "us", "ap"] {
        let responder = registration(
            &session(&format!("{name}-session")),
            NodeId::generate(),
            &group(name),
            std::slice::from_ref(&call.op),
        );
        backend.register(responder.clone()).await?;
        claims.push((name, responder));
    }
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(
                &["eu", "us", "ap"],
                Some(crate::types::CollectRule::All),
                call.deadline,
            ),
        )
        .await?;
    let mut given = Vec::new();
    for (name, responder) in &claims {
        let claim_id = format!("claim-{name}");
        let claimed = backend
            .claim_invocations(claim_request(responder, &claim_id, 1))
            .await?;
        given.push(
            claimed
                .first()
                .and_then(|invocation| invocation.attempt_span_id),
        );
        assert_eq!(
            given.last().copied().flatten(),
            Some(claim_span_id(&claim_id, 0)),
            "the invocation of the {name} branch carries the id of its claim"
        );
    }

    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(record.span_id, Some(call.span_id));
    assert_eq!(
        record
            .branches
            .iter()
            .map(|branch| {
                branch
                    .attempts
                    .iter()
                    .map(|attempt| attempt.span_id)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>(),
        given.iter().map(|id| vec![*id]).collect::<Vec<_>>(),
        "each branch holds the id its own claim carried, in the order of the dispatch"
    );
    let all = given
        .iter()
        .copied()
        .chain([Some(call.span_id)])
        .collect::<BTreeSet<_>>();
    assert_eq!(all.len(), 4, "the call and every branch attempt differ");
    Ok(())
}

pub async fn f258_a_claim_whose_span_ids_do_not_match_what_it_may_take_is_refused_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    backend.register(responder.clone()).await?;
    let call = new_call(&create(), conformance_start());
    queue(backend, &call).await?;
    let [first_id, second_id] = claim_span_array::<2>("claim-1");
    let refused = [
        ClaimRequest {
            attempt_span_ids: vec![first_id],
            ..claim_request(&responder, "claim-1", 2)
        },
        ClaimRequest {
            attempt_span_ids: vec![first_id, second_id],
            ..claim_request(&responder, "claim-1", 1)
        },
        ClaimRequest {
            attempt_span_ids: Vec::new(),
            ..claim_request(&responder, "claim-1", 1)
        },
        ClaimRequest {
            attempt_span_ids: vec![first_id, first_id],
            ..claim_request(&responder, "claim-1", 2)
        },
    ];

    for request in refused {
        let answer = backend.claim_invocations(request.clone()).await;
        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{request:?} is refused: {answer:?}"
        );
    }
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Queued,
        "a refused claim took nothing"
    );
    let taken = backend
        .claim_invocations(claim_request(&responder, "claim-1", 1))
        .await?;
    assert_eq!(
        taken
            .iter()
            .map(|invocation| (invocation.attempt_ref.clone(), invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![(
            unicast_attempt(call.call_id, 1),
            Some(claim_span_id("claim-1", 0))
        )],
        "the claim id of a refused claim was not used up"
    );
    Ok(())
}

pub async fn f259_fifty_parallel_claimers_leave_every_attempt_one_span_id_and_no_id_on_two_attempts<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CLAIMERS: u32 = 50;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut registrations = Vec::new();
    for index in 0..CLAIMERS {
        let responder = registration(
            &session(&format!("session-{index}")),
            NodeId::generate(),
            &group(GROUP),
            std::slice::from_ref(&create()),
        );
        backend.register(responder.clone()).await?;
        registrations.push(responder);
    }
    let mut calls = Vec::new();
    for _ in 0..CLAIMERS {
        calls.push(queued_call(backend, &create(), GROUP).await?);
    }

    let answers = concurrently(
        registrations
            .iter()
            .enumerate()
            .map(|(index, responder)| {
                backend.claim_invocations(claim_request(responder, &format!("claim-{index}"), 2))
            })
            .collect(),
    )
    .await;

    let mut carried_by_claim = std::collections::BTreeMap::new();
    for (index, answer) in answers.into_iter().enumerate() {
        for (invocation, position) in answer?.into_iter().zip(0_u32..) {
            let id = invocation.attempt_span_id;
            assert_eq!(
                id,
                Some(claim_span_id(&format!("claim-{index}"), position)),
                "an invocation carries an id of the claim that took it"
            );
            carried_by_claim.insert(invocation.attempt_ref.call_id, id);
        }
    }
    assert_eq!(
        carried_by_claim.len(),
        calls.len(),
        "every call was claimed"
    );
    let mut seen = BTreeSet::new();
    for call in &calls {
        let record = record_of(backend, &call.call_id).await?;
        let stored = span_ids_of_attempts(&record);
        let [stored] = stored.as_slice() else {
            return Err(ConformanceError::Setup {
                what: "the call has exactly one attempt",
            });
        };
        let stored = *stored;
        assert_eq!(
            stored,
            carried_by_claim.get(&call.call_id).copied().flatten(),
            "the attempt holds the one id its claim gave it"
        );
        assert!(
            stored.is_some_and(|id| seen.insert(id)),
            "no id is on two attempts"
        );
    }
    Ok(())
}
