//! A `wait` takes a batch of entries, refuses a batch it cannot take whole, and makes each entry its own atomic
//! step whose answer is the state after that step.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_values::Ts;

use super::samples::{RESULT_RETENTION, dispatch_to, group, later, new_call};
use super::scenarios::{GROUP, record_of};
use super::waiting::{
    admitted_call, applied_wait, cancel_request, claimed_waits, create, new_move, replay_move,
    until, wait_of, waiting_call,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    CallSelector, CallState, MAX_BACKEND_TIME_MICROS, NewCall, Transition, WAIT_BATCH_BOUND,
    WaitAnswer, WaitEntry,
};
use crate::{Backend, BackendError};

const RECHECK: Duration = Duration::from_secs(8);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn entry(call: &NewCall) -> WaitEntry {
    WaitEntry {
        call: call.call_id,
        until: until(call),
        recheck_at: None,
    }
}

fn entry_rechecked(call: &NewCall, recheck_at: Ts) -> WaitEntry {
    WaitEntry {
        recheck_at: Some(recheck_at),
        ..entry(call)
    }
}

/// What a refused batch says, or a failure of the test where it was not refused as invalid.
fn refusal(
    answered: Result<Vec<WaitAnswer>, BackendError>,
    what: &str,
) -> Result<String, ConformanceError> {
    match answered {
        Err(BackendError::Invalid { detail }) => Ok(detail),
        Err(other) => Err(other.into()),
        Ok(answers) => {
            assert_eq!(
                answers,
                Vec::<WaitAnswer>::new(),
                "{what}: expected an invalid batch"
            );
            Err(ConformanceError::Setup {
                what: "a batch the Backend cannot take was answered",
            })
        }
    }
}

async fn admitted_calls<B: Backend>(
    backend: &FaultyBackend<B>,
    count: usize,
) -> Result<Vec<NewCall>, ConformanceError> {
    let mut calls = Vec::with_capacity(count);
    for _ in 0..count {
        calls.push(admitted_call(backend).await?);
    }
    Ok(calls)
}

async fn state_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
) -> Result<CallState, ConformanceError> {
    Ok(record_of(backend, &call.call_id).await?.state)
}

async fn assert_all_admitted<B: Backend>(
    backend: &FaultyBackend<B>,
    calls: &[NewCall],
    what: &str,
) -> Result<(), ConformanceError> {
    for call in calls {
        assert_eq!(
            state_of(backend, call).await?,
            CallState::Admitted,
            "{what}: a call of the refused batch has not waited"
        );
    }
    Ok(())
}

pub async fn f481_an_empty_batch_of_waits_is_refused_and_writes_nothing<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;

    assert_eq!(
        refusal(backend.wait(&[]).await, "an empty batch")?,
        "a batch of waits holds no entry",
        "an empty batch is invalid, with this detail"
    );
    assert_all_admitted(
        backend,
        std::slice::from_ref(&call),
        "after the empty batch",
    )
    .await
}

pub async fn f482_a_batch_of_the_bound_is_answered_whole_and_one_above_it_is_refused_whole<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admitted_calls(backend, WAIT_BATCH_BOUND + 1).await?;
    let entries: Vec<WaitEntry> = calls.iter().map(entry).collect();

    assert_eq!(
        refusal(backend.wait(&entries).await, "a batch above the bound")?,
        format!(
            "a batch of {} waits is above the bound of {WAIT_BATCH_BOUND}",
            WAIT_BATCH_BOUND + 1
        ),
        "a batch above the bound is invalid, with this detail"
    );
    assert_all_admitted(backend, &calls, "after the batch above the bound").await?;

    let at_the_bound = calls.get(..WAIT_BATCH_BOUND).unwrap_or_default();
    let answers = backend
        .wait(entries.get(..WAIT_BATCH_BOUND).unwrap_or_default())
        .await?;
    assert_eq!(
        answers.len(),
        WAIT_BATCH_BOUND,
        "a batch of the bound has one answer per entry"
    );
    for (call, answer) in at_the_bound.iter().zip(&answers) {
        assert_eq!(
            Some(answer),
            applied_wait(new_move(call, CallState::Admitted, CallState::Waiting)).as_ref(),
            "every entry of a batch of the bound made its wait"
        );
    }
    Ok(())
}

pub async fn f483_an_entry_the_backend_cannot_keep_refuses_the_whole_batch_before_any_write<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admitted_calls(backend, 3).await?;
    let [first, second, third] = calls.as_slice() else {
        return Err(ConformanceError::Setup {
            what: "three calls were admitted",
        });
    };
    let beyond = Ts::try_from(MAX_BACKEND_TIME_MICROS + 1).map_err(|_unrepresentable| {
        ConformanceError::Setup {
            what: "a time past the end of the range is still a time",
        }
    })?;

    let past_range = WaitEntry {
        until: beyond,
        ..entry(second)
    };
    assert_eq!(
        refusal(
            backend
                .wait(&[entry(first), past_range, entry(third)])
                .await,
            "an end beyond the range"
        )?,
        format!(
            "the end {beyond} of the wait of call {} is beyond the backend time range",
            second.call_id
        ),
        "an end beyond the backend time range refuses the batch, naming the entry"
    );
    let after_the_end = later(until(third), ONE_MICROSECOND);
    assert_eq!(
        refusal(
            backend
                .wait(&[
                    entry(first),
                    entry(second),
                    entry_rechecked(third, after_the_end)
                ])
                .await,
            "a re-check after the end"
        )?,
        format!(
            "the re-check {after_the_end} of call {} is after the end of its wait {}",
            third.call_id,
            until(third)
        ),
        "a re-check after the end of the wait refuses the batch, naming the entry"
    );
    assert_all_admitted(backend, &calls, "after the refused batches").await
}

pub async fn f484_each_entry_of_a_batch_is_answered_in_order_with_the_state_after_its_own_step<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let admitted = admitted_call(backend).await?;
    let waiting = waiting_call(backend).await?;
    let recheck = later(conformance_start(), RECHECK);

    let answers = backend
        .wait(&[entry(&admitted), entry_rechecked(&waiting, recheck)])
        .await?;
    assert_eq!(
        answers,
        vec![
            applied_wait(new_move(&admitted, CallState::Admitted, CallState::Waiting)).ok_or(
                ConformanceError::Setup {
                    what: "a move is an answer"
                }
            )?,
            applied_wait(new_move(&waiting, CallState::Waiting, CallState::Waiting)).ok_or(
                ConformanceError::Setup {
                    what: "a move is an answer"
                }
            )?,
        ],
        "an admitted call starts to wait and a waiting one is rescheduled, in the order sent"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(&waiting),
        "the entry of the re-scheduled call is due at its re-check, the other's at the end of its wait"
    );
    Ok(())
}

pub async fn f485_a_call_that_completed_is_answered_as_completed_and_its_entry_is_not_renewed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let completed = waiting_call(backend).await?;
    let renewed = waiting_call(backend).await?;
    backend
        .cancel(CallSelector::CallId(completed.call_id), cancel_request())
        .await?;
    let recheck = later(conformance_start(), RECHECK);

    let answers = backend
        .wait(&[
            entry_rechecked(&completed, recheck),
            entry_rechecked(&renewed, recheck),
        ])
        .await?;
    assert_eq!(
        answers.first(),
        Some(&WaitAnswer::Stale {
            state: Some(CallState::Completed)
        }),
        "a call that completed meanwhile is answered as completed"
    );
    assert_eq!(
        answers.get(1),
        applied_wait(new_move(&renewed, CallState::Waiting, CallState::Waiting)).as_ref(),
        "and the entry after it is renewed all the same"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(&renewed),
        "the completed call has no Wait entry, the renewed one is due at its re-check"
    );
    Ok(())
}

pub async fn f486_a_call_another_node_took_over_is_answered_in_its_state_and_not_renewed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let taken = waiting_call(backend).await?;
    let kept = waiting_call(backend).await?;
    assert!(
        matches!(
            backend
                .dispatch(&taken.call_id, dispatch_to(&group(GROUP), taken.deadline()))
                .await?,
            Transition::Applied(_)
        ),
        "another node dispatches the waiting call"
    );
    let recheck = later(conformance_start(), RECHECK);

    let answers = backend
        .wait(&[
            entry_rechecked(&taken, recheck),
            entry_rechecked(&kept, recheck),
        ])
        .await?;
    assert_eq!(
        answers.first(),
        Some(&WaitAnswer::Stale {
            state: Some(CallState::Queued)
        }),
        "a call another node took over is answered in the state it is in"
    );
    assert_eq!(
        state_of(backend, &taken).await?,
        CallState::Queued,
        "and the wait did not move it back"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(&kept),
        "the taken call has no Wait entry again, the one kept waiting has"
    );
    Ok(())
}

pub async fn f487_an_unknown_call_is_answered_stale_and_the_entries_after_it_still_apply<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    let unknown = new_call(&create(), conformance_start());

    let answers = backend.wait(&[entry(&unknown), entry(&call)]).await?;
    assert_eq!(
        answers.first(),
        Some(&WaitAnswer::Stale { state: None }),
        "a call that does not exist has no state to answer"
    );
    assert_eq!(
        answers.get(1),
        applied_wait(new_move(&call, CallState::Admitted, CallState::Waiting)).as_ref(),
        "the entry after it makes its wait"
    );
    assert_eq!(
        backend.call(&unknown.call_id).await?,
        None,
        "and the unknown call was not made"
    );
    Ok(())
}

pub async fn f488_an_entry_whose_wait_outlasts_its_deadline_is_answered_alone<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let late = admitted_call(backend).await?;
    let fine = admitted_call(backend).await?;
    let beyond_deadline = later(late.deadline(), ONE_MICROSECOND);

    let answers = backend
        .wait(&[
            WaitEntry {
                until: beyond_deadline,
                ..entry(&late)
            },
            entry(&fine),
        ])
        .await?;
    assert_eq!(
        answers.first(),
        Some(&WaitAnswer::BeyondDeadline {
            deadline: late.deadline()
        }),
        "a wait that ends after the call's deadline is answered with that deadline"
    );
    assert_eq!(
        answers.get(1),
        applied_wait(new_move(&fine, CallState::Admitted, CallState::Waiting)).as_ref(),
        "the entry after it makes its wait"
    );
    assert_eq!(
        state_of(backend, &late).await?,
        CallState::Admitted,
        "the refused entry changed nothing"
    );
    Ok(())
}

pub async fn f489_a_call_named_twice_in_a_batch_is_answered_by_each_step_it_made<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    let recheck = later(conformance_start(), RECHECK);

    let answers = backend
        .wait(&[entry(&call), entry(&call), entry_rechecked(&call, recheck)])
        .await?;
    assert_eq!(
        answers,
        vec![
            applied_wait(new_move(&call, CallState::Admitted, CallState::Waiting)).ok_or(
                ConformanceError::Setup {
                    what: "a move is an answer"
                }
            )?,
            applied_wait(replay_move(&call, CallState::Waiting, CallState::Waiting)).ok_or(
                ConformanceError::Setup {
                    what: "a move is an answer"
                }
            )?,
            applied_wait(new_move(&call, CallState::Waiting, CallState::Waiting)).ok_or(
                ConformanceError::Setup {
                    what: "a move is an answer"
                }
            )?,
        ],
        "each entry sees the call as the entry before it left it: a start, the same wait again, a re-schedule"
    );
    Ok(())
}

pub async fn f490_a_batch_executed_twice_answers_every_entry_as_the_replay_of_its_wait<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admitted_calls(backend, 3).await?;
    let entries: Vec<WaitEntry> = calls.iter().map(entry).collect();

    fixture.faults().duplicate(1);
    let answers = backend.wait(&entries).await?;
    let expected: Vec<WaitAnswer> = calls
        .iter()
        .filter_map(|call| applied_wait(replay_move(call, CallState::Waiting, CallState::Waiting)))
        .collect();
    assert_eq!(
        answers, expected,
        "a batch executed twice, as after a lost answer, answers each entry as the replay of the wait it made"
    );
    for call in &calls {
        assert_eq!(
            state_of(backend, call).await?,
            CallState::Waiting,
            "every call waits once"
        );
    }
    Ok(())
}

pub async fn f491_an_expired_call_is_answered_stale_with_no_state_and_the_entries_after_it_still_apply<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let expired = admitted_call(backend).await?;
    backend
        .cancel(CallSelector::CallId(expired.call_id), cancel_request())
        .await?;
    fixture
        .clock()
        .set(later(conformance_start(), RESULT_RETENTION))?;
    let call = admitted_call(backend).await?;

    let answers = backend.wait(&[entry(&expired), entry(&call)]).await?;
    assert_eq!(
        answers.first(),
        Some(&WaitAnswer::Stale { state: None }),
        "a call that has expired is as absent as one that does not exist"
    );
    assert_eq!(
        answers.get(1),
        applied_wait(new_move(&call, CallState::Admitted, CallState::Waiting)).as_ref(),
        "the entry after it makes its wait"
    );
    Ok(())
}

pub async fn f492_a_batch_the_backend_did_not_receive_answers_nothing_and_sent_again_is_made_afresh<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = admitted_calls(backend, 3).await?;
    let entries: Vec<WaitEntry> = calls.iter().map(entry).collect();

    fixture.faults().make_unavailable(1);
    let refused = backend.wait(&entries).await;
    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed()),
        "a batch the Backend did not receive fails with no answer for any entry: {refused:?}"
    );
    assert_all_admitted(backend, &calls, "after the batch that was not received").await?;

    let answers = backend.wait(&entries).await?;
    let expected: Vec<WaitAnswer> = calls
        .iter()
        .filter_map(|call| applied_wait(new_move(call, CallState::Admitted, CallState::Waiting)))
        .collect();
    assert_eq!(
        answers, expected,
        "sent again, the batch is made afresh, each entry as the start of its wait"
    );
    Ok(())
}
