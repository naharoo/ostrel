//! The forwarded token of a Broadcast reaches every branch and is deleted when the call becomes terminal.

use super::{Fleet, broadcast_call, start_call};
use crate::conformance::samples::SampleDeadline as _;
use crate::Backend;
use crate::conformance::forwarded_token::{
    assert_ended_without_it, assert_held, assert_replay_carries_none, assert_replay_carries_token,
    token_of, with_token,
};
use crate::conformance::retrying::{by_id, cancel_request, deadline_of};
use crate::conformance::scenarios::{ok_result, record_of};
use crate::conformance::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{AttemptResult, CallState, CollectRule, Completion, Next, Transition};

async fn started<F: BackendFactory>(
    fixture: &ConformanceFixture<F::Backend>,
    rule: CollectRule,
) -> Result<Fleet, ConformanceError> {
    let call = with_token(broadcast_call(conformance_start()));
    let fleet = start_call(fixture, call, &["eu", "us"], rule).await?;
    for name in ["eu", "us"] {
        let invocation = fleet.claim(fixture.backend(), name, "first").await?;
        assert_eq!(
            invocation.forwarded_token,
            Some(token_of(fleet.call_id())),
            "the invocation of the branch of {name} carries the token"
        );
    }
    assert_held(fixture.backend(), &fleet.call, "both branches claimed").await?;
    Ok(fleet)
}

pub async fn f356_a_claim_of_a_branch_sent_again_hands_out_the_token_while_the_broadcast_runs_and_none_once_it_ended<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for rule in [CollectRule::All, CollectRule::FirstOk] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let fleet = started::<F>(&fixture, rule).await?;
        for name in ["eu", "us"] {
            assert_replay_carries_token(
                backend,
                &fleet.call,
                &fleet.first_claim(name)?,
                &[fleet.attempt(name, 1)],
                "while both branches run",
            )
            .await?;
        }

        fleet.finish(backend, "eu", ok_result("e")).await?;
        let last = if rule == CollectRule::All {
            fleet.finish(backend, "us", ok_result("u")).await?
        } else {
            backend
                .complete(
                    &fleet.attempt("us", 1),
                    AttemptResult::Cancelled,
                    Next::Final,
                )
                .await?
        };
        assert!(
            matches!(last, Completion::Accepted { .. }),
            "the last branch ends: {last:?}"
        );

        assert_ended_without_it(backend, &fleet.call, "the last branch ending").await?;
        for name in ["eu", "us"] {
            assert_replay_carries_none(
                backend,
                &fleet.first_claim(name)?,
                &[fleet.attempt(name, 1)],
                "once the broadcast ended",
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn f358_a_claim_of_a_branch_that_ended_hands_out_no_token_while_another_branch_still_runs<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for rule in [CollectRule::All, CollectRule::FirstOk] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let fleet = started::<F>(&fixture, rule).await?;

        fleet.finish(backend, "eu", ok_result("e")).await?;

        assert_held(
            backend,
            &fleet.call,
            "the branch of eu ended and that of us runs",
        )
        .await?;
        assert_replay_carries_none(
            backend,
            &fleet.first_claim("eu")?,
            &[fleet.attempt("eu", 1)],
            "the branch of the claim ended",
        )
        .await?;
        assert_replay_carries_token(
            backend,
            &fleet.call,
            &fleet.first_claim("us")?,
            &[fleet.attempt("us", 1)],
            "the branch of the claim runs",
        )
        .await?;
    }
    Ok(())
}

pub async fn f353_a_broadcast_hands_its_token_to_every_branch_and_deletes_it_when_the_call_becomes_terminal<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let all = ConformanceFixture::new(factory).await?;
    let backend = all.backend();
    let fleet = started::<F>(&all, CollectRule::All).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    assert_held(backend, &fleet.call, "one branch ended and one runs").await?;
    fleet.finish(backend, "us", ok_result("u")).await?;
    assert_ended_without_it(backend, &fleet.call, "the last branch ending").await?;

    let first_ok = ConformanceFixture::new(factory).await?;
    let backend = first_ok.backend();
    let fleet = started::<F>(&first_ok, CollectRule::FirstOk).await?;
    fleet.finish(backend, "eu", ok_result("e")).await?;
    assert_eq!(
        record_of(backend, &fleet.call_id()).await?.state,
        CallState::Running,
        "the call stays running while the branch the decision stopped ends"
    );
    assert_held(backend, &fleet.call, "the collect is decided").await?;
    backend
        .complete(
            &fleet.attempt("us", 1),
            AttemptResult::Cancelled,
            Next::Final,
        )
        .await?;
    assert_ended_without_it(backend, &fleet.call, "the stopped branch ending").await?;

    let cancelled = ConformanceFixture::new(factory).await?;
    let backend = cancelled.backend();
    let fleet = started::<F>(&cancelled, CollectRule::All).await?;
    backend
        .cancel(by_id(fleet.call_id()), cancel_request())
        .await?;
    assert_held(backend, &fleet.call, "while the branches stop").await?;
    for name in ["eu", "us"] {
        backend
            .complete(
                &fleet.attempt(name, 1),
                AttemptResult::Cancelled,
                Next::Final,
            )
            .await?;
    }
    assert_ended_without_it(backend, &fleet.call, "the branches acknowledging a cancel").await?;

    let undispatched = ConformanceFixture::new(factory).await?;
    let backend = undispatched.backend();
    let call = with_token(broadcast_call(conformance_start()));
    backend.admit(call.clone()).await?;
    undispatched.clock().set(call.deadline())?;
    let ending = backend.resolve(deadline_of(call.call_id)).await?;
    assert!(
        matches!(ending, Transition::Applied(_)),
        "the deadline of a Broadcast not dispatched yet applies: {ending:?}"
    );
    assert_ended_without_it(backend, &call, "the deadline before the dispatch").await
}
