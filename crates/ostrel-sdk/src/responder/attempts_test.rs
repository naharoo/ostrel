use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use ostrel_gateway_proto::identifiers::AttemptRef;
use tokio::sync::Notify;
use tokio::time::{advance, sleep};

use super::*;
use crate::responder::ctx::{Cancelled, Ctx, Progress};
use crate::responder::handlers::{DeclaredReply, Handled, Handler};
use crate::responder::reported::{Failed, Reported};
use crate::responder::stream::{Outbound, StreamKind};
use crate::responder::test_support::{
    CALL, CHAT, CREATE, DEADLINE, OTHER_CALL, SYNC, WATCH, attempt, captured, channelling, echoing,
    handler, invoked, request_streaming, shouting, stream_invoked, stream_requesting,
};
use crate::test_support::{NOW, at, within_real_time};

/// A handler that answers why its attempt was stopped, once it was.
fn answering_why_it_was_stopped() -> Handler {
    handler(CREATE, |ctx, _payload| async move {
        let why = ctx.cancelled().await;
        Handled::Response(why.to_string().into_bytes())
    })
}

/// A handler that runs until the test lets it answer.
fn waiting_for(release: &Arc<Notify>) -> Handler {
    let release = Arc::clone(release);
    handler(CREATE, move |_ctx, payload| {
        let release = Arc::clone(&release);
        async move {
            release.notified().await;
            Handled::Response(payload)
        }
    })
}

fn started(attempts: &mut Attempts, call: &str, number: u32, handler: Handler) {
    attempts
        .start(invoked(call, number), handler)
        .expect("a new attempt starts");
}

fn due(attempts: &mut Attempts) -> Vec<(AttemptRef, Reported)> {
    attempts.due_results()
}

/// Waits long enough for every handler that can finish to have finished, and fails if one is reported.
async fn nothing_finishes(attempts: &mut Attempts) {
    tokio::select! {
        finished = attempts.finish_next() => panic!("an attempt finished: {finished:?}"),
        () = sleep(Duration::from_secs(1)) => {}
    }
}

#[tokio::test(start_paused = true)]
async fn an_attempt_whose_handler_answers_has_its_response_to_report_once() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));

    let finished = attempts.finish_next().await;

    assert_eq!(finished, Some(attempt(CALL, 1)));
    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the request".to_vec())
        )]
    );
    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_attempt_is_not_started_twice() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));

    let error = attempts
        .start(invoked(CALL, 1), echoing(CREATE))
        .expect_err("one attempt runs once");

    assert_eq!(
        error,
        AttemptsError::AlreadyRunning {
            attempt: attempt(CALL, 1)
        }
    );
    assert_eq!(
        error.to_string(),
        format!("the attempt {CALL}//1 is already running")
    );
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_an_attempt_to_finish_waits_while_none_runs() {
    let mut attempts = Attempts::new(Time::runtime());

    tokio::select! {
        finished = attempts.finish_next() => panic!("nothing runs, yet {finished:?} finished"),
        () = sleep(Duration::from_secs(3600)) => {}
    }
}

#[tokio::test(start_paused = true)]
async fn a_panic_is_reported_as_a_failure_and_what_it_said_stays_in_the_log() {
    let (logs, _logging) = captured();
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, |_ctx, _payload| async move {
            panic!("connection to db-7.internal:5432 refused");
        }),
    );

    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Failed(Failed::Panicked))]
    );
    let logged = logs.text();
    assert!(
        logged.contains("connection to db-7.internal:5432 refused"),
        "the panic's message is logged locally: {logged}"
    );
    assert!(
        logged.contains(CALL),
        "the log names the call the handler panicked in: {logged}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_error_the_op_does_not_declare_is_reported_as_a_failure_and_what_it_said_stays_in_the_log()
 {
    let (logs, _logging) = captured();
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, |_ctx, _payload| async move {
            Handled::Undeclared {
                description: "the request does not decode as CreateOrderRequest".to_owned(),
            }
        }),
    );

    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Failed(Failed::Undeclared))]
    );
    assert!(
        logs.text()
            .contains("the request does not decode as CreateOrderRequest"),
        "the description is logged locally: {}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_no_handler_can_run_is_reported_as_the_failure_it_is() {
    let mut attempts = Attempts::new(Time::runtime());

    attempts
        .report_unrunnable(attempt(CALL, 1), Failed::NoHandler)
        .expect("a new attempt");

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Failed(Failed::NoHandler))]
    );
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_unrunnable_attempt_that_is_already_known_is_refused() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));

    let error = attempts
        .report_unrunnable(attempt(CALL, 1), Failed::NoHandler)
        .expect_err("one attempt runs once");

    assert_eq!(
        error,
        AttemptsError::AlreadyRunning {
            attempt: attempt(CALL, 1)
        }
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_result_ends_the_attempt() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    let acknowledged = attempts.acknowledged(&attempt(CALL, 1), Ack::ACCEPTED);

    assert_eq!(acknowledged, Acknowledged::Accepted);
    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_refuses_for_good_ends_the_attempt_all_the_same() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    let acknowledged = attempts.acknowledged(&attempt(CALL, 1), Ack::REFUSED);

    assert_eq!(acknowledged, Acknowledged::Refused);
    assert_eq!(attempts.len(), 0);
}

/// An attempt of `attempts` whose result was sent and which the node asks for again.
async fn asked_for_again(attempts: &mut Attempts) {
    started(attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(attempts);
    attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);
}

#[tokio::test(start_paused = true)]
async fn a_result_the_node_asks_for_again_is_due_again_after_a_backoff_of_a_hundred_milliseconds_and_not_before()
 {
    let time = Time::runtime();
    let mut attempts = Attempts::new(time.clone());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    let acknowledged = attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);

    assert_eq!(acknowledged, Acknowledged::SendAgain);
    attempts.retry_due(time.now());
    assert_eq!(due(&mut attempts), Vec::new(), "not at once");
    advance(Duration::from_millis(99)).await;
    attempts.retry_due(time.now());
    assert_eq!(
        due(&mut attempts),
        Vec::new(),
        "not a millisecond short of the backoff"
    );
    advance(Duration::from_millis(1)).await;
    attempts.retry_due(time.now());
    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the request".to_vec())
        )]
    );
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_backoff_doubles_each_time_the_node_asks_and_is_capped_at_the_interval_of_the_heartbeat()
 {
    let time = Time::runtime();
    let mut attempts = Attempts::new(time.clone());
    attempts.resend_within(Duration::from_secs(1));
    asked_for_again(&mut attempts).await;

    for wait in [100, 200, 400, 800, 1_000, 1_000] {
        advance(Duration::from_millis(wait - 1)).await;
        attempts.retry_due(time.now());
        assert_eq!(
            due(&mut attempts),
            Vec::new(),
            "{wait} ms: a millisecond short"
        );
        advance(Duration::from_millis(1)).await;
        attempts.retry_due(time.now());
        assert_eq!(due(&mut attempts).len(), 1, "{wait} ms: due");
        attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);
    }
}

#[tokio::test(start_paused = true)]
async fn a_backoff_never_passes_a_cap_below_the_floor() {
    let time = Time::runtime();
    let mut attempts = Attempts::new(time.clone());
    attempts.resend_within(Duration::from_millis(30));
    asked_for_again(&mut attempts).await;

    advance(Duration::from_millis(30)).await;
    attempts.retry_due(time.now());

    assert_eq!(due(&mut attempts).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_next_retry_is_due_when_the_earliest_backoff_ends_and_never_while_none_waits() {
    let time = Time::runtime();
    let mut attempts = Attempts::new(time.clone());
    assert_eq!(attempts.next_retry_due(), None, "nothing runs");
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);
    assert_eq!(
        attempts.next_retry_due(),
        None,
        "the result awaits its acknowledgement"
    );

    attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);

    assert_eq!(
        attempts.next_retry_due(),
        Some(time.now() + Duration::from_millis(100))
    );
    advance(Duration::from_millis(100)).await;
    attempts.retry_due(time.now());
    assert_eq!(
        attempts.next_retry_due(),
        None,
        "once due it waits for no backoff"
    );
}

#[tokio::test(start_paused = true)]
async fn a_new_session_starts_the_backoff_again() {
    let time = Time::runtime();
    let mut attempts = Attempts::new(time.clone());
    asked_for_again(&mut attempts).await;
    advance(Duration::from_millis(100)).await;
    attempts.retry_due(time.now());
    due(&mut attempts);
    attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);
    attempts.resend_all();
    due(&mut attempts);

    attempts.acknowledged(&attempt(CALL, 1), Ack::SEND_AGAIN);

    assert_eq!(
        attempts.next_retry_due(),
        Some(time.now() + Duration::from_millis(100)),
        "the second ask of the first session would have waited 200 ms"
    );
}

#[tokio::test(start_paused = true)]
async fn a_result_nobody_acknowledged_yet_is_not_sent_again_at_a_beat() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    attempts.retry_due(Time::runtime().now());

    assert_eq!(due(&mut attempts), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn every_result_not_yet_accepted_is_due_again_on_a_new_session_and_a_running_attempt_is_not()
{
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);
    let release = Arc::new(Notify::new());
    started(&mut attempts, OTHER_CALL, 1, waiting_for(&release));

    attempts.resend_all();

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the request".to_vec())
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn an_acknowledgement_of_an_attempt_nobody_runs_is_unknown() {
    let mut attempts = Attempts::new(Time::runtime());

    assert_eq!(
        attempts.acknowledged(&attempt(CALL, 1), Ack::ACCEPTED),
        Acknowledged::Unknown
    );
}

#[tokio::test(start_paused = true)]
async fn an_acknowledgement_of_an_attempt_that_still_runs_is_unknown_too() {
    let release = Arc::new(Notify::new());
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, waiting_for(&release));

    assert_eq!(
        attempts.acknowledged(&attempt(CALL, 1), Ack::ACCEPTED),
        Acknowledged::Unknown
    );
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_attempt_the_node_says_is_gone_stops_its_handler_and_drops_the_result() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, answering_why_it_was_stopped());

    attempts.gone(&attempt(CALL, 1));
    nothing_finishes(&mut attempts).await;

    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_handler_of_an_attempt_that_is_gone_is_told_why_it_was_stopped() {
    let mut attempts = Attempts::new(Time::runtime());
    let sees = Arc::new(Mutex::new(None));
    let cell = Arc::clone(&sees);
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, move |ctx, _payload| {
            let cell = Arc::clone(&cell);
            async move {
                let why = ctx.cancelled().await;
                *cell.lock().expect("the test's own cell") = Some(why);
                Handled::Response(Vec::new())
            }
        }),
    );

    attempts.gone(&attempt(CALL, 1));
    nothing_finishes(&mut attempts).await;

    assert_eq!(
        sees.lock().expect("the test's own cell").clone(),
        Some(Cancelled::Gone)
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_that_is_gone_after_its_result_was_sent_is_forgotten_at_once() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(attempts.len(), 0);
    attempts.retry_due(Moment::START);
    attempts.resend_all();
    assert_eq!(due(&mut attempts), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn an_attempt_that_is_gone_before_its_result_was_sent_is_forgotten_at_once_too() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(attempts.len(), 0);
    assert_eq!(due(&mut attempts), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_gone_attempt_nobody_runs_is_ignored() {
    let mut attempts = Attempts::new(Time::runtime());

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_stop_tells_the_handler_why_and_the_first_reason_is_the_one_it_keeps() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, answering_why_it_was_stopped());

    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: "the customer gave up".to_owned(),
        },
    );
    attempts.stop(&attempt(CALL, 1), Cancelled::DeadlinePassed);
    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the call was cancelled: the customer gave up".to_vec())
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_stop_of_an_attempt_nobody_runs_is_ignored() {
    let mut attempts = Attempts::new(Time::runtime());

    attempts.stop(&attempt(CALL, 1), Cancelled::DeadlinePassed);

    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_attempts_in_flight_are_the_running_ones_and_those_whose_result_nobody_accepted_yet() {
    let release = Arc::new(Notify::new());
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, OTHER_CALL, 2, waiting_for(&release));
    started(&mut attempts, CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    assert_eq!(
        attempts.in_flight(),
        vec![attempt(CALL, 1), attempt(OTHER_CALL, 2)]
    );
    attempts.acknowledged(&attempt(CALL, 1), Ack::ACCEPTED);
    assert_eq!(attempts.in_flight(), vec![attempt(OTHER_CALL, 2)]);
}

#[tokio::test(start_paused = true)]
async fn a_handler_is_told_its_deadline_passed_when_it_does_and_not_before() {
    let mut attempts = Attempts::new(Time::runtime());
    let stopped = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stopped);
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, move |ctx, _payload| {
            let seen = Arc::clone(&seen);
            async move {
                ctx.cancelled().await;
                seen.store(true, Ordering::SeqCst);
                Handled::Response(Vec::new())
            }
        }),
    );
    let a_second = Duration::from_secs(1);

    advance(Duration::from_secs(DEADLINE - NOW - 1)).await;
    tokio::task::yield_now().await;
    assert!(
        !stopped.load(Ordering::SeqCst),
        "the deadline is not here yet"
    );
    advance(a_second).await;
    attempts.finish_next().await;

    assert!(stopped.load(Ordering::SeqCst), "the deadline passed");
}

/// A handler that returns at the instant its time left runs out, saying whether it was told that it had.
fn returning_when_its_time_left_runs_out() -> Handler {
    handler(CREATE, |ctx, _payload| async move {
        sleep(Duration::from_secs(DEADLINE - NOW)).await;
        let said: &[u8] = if ctx.is_cancelled() {
            b"stopped"
        } else {
            b"finished"
        };
        Handled::Response(said.to_vec())
    })
}

/// The select is not left to pick a ready branch at random, which would make this fail with half the attempts
/// of a build without the bias: a handler whose own timer and the one of its time left elapse in one poll has
/// finished, and is never told it was stopped.
#[tokio::test(start_paused = true)]
async fn a_handler_that_returns_at_the_instant_its_time_left_runs_out_has_returned_and_is_not_stopped()
 {
    let mut attempts = Attempts::new(Time::runtime());
    let numbers = 1..=64_u32;
    for number in numbers.clone() {
        started(
            &mut attempts,
            CALL,
            number,
            returning_when_its_time_left_runs_out(),
        );
    }
    tokio::task::yield_now().await;

    advance(Duration::from_secs(DEADLINE - NOW)).await;
    for _ in numbers.clone() {
        attempts.finish_next().await;
    }

    let mut reported = due(&mut attempts);
    reported.sort_by_key(|(attempt, _)| attempt.attempt.get());
    assert_eq!(
        reported,
        numbers
            .map(|number| (
                attempt(CALL, number),
                Reported::Response(b"finished".to_vec())
            ))
            .collect::<Vec<_>>()
    );
}

#[tokio::test(start_paused = true)]
async fn a_handler_started_after_its_deadline_is_told_so_at_once() {
    let mut attempts = Attempts::new(Time::runtime());
    let mut late = invoked(CALL, 1);
    late.details.deadline = at(NOW - 1);
    late.time_left = Some(Duration::ZERO);
    attempts
        .start(late, answering_why_it_was_stopped())
        .expect("a new attempt");

    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the attempt's deadline passed".to_vec())
        )]
    );
}

/// A handler that returns its cancellation once it is stopped, whatever stopped it.
fn returning_its_cancellation_when_stopped() -> Handler {
    handler(CREATE, |ctx, _payload| async move {
        ctx.cancelled().await;
        Handled::Cancelled
    })
}

#[tokio::test(start_paused = true)]
async fn a_cancellation_returned_after_the_node_cancelled_the_attempt_is_reported_as_the_cancel_ack()
 {
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        returning_its_cancellation_when_stopped(),
    );

    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: "no longer wanted".to_owned(),
        },
    );
    let finished = attempts.finish_next().await;

    assert_eq!(finished, Some(attempt(CALL, 1)));
    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancellation_returned_by_a_handler_started_after_its_deadline_is_held_not_reported() {
    let mut attempts = Attempts::new(Time::runtime());
    let mut late = invoked(CALL, 1);
    late.details.deadline = at(NOW - 1);
    late.time_left = Some(Duration::ZERO);
    attempts
        .start(late, returning_its_cancellation_when_stopped())
        .expect("a new attempt");

    nothing_finishes(&mut attempts).await;

    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.in_flight(), vec![attempt(CALL, 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_cancel_the_node_asked_for_is_acknowledged_whichever_stop_came_first() {
    let mut cancelled_first = Attempts::new(Time::runtime());
    started(
        &mut cancelled_first,
        CALL,
        1,
        returning_its_cancellation_when_stopped(),
    );
    cancelled_first.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: String::new(),
        },
    );
    cancelled_first.stop(&attempt(CALL, 1), Cancelled::DeadlinePassed);
    cancelled_first.finish_next().await;

    let release = Arc::new(Notify::new());
    let mut timed_out_first = Attempts::new(Time::runtime());
    started(
        &mut timed_out_first,
        CALL,
        1,
        returning_its_cancellation_once_released(&release),
    );
    timed_out_first.stop(&attempt(CALL, 1), Cancelled::DeadlinePassed);
    timed_out_first.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: String::new(),
        },
    );
    release.notify_one();
    timed_out_first.finish_next().await;

    assert_eq!(
        due(&mut cancelled_first),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
    assert_eq!(
        due(&mut timed_out_first),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancellation_returned_though_nothing_stopped_the_attempt_is_reported_as_it_is() {
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, |_ctx, _payload| async move { Handled::Cancelled }),
    );

    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn an_error_returned_after_the_deadline_stop_is_still_reported() {
    let mut attempts = Attempts::new(Time::runtime());
    let reply = DeclaredReply::new("acme.orders.v1.InsufficientStock", Vec::new());
    let returned = reply.clone();
    started(
        &mut attempts,
        CALL,
        1,
        handler(CREATE, move |ctx, _payload| {
            let returned = returned.clone();
            async move {
                ctx.cancelled().await;
                Handled::Declared(returned)
            }
        }),
    );

    advance(Duration::from_secs(DEADLINE - NOW)).await;
    attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Declared(reply))]
    );
}

#[tokio::test(start_paused = true)]
async fn the_attempts_still_running_when_the_drain_timeout_passes_are_stopped_and_reported_as_failed()
 {
    let mut attempts = Attempts::new(Time::runtime());
    let held = attempt_with_a_context(&mut attempts, CALL).await;
    started(&mut attempts, OTHER_CALL, 1, echoing(CREATE));
    attempts.finish_next().await;
    due(&mut attempts);

    attempts.stop_for_drain(|_| true);

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Failed(Failed::DrainTimeout))]
    );
    assert_eq!(
        held.lock()
            .expect("the test's own cell")
            .as_ref()
            .expect("the handler holds its context")
            .cancellation(),
        Some(Cancelled::DrainTimeout)
    );
    assert_eq!(
        attempts.in_flight(),
        vec![attempt(CALL, 1), attempt(OTHER_CALL, 1)]
    );
}

#[tokio::test(start_paused = true)]
async fn what_the_handlers_aborted_by_a_drain_leave_behind_is_not_a_result() {
    let mut attempts = Attempts::new(Time::runtime());
    let release = Arc::new(Notify::new());
    started(&mut attempts, CALL, 1, waiting_for(&release));
    attempts.stop_for_drain(|_| true);
    due(&mut attempts);

    release.notify_one();
    nothing_finishes(&mut attempts).await;

    assert_eq!(due(&mut attempts), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_handler_that_finishes_after_its_attempt_was_reported_stopped_for_the_drain_sends_nothing_more()
 {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    sleep(Duration::from_millis(1)).await;
    attempts
        .running
        .get_mut(&attempt(CALL, 1))
        .expect("the attempt is running")
        .state = State::Reported {
        reported: Reported::Failed(Failed::DrainTimeout),
        delivery: Delivery::Awaiting,
    };

    nothing_finishes(&mut attempts).await;

    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.in_flight(), vec![attempt(CALL, 1)]);
}

fn progress(percent: u8, message: &str) -> Progress {
    Progress {
        percent: Some(percent),
        message: message.to_owned(),
    }
}

/// An attempt whose handler holds on to its context, so the test can report progress through it.
async fn attempt_with_a_context(attempts: &mut Attempts, call: &str) -> Arc<Mutex<Option<Ctx>>> {
    let held = Arc::new(Mutex::new(None));
    let keep = Arc::clone(&held);
    started(
        attempts,
        call,
        1,
        handler(CREATE, move |ctx, _payload| {
            let keep = Arc::clone(&keep);
            async move {
                *keep.lock().expect("the test's own cell") = Some(ctx);
                std::future::pending().await
            }
        }),
    );
    tokio::task::yield_now().await;
    held
}

fn reporting(held: &Arc<Mutex<Option<Ctx>>>, percent: u8, message: &str) {
    held.lock()
        .expect("the test's own cell")
        .as_ref()
        .expect("the handler holds its context")
        .progress(Some(percent), message);
}

#[tokio::test(start_paused = true)]
async fn the_first_progress_of_an_attempt_is_due_at_once() {
    let mut attempts = Attempts::new(Time::runtime());
    let held = attempt_with_a_context(&mut attempts, CALL).await;

    reporting(&held, 10, "one");

    assert_eq!(
        attempts.next_progress_due(attempts.time.now()),
        Some(attempts.time.now())
    );
    assert_eq!(
        attempts.due_progress(attempts.time.now()),
        vec![(attempt(CALL, 1), progress(10, "one"))]
    );
    assert_eq!(attempts.due_progress(attempts.time.now()), Vec::new());
    assert_eq!(attempts.next_progress_due(attempts.time.now()), None);
}

#[tokio::test(start_paused = true)]
async fn progress_within_a_second_of_the_last_is_held_until_the_second_has_passed_and_the_latest_wins()
 {
    let mut attempts = Attempts::new(Time::runtime());
    let held = attempt_with_a_context(&mut attempts, CALL).await;
    reporting(&held, 10, "one");
    let first = attempts.time.now();
    attempts.due_progress(first);

    advance(Duration::from_millis(100)).await;
    reporting(&held, 20, "two");
    advance(Duration::from_millis(100)).await;
    reporting(&held, 30, "three");

    assert_eq!(attempts.due_progress(attempts.time.now()), Vec::new());
    assert_eq!(
        attempts.next_progress_due(attempts.time.now()),
        Some(first + Duration::from_secs(1))
    );
    advance(Duration::from_millis(799)).await;
    assert_eq!(attempts.due_progress(attempts.time.now()), Vec::new());
    advance(Duration::from_millis(1)).await;
    assert_eq!(
        attempts.due_progress(attempts.time.now()),
        vec![(attempt(CALL, 1), progress(30, "three"))]
    );
}

#[tokio::test(start_paused = true)]
async fn each_attempt_is_coalesced_on_its_own() {
    let mut attempts = Attempts::new(Time::runtime());
    let one = attempt_with_a_context(&mut attempts, CALL).await;
    let other = attempt_with_a_context(&mut attempts, OTHER_CALL).await;
    reporting(&one, 10, "one");
    attempts.due_progress(attempts.time.now());

    reporting(&one, 20, "one again");
    reporting(&other, 50, "other");

    assert_eq!(
        attempts.due_progress(attempts.time.now()),
        vec![(attempt(OTHER_CALL, 1), progress(50, "other"))]
    );
}

#[tokio::test(start_paused = true)]
async fn the_progress_of_an_attempt_that_ended_is_not_reported() {
    let mut attempts = Attempts::new(Time::runtime());
    let held = attempt_with_a_context(&mut attempts, CALL).await;
    reporting(&held, 10, "one");

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(attempts.due_progress(attempts.time.now()), Vec::new());
    assert_eq!(attempts.next_progress_due(attempts.time.now()), None);
}

#[tokio::test(start_paused = true)]
async fn an_attempt_no_handler_could_run_is_forgotten_at_once_when_the_node_says_it_is_gone() {
    let mut attempts = Attempts::new(Time::runtime());
    attempts
        .report_unrunnable(attempt(CALL, 1), Failed::NoHandler)
        .expect("a new attempt");

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(attempts.len(), 0);
    assert_eq!(due(&mut attempts), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_handler_that_finished_before_the_drain_timeout_keeps_the_result_it_answered() {
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));
    sleep(Duration::from_millis(1)).await;

    attempts.stop_for_drain(|_| true);

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"the request".to_vec())
        )]
    );
}

/// A handler that returns its cancellation once it was stopped and the test lets it.
fn returning_its_cancellation_once_released(release: &Arc<Notify>) -> Handler {
    let release = Arc::clone(release);
    handler(CREATE, move |ctx, _payload| {
        let release = Arc::clone(&release);
        async move {
            ctx.cancelled().await;
            release.notified().await;
            Handled::Cancelled
        }
    })
}

/// An attempt whose handler returned its cancellation after the deadline the SDK itself noticed.
async fn held_after_its_deadline() -> Attempts {
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        returning_its_cancellation_when_stopped(),
    );
    tokio::task::yield_now().await;
    advance(Duration::from_secs(DEADLINE - NOW)).await;
    nothing_finishes(&mut attempts).await;
    attempts
}

#[tokio::test(start_paused = true)]
async fn a_cancellation_returned_after_the_sdks_own_deadline_stop_stays_in_flight_unsent() {
    let mut attempts = held_after_its_deadline().await;

    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.in_flight(), vec![attempt(CALL, 1)]);
    assert_eq!(attempts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_is_reported_as_the_cancel_ack_once_the_node_asks_the_attempt_to_stop()
{
    let mut attempts = held_after_its_deadline().await;

    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: "no longer wanted".to_owned(),
        },
    );

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
    assert_eq!(attempts.in_flight(), vec![attempt(CALL, 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_is_dropped_with_its_slot_when_the_node_says_the_attempt_is_gone() {
    let mut attempts = held_after_its_deadline().await;

    attempts.gone(&attempt(CALL, 1));

    assert_eq!(due(&mut attempts), Vec::new());
    assert_eq!(attempts.in_flight(), Vec::<AttemptRef>::new());
    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_is_acknowledged_like_any_cancel_ack_and_frees_its_slot() {
    let mut attempts = held_after_its_deadline().await;
    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: String::new(),
        },
    );
    due(&mut attempts);

    let acknowledged = attempts.acknowledged(&attempt(CALL, 1), Ack::ACCEPTED);

    assert_eq!(acknowledged, Acknowledged::Accepted);
    assert_eq!(attempts.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_node_cancel_that_arrives_after_the_sdks_deadline_stop_but_before_the_handler_returns_is_acknowledged()
 {
    let release = Arc::new(Notify::new());
    let mut attempts = Attempts::new(Time::runtime());
    started(
        &mut attempts,
        CALL,
        1,
        returning_its_cancellation_once_released(&release),
    );
    attempts.stop(&attempt(CALL, 1), Cancelled::DeadlinePassed);
    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::Requested {
            reason: String::new(),
        },
    );
    release.notify_one();

    let finished = attempts.finish_next().await;

    assert_eq!(finished, Some(attempt(CALL, 1)));
    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_held_cancellation_whose_drain_timeout_passes_is_reported_failed_like_any_attempt_still_held()
 {
    let mut attempts = held_after_its_deadline().await;

    attempts.stop_for_drain(|_| true);

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Failed(Failed::DrainTimeout))]
    );
}

/// Starts an attempt whose deadline instant reads as `deadline` against the wall clock and whose node said it
/// has `left`, and returns whether its handler was told to stop after each of the given monotonic spans.
async fn stopped_after_each(
    deadline: SystemTime,
    left: Option<Duration>,
    spans: &[Duration],
) -> Vec<bool> {
    let mut attempts = Attempts::new(Time::runtime());
    let stopped = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stopped);
    let mut invoked = invoked(CALL, 1);
    invoked.details.deadline = deadline;
    invoked.time_left = left;
    attempts
        .start(
            invoked,
            handler(CREATE, move |ctx, _payload| {
                let seen = Arc::clone(&seen);
                async move {
                    ctx.cancelled().await;
                    seen.store(true, Ordering::SeqCst);
                    Handled::Response(Vec::new())
                }
            }),
        )
        .expect("a new attempt");
    tokio::task::yield_now().await;
    let mut told = Vec::new();
    for (index, span) in spans.iter().enumerate() {
        advance(*span).await;
        tokio::task::yield_now().await;
        if index + 1 == spans.len() {
            within_real_time("the stopped handler to finish", attempts.finish_next()).await;
        }
        told.push(stopped.load(Ordering::SeqCst));
    }
    told
}

#[tokio::test(start_paused = true)]
async fn a_handler_is_stopped_at_exactly_the_time_left_the_node_gave_and_not_before() {
    let told = stopped_after_each(
        at(DEADLINE),
        Some(Duration::from_secs(5)),
        &[Duration::from_millis(4_999), Duration::from_millis(1)],
    )
    .await;

    assert_eq!(told, vec![false, true]);
}

#[tokio::test(start_paused = true)]
async fn a_handler_whose_deadline_instant_the_wall_clock_reads_as_past_runs_to_the_end_of_its_time_left()
 {
    let told = stopped_after_each(
        at(NOW - 3_600),
        Some(Duration::from_secs(20)),
        &[
            Duration::ZERO,
            Duration::from_millis(19_999),
            Duration::from_millis(1),
        ],
    )
    .await;

    assert_eq!(told, vec![false, false, true]);
}

#[tokio::test(start_paused = true)]
async fn a_handler_whose_deadline_instant_the_wall_clock_reads_as_an_hour_away_is_stopped_at_its_time_left()
 {
    let told = stopped_after_each(
        at(NOW + 3_600),
        Some(Duration::from_secs(5)),
        &[Duration::from_millis(4_999), Duration::from_millis(1)],
    )
    .await;

    assert_eq!(told, vec![false, true]);
}

/// Starts an attempt that told it has `left` (and whose deadline instant reads as `deadline`), whose handler
/// answers `1` if it was already stopped when it ran its first poll, and `0` if not.
async fn answering_whether_stopped_on_its_first_poll(
    deadline: SystemTime,
    left: Option<Duration>,
) -> (Attempts, AttemptRef) {
    let mut attempts = Attempts::new(Time::runtime());
    let mut invoked = invoked(CALL, 1);
    invoked.details.deadline = deadline;
    invoked.time_left = left;
    attempts
        .start(
            invoked,
            handler(CREATE, |ctx, _payload| async move {
                Handled::Response(vec![u8::from(ctx.is_cancelled())])
            }),
        )
        .expect("a new attempt");
    let finished = within_real_time("the handler to finish", attempts.finish_next()).await;
    (attempts, finished.expect("the handler finished"))
}

#[tokio::test(start_paused = true)]
async fn a_handler_whose_time_left_is_zero_is_stopped_before_its_first_poll() {
    let (mut attempts, finished) =
        answering_whether_stopped_on_its_first_poll(at(DEADLINE), Some(Duration::ZERO)).await;

    assert_eq!(
        (finished, due(&mut attempts)),
        (
            attempt(CALL, 1),
            vec![(attempt(CALL, 1), Reported::Response(vec![1]))]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_handler_given_a_time_left_is_not_stopped_before_its_first_poll() {
    let (mut attempts, _finished) =
        answering_whether_stopped_on_its_first_poll(at(DEADLINE), Some(Duration::from_secs(5)))
            .await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Response(vec![0]))]
    );
}

#[tokio::test(start_paused = true)]
async fn a_handler_given_no_time_left_is_never_stopped_by_the_responder_whatever_its_wall_clock_says()
 {
    let mut attempts = Attempts::new(Time::runtime());
    let release = Arc::new(Notify::new());
    let mut invoked = invoked(CALL, 1);
    invoked.details.deadline = at(NOW - 3_600);
    invoked.time_left = None;
    let held = Arc::clone(&release);
    attempts
        .start(
            invoked,
            handler(CREATE, move |ctx, _payload| {
                let held = Arc::clone(&held);
                async move {
                    held.notified().await;
                    Handled::Response(vec![u8::from(ctx.is_cancelled())])
                }
            }),
        )
        .expect("a new attempt");
    tokio::task::yield_now().await;

    advance(Duration::from_hours(24)).await;
    tokio::task::yield_now().await;
    release.notify_one();
    within_real_time("the handler to finish", attempts.finish_next()).await;

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Response(vec![0]))]
    );
}

// ---- streaming attempts

/// Waits for the next handler to finish, and fails the test, saying so, when none does.
async fn finishing(attempts: &mut Attempts) -> Option<AttemptRef> {
    within_real_time("a handler to finish", attempts.finish_next()).await
}

fn sent(seq: u64, payload: &[u8]) -> Outbound {
    Outbound::Item {
        seq,
        payload: payload.to_vec(),
    }
}

fn start_stream(attempts: &mut Attempts, invoked: Invoked, handler: Handler) {
    attempts
        .start(invoked, handler)
        .expect("a new streaming attempt starts");
}

#[tokio::test(start_paused = true)]
async fn a_channel_handler_is_started_with_the_ends_of_its_stream_and_what_it_writes_is_due() {
    let mut attempts = Attempts::new(Time::runtime());
    let invoked = stream_invoked(CALL, 1, StreamKind::Channel, Some(b"first"), 4, 100);
    start_stream(&mut attempts, invoked, shouting(CHAT));

    attempts.stream_item(&attempt(CALL, 1), 2, b"second".to_vec());
    attempts.stream_half_close(&attempt(CALL, 1), 3);
    finishing(&mut attempts).await;

    assert_eq!(
        attempts.take_stream_frames(10),
        vec![
            (attempt(CALL, 1), sent(1, b"FIRST")),
            (attempt(CALL, 1), sent(2, b"SECOND")),
            (
                attempt(CALL, 1),
                Outbound::Credits {
                    items: 2,
                    bytes: 11
                }
            ),
        ]
    );
    assert!(!attempts.has_stream_backlog());
}

#[tokio::test(start_paused = true)]
async fn a_request_stream_handler_is_given_the_request_and_a_stream_request_handler_its_items() {
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(
            CALL,
            1,
            StreamKind::RequestStream,
            Some(b"the request"),
            1,
            100,
        ),
        request_streaming(WATCH, |_ctx, request, out| async move {
            out.send(request).await.expect("one credit");
            Handled::Response(Vec::new())
        }),
    );
    start_stream(
        &mut attempts,
        stream_invoked(OTHER_CALL, 1, StreamKind::StreamRequest, None, 0, 0),
        stream_requesting(SYNC, |_ctx, mut items| async move {
            let mut total = 0;
            while let Some(read) = items.next().await {
                match read {
                    Ok(item) => total += item.len(),
                    Err(error) => return Handled::Response(error.to_string().into_bytes()),
                }
            }
            Handled::Response(total.to_string().into_bytes())
        }),
    );
    attempts.stream_item(&attempt(OTHER_CALL, 1), 1, b"abc".to_vec());
    attempts.stream_item(&attempt(OTHER_CALL, 1), 2, b"de".to_vec());
    attempts.stream_half_close(&attempt(OTHER_CALL, 1), 3);
    finishing(&mut attempts).await;
    finishing(&mut attempts).await;

    assert_eq!(
        attempts.take_stream_frames(10),
        vec![
            (attempt(CALL, 1), sent(1, b"the request")),
            (
                attempt(OTHER_CALL, 1),
                Outbound::Credits { items: 2, bytes: 5 }
            ),
        ]
    );
    let mut results = due(&mut attempts);
    results.sort_by_key(|(attempt, _)| attempt.call_id.to_string());
    assert_eq!(
        results,
        vec![
            (attempt(CALL, 1), Reported::Response(Vec::new())),
            (attempt(OTHER_CALL, 1), Reported::Response(b"5".to_vec())),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn an_invocation_of_another_pattern_than_its_handler_serves_runs_nothing_and_fails_the_attempt()
 {
    let ran = Arc::new(AtomicBool::new(false));
    let marking = |ran: &Arc<AtomicBool>| {
        let ran = Arc::clone(ran);
        move |_ctx: Ctx, _items, _out| {
            ran.store(true, Ordering::SeqCst);
            async move { Handled::Response(Vec::new()) }
        }
    };
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(CALL, 1, StreamKind::RequestStream, Some(b"r"), 1, 1),
        channelling(CHAT, marking(&ran)),
    );
    start_stream(
        &mut attempts,
        stream_invoked(OTHER_CALL, 1, StreamKind::Channel, None, 1, 1),
        echoing(CREATE),
    );
    attempts
        .start(
            invoked("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75", 1),
            channelling(CHAT, marking(&ran)),
        )
        .expect("a new attempt");

    let mut results = due(&mut attempts);
    results.sort_by_key(|(attempt, _)| attempt.call_id.to_string());

    assert!(!ran.load(Ordering::SeqCst), "no handler ran");
    assert_eq!(
        results,
        vec![
            (attempt(CALL, 1), Reported::Failed(Failed::WrongPattern)),
            (
                attempt(OTHER_CALL, 1),
                Reported::Failed(Failed::WrongPattern)
            ),
            (
                attempt("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75", 1),
                Reported::Failed(Failed::WrongPattern)
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_result_of_a_streaming_attempt_waits_until_every_item_before_it_was_taken() {
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(CALL, 1, StreamKind::RequestStream, Some(b"r"), 2, 10),
        request_streaming(WATCH, |_ctx, _request, out| async move {
            out.send(b"a".to_vec()).await.expect("credit");
            out.send(b"b".to_vec()).await.expect("credit");
            Handled::Response(Vec::new())
        }),
    );
    start_stream(
        &mut attempts,
        stream_invoked(OTHER_CALL, 1, StreamKind::RequestStream, Some(b"r"), 0, 0),
        request_streaming(WATCH, |_ctx, _request, _out| async move {
            Handled::Response(b"no items".to_vec())
        }),
    );
    finishing(&mut attempts).await;
    finishing(&mut attempts).await;

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(OTHER_CALL, 1),
            Reported::Response(b"no items".to_vec())
        )],
        "the attempt with nothing to write is reported, the other waits for its items"
    );
    assert_eq!(
        attempts.take_stream_frames(1),
        vec![(attempt(CALL, 1), sent(1, b"a"))]
    );
    assert_eq!(due(&mut attempts), Vec::new(), "an item still waits");
    assert_eq!(
        attempts.take_stream_frames(1),
        vec![(attempt(CALL, 1), sent(2, b"b"))]
    );
    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Response(Vec::new()))]
    );
}

#[tokio::test(start_paused = true)]
async fn stream_frames_come_one_attempt_at_a_time_in_attempt_order_within_the_room_given() {
    let mut attempts = Attempts::new(Time::runtime());
    for call in [OTHER_CALL, CALL] {
        start_stream(
            &mut attempts,
            stream_invoked(call, 1, StreamKind::RequestStream, Some(b"r"), 3, 10),
            request_streaming(WATCH, |_ctx, _request, out| async move {
                out.send(b"x".to_vec()).await.expect("credit");
                out.send(b"y".to_vec()).await.expect("credit");
                tokio::task::yield_now().await;
                Handled::Response(Vec::new())
            }),
        );
    }
    finishing(&mut attempts).await;
    finishing(&mut attempts).await;

    assert!(attempts.has_stream_backlog());
    assert_eq!(
        attempts.take_stream_frames(3),
        vec![
            (attempt(CALL, 1), sent(1, b"x")),
            (attempt(CALL, 1), sent(2, b"y")),
            (attempt(OTHER_CALL, 1), sent(1, b"x")),
        ]
    );
    assert_eq!(
        attempts.take_stream_frames(3),
        vec![(attempt(OTHER_CALL, 1), sent(2, b"y"))]
    );
    assert!(!attempts.has_stream_backlog());
}

#[tokio::test(start_paused = true)]
async fn frames_of_a_stream_for_an_attempt_nobody_runs_or_a_unary_one_change_nothing() {
    let (logs, _guard) = captured();
    let mut attempts = Attempts::new(Time::runtime());
    started(&mut attempts, CALL, 1, echoing(CREATE));

    attempts.stream_item(&attempt(OTHER_CALL, 1), 1, b"x".to_vec());
    attempts.stream_credits(&attempt(CALL, 1), 1, 1);
    attempts.stream_item(&attempt(CALL, 1), 1, b"x".to_vec());
    attempts.stream_half_close(&attempt(CALL, 1), 1);

    assert_eq!(attempts.take_stream_frames(10), Vec::new());
    assert!(!attempts.has_stream_backlog());
    assert_eq!(attempts.in_flight(), vec![attempt(CALL, 1)]);
    assert!(
        logs.text().contains("no stream"),
        "the frames are logged as the ignored ones they are: {}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn the_grant_of_the_caller_lets_a_waiting_handler_send() {
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(CALL, 1, StreamKind::RequestStream, Some(b"r"), 0, 0),
        request_streaming(WATCH, |_ctx, _request, out| async move {
            out.send(b"granted".to_vec()).await.expect("credit comes");
            Handled::Response(Vec::new())
        }),
    );
    nothing_finishes(&mut attempts).await;
    assert_eq!(attempts.take_stream_frames(10), Vec::new());

    attempts.stream_credits(&attempt(CALL, 1), 1, 7);
    finishing(&mut attempts).await;

    assert_eq!(
        attempts.take_stream_frames(10),
        vec![(attempt(CALL, 1), sent(1, b"granted"))]
    );
}

#[tokio::test(start_paused = true)]
async fn aborting_the_streams_stops_their_handlers_forgets_their_attempts_and_leaves_the_unary_ones()
 {
    let release = Arc::new(Notify::new());
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(CALL, 1, StreamKind::Channel, None, 4, 100),
        channelling(CHAT, |ctx, _items, out| async move {
            let why = ctx.cancelled().await;
            let sent = out.send(b"too late".to_vec()).await;
            Handled::Response(format!("{why}; {sent:?}").into_bytes())
        }),
    );
    start_stream(
        &mut attempts,
        stream_invoked(OTHER_CALL, 1, StreamKind::Channel, Some(b"queued"), 4, 100),
        shouting(CHAT),
    );
    started(
        &mut attempts,
        "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75",
        1,
        waiting_for(&release),
    );
    tokio::task::yield_now().await;

    attempts.abort_streams();

    assert_eq!(
        attempts.in_flight(),
        vec![attempt("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75", 1)],
        "only the unary attempt is still held"
    );
    assert_eq!(
        attempts.take_stream_frames(10),
        Vec::new(),
        "what was queued is discarded"
    );
    assert!(!attempts.has_stream_backlog());
    release.notify_one();
    let finished = finishing(&mut attempts).await;
    assert_eq!(
        finished,
        Some(attempt("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75", 1)),
        "the handlers of the streams finish into nothing; the unary one is reported"
    );
    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt("c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e75", 1),
            Reported::Response(b"the request".to_vec())
        )]
    );
    assert_eq!(attempts.take_stream_frames(10), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn the_handler_of_an_aborted_stream_is_told_the_session_was_lost_and_cannot_write() {
    let told = Arc::new(Mutex::new(None));
    let record = Arc::clone(&told);
    let mut attempts = Attempts::new(Time::runtime());
    start_stream(
        &mut attempts,
        stream_invoked(CALL, 1, StreamKind::Channel, None, 4, 100),
        channelling(CHAT, move |ctx, mut items, out| {
            let record = Arc::clone(&record);
            async move {
                let why = ctx.cancelled().await;
                let read = items.next().await;
                let sent = out.send(b"x".to_vec()).await;
                *record.lock().expect("the test's own record") = Some((why, read, sent));
                Handled::Response(Vec::new())
            }
        }),
    );
    tokio::task::yield_now().await;

    attempts.abort_streams();
    within_real_time("the handler to finish", async {
        while told.lock().expect("the test's own record").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await;

    let (why, read, sent) = told
        .lock()
        .expect("the test's own record")
        .take()
        .expect("the handler recorded");
    assert_eq!(why, Cancelled::SessionLost);
    assert_eq!(
        read,
        Some(Err(crate::responder::stream::IncomingError::Stopped(
            Cancelled::SessionLost
        )))
    );
    assert_eq!(
        sent,
        Err(crate::responder::stream::SendError::Stopped(
            Cancelled::SessionLost
        ))
    );
    assert_eq!(attempts.take_stream_frames(10), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_stream_counts_as_the_node_asking_for_the_stop_so_a_held_cancellation_is_released()
 {
    let mut attempts = Attempts::new(Time::runtime());
    let mut late = stream_invoked(CALL, 1, StreamKind::Channel, None, 1, 1);
    late.details.deadline = at(NOW - 1);
    late.time_left = Some(Duration::ZERO);
    start_stream(
        &mut attempts,
        late,
        channelling(CHAT, |ctx, _items, _out| async move {
            ctx.cancelled().await;
            Handled::Cancelled
        }),
    );
    nothing_finishes(&mut attempts).await;
    assert_eq!(
        due(&mut attempts),
        Vec::new(),
        "held: nothing asked for the stop"
    );

    attempts.stop(
        &attempt(CALL, 1),
        Cancelled::StreamEnded {
            code: crate::codes::OutcomeCode::StreamInterrupted,
            detail_code: String::new(),
        },
    );

    assert_eq!(
        due(&mut attempts),
        vec![(attempt(CALL, 1), Reported::Cancelled)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_handler_runs_in_the_trace_the_invocation_names() {
    use opentelemetry::Context;
    use opentelemetry::trace::TraceContextExt as _;
    use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

    let mut attempts = Attempts::new(Time::runtime());
    let seeing_its_trace = handler(CREATE, |_ctx, _payload| async move {
        let current = Context::current();
        let span = current.span();
        Handled::Response(span.span_context().trace_id().to_string().into_bytes())
    });
    let traced = Invoked {
        trace: Some(TraceContext {
            traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
            ..TraceContext::default()
        }),
        ..invoked(CALL, 1)
    };
    attempts
        .start(traced, seeing_its_trace)
        .expect("the attempt starts");

    let _finished = attempts.finish_next().await;

    assert_eq!(
        due(&mut attempts),
        vec![(
            attempt(CALL, 1),
            Reported::Response(b"0af7651916cd43dd8448eb211c80319c".to_vec())
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn what_a_handler_does_before_its_future_is_returned_is_in_its_trace_and_its_span_is_an_error_when_it_was_cancelled()
 {
    use opentelemetry::Context;
    use opentelemetry::trace::TraceContextExt as _;
    use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;

    let exporter = crate::test_support::recording();
    let mut attempts = Attempts::new(Time::runtime());
    let seen = Arc::new(Mutex::new(None));
    let seeing = Arc::clone(&seen);
    let cancelled = handler(CREATE, move |_ctx, _payload| {
        *seeing.lock().unwrap() = Some(Context::current().span().span_context().trace_id());
        async move { Handled::Cancelled }
    });
    let traced = Invoked {
        trace: Some(TraceContext {
            traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
            ..TraceContext::default()
        }),
        ..invoked(CALL, 1)
    };
    attempts
        .start(traced, cancelled)
        .expect("the attempt starts");

    let _finished = attempts.finish_next().await;

    assert_eq!(
        seen.lock().unwrap().map(|id| id.to_string()),
        Some("0af7651916cd43dd8448eb211c80319c".to_owned()),
        "built inside the context"
    );
    let spans = exporter.get_finished_spans().unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(
        spans[0].status,
        opentelemetry::trace::Status::error("the handler stopped because its call was cancelled")
    );
}
