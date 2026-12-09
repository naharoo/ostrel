//! The span ids a Backend stores: one on each call and one on each attempt, drawn by the node and kept as given.

use std::collections::BTreeSet;

use ostrel_proto::identifiers::NodeId;

use super::dedup::{concurrently, idempotent};
use super::samples::{
    claim_request, dispatch_to, group, new_call, op, registration, session, span_id,
};
use super::scenarios::{GROUP, ok_result, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{Admission, DispatchSpec, Made, NewCall, Next, SpanId, Target};
use crate::{Backend, BackendError};

fn create() -> ostrel_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

/// A new call queued for `GROUP` whose attempt has the id `span_seed` names.
async fn queued_with_span<B: Backend>(
    backend: &super::FaultyBackend<B>,
    span_seed: &str,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(&create(), backend.now().await?);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Group {
                    branch: ostrel_proto::identifiers::Branch::Unicast,
                    group: group(GROUP),
                    span_id: span_id(span_seed),
                },
                ..dispatch_to(&group(GROUP), call.deadline)
            },
        )
        .await?;
    Ok(call)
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

pub async fn f255_a_claim_of_several_invocations_gives_each_the_span_id_of_its_own_dispatch<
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
    let first = queued_with_span(backend, "dispatch of the first").await?;
    let second = queued_with_span(backend, "dispatch of the second").await?;
    let third = queued_with_span(backend, "dispatch of the third").await?;

    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 5))
        .await?;

    assert_eq!(
        claimed
            .iter()
            .map(|invocation| (invocation.attempt_ref.call_id, invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![
            (first.call_id, Some(span_id("dispatch of the first"))),
            (second.call_id, Some(span_id("dispatch of the second"))),
            (third.call_id, Some(span_id("dispatch of the third"))),
        ],
        "each invocation carries the id of its own dispatch, whatever the claim's max"
    );
    for (call, seed) in [
        (&first, "dispatch of the first"),
        (&second, "dispatch of the second"),
        (&third, "dispatch of the third"),
    ] {
        assert_eq!(
            span_ids_of_attempts(&record_of(backend, &call.call_id).await?),
            vec![Some(span_id(seed))],
            "the stored attempt holds the id of its dispatch"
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
    let one = queued_with_span(backend, "dispatch of the one").await?;
    let two = queued_with_span(backend, "dispatch of the two").await?;

    let first = backend
        .claim_invocations(claim_request(&responder, "claim-1", 2))
        .await?;
    let replay = backend
        .claim_invocations(claim_request(&responder, "claim-1", 2))
        .await?;

    assert_eq!(
        first
            .iter()
            .map(|invocation| invocation.attempt_span_id)
            .collect::<Vec<_>>(),
        vec![
            Some(span_id("dispatch of the one")),
            Some(span_id("dispatch of the two"))
        ]
    );
    assert_eq!(replay, first, "the repeat returns what the first send took");
    for (call, seed) in [(&one, "dispatch of the one"), (&two, "dispatch of the two")] {
        assert_eq!(
            span_ids_of_attempts(&record_of(backend, &call.call_id).await?),
            vec![Some(span_id(seed))],
            "the repeat gave no attempt another id"
        );
    }

    let lost_answer_call = queued_with_span(backend, "dispatch of the lost answer").await?;
    fixture.faults().drop_claims(1);
    let unseen = backend
        .claim_invocations(claim_request(&responder, "claim-2", 1))
        .await?;
    assert_eq!(unseen, Vec::new(), "the answer is lost");
    let repeat = backend
        .claim_invocations(claim_request(&responder, "claim-2", 1))
        .await?;
    assert_eq!(
        repeat
            .iter()
            .map(|invocation| (invocation.attempt_ref.call_id, invocation.attempt_span_id))
            .collect::<Vec<_>>(),
        vec![(
            lost_answer_call.call_id,
            Some(span_id("dispatch of the lost answer"))
        )],
        "a claim whose answer was lost returns the id of the dispatch again"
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

pub async fn f259_fifty_parallel_claimers_leave_every_attempt_the_id_of_its_dispatch_and_no_id_on_two_attempts<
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
    for index in 0..CLAIMERS {
        calls.push((
            queued_with_span(backend, &format!("dispatch {index}")).await?,
            span_id(&format!("dispatch {index}")),
        ));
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

    let mut carried = std::collections::BTreeMap::new();
    for answer in answers {
        for invocation in answer? {
            carried.insert(invocation.attempt_ref.call_id, invocation.attempt_span_id);
        }
    }
    assert_eq!(carried.len(), calls.len(), "every call was claimed");
    let mut seen = BTreeSet::new();
    for (call, id) in &calls {
        let stored = span_ids_of_attempts(&record_of(backend, &call.call_id).await?);
        assert_eq!(
            stored,
            vec![Some(*id)],
            "the attempt holds the one id of its dispatch"
        );
        assert_eq!(
            carried.get(&call.call_id).copied().flatten(),
            Some(*id),
            "the invocation carries it"
        );
        assert!(seen.insert(*id), "no id is on two attempts");
    }
    Ok(())
}
