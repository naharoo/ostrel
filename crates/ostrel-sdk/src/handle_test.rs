use std::pin::Pin;
use std::sync::Mutex;

use futures_core::Stream;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted as AcceptedFrame, CallStatus, cancel_request, invoke_server_frame::Frame,
};
use tokio::sync::mpsc::{Receiver, channel};
use tokio::time::Duration;
use tonic::Code;

use super::*;
use crate::backoff::{Draw, ReconnectBackoff};
use crate::codes::{Executed, OutcomeCode};
use crate::config::{ClientId, ClientSecret, Credentials};
use crate::conversation::{Conversation, KEEPALIVE_INTERVAL, MISSED_KEEPALIVES, ServerFrames};
use crate::gateway::Gateway;
use crate::outcome::{Completion, Interruption, ProtocolViolation, ServerFrameKind, StreamBroken};
use crate::rpc_code::RpcCode;
use crate::snapshot::CallState;
use crate::test_support::{
    Answer, FakeGateway, NOW, accepted, accepted_call, accepted_every, at, branch, branch_ended,
    branch_result, call_stream, carrying, decided, failed, keepalive, logging, moved, no_assertion,
    progress, progress_of, responded, then_silent, within_real_time,
};
use crate::time::Time;
use crate::token::{ClientTokens, EndpointAnswer, TokenError, TokenSource};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const ANOTHER_CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";
/// Thirty seconds after the tests' own now, which is the deadline every accepted call below carries.
const DEADLINE: u64 = NOW + 30;

fn call_id() -> CallId {
    CALL.parse().expect("the test's own call id")
}

fn tokens() -> ClientTokens {
    ClientTokens::new(
        Credentials::ClientSecret {
            client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        TokenSource {
            read_file: no_assertion(),
            ask: Arc::new(|_form| {
                Box::pin(async {
                    Ok(EndpointAnswer {
                        status: 200,
                        body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
                    })
                })
            }),
        },
        &Time::runtime(),
    )
}

fn no_tokens() -> ClientTokens {
    ClientTokens::new(
        Credentials::ClientSecret {
            client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        TokenSource {
            read_file: no_assertion(),
            ask: Arc::new(|_form| {
                Box::pin(async { Err(TokenError::UnexpectedStatus { status: 503 }) })
            }),
        },
        &Time::runtime(),
    )
}

/// A backoff that records the window every wait was drawn below and waits the whole of it.
fn recording(windows: &Arc<Mutex<Vec<Duration>>>) -> ReconnectBackoff {
    let seen = Arc::clone(windows);
    let draw: Draw = Arc::new(move |window| {
        seen.lock().expect("the test's own windows").push(window);
        window
    });
    ReconnectBackoff::drawn_by(draw)
}

fn gateway(
    fake: &Arc<FakeGateway>,
    backoff: ReconnectBackoff,
    tokens: ClientTokens,
) -> Arc<Gateway> {
    Arc::new(Gateway::new(
        fake.rpcs(),
        tokens,
        backoff,
        Time::runtime().with_wall(|| at(NOW)),
    ))
}

fn no_wait() -> ReconnectBackoff {
    ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO))
}

/// A handle on a call Ostrel accepted, waiting on `frames`, with the detaches of that stream.
fn waiting_on(gateway: Arc<Gateway>, frames: ServerFrames) -> (CallHandle, Receiver<()>) {
    let (detach, signals) = channel(1);
    let handle = CallHandle::accepted(
        gateway,
        accepted_call(call_id(), at(DEADLINE)),
        Conversation::new(frames, detach, Time::runtime()),
    );
    (handle, signals)
}

#[tokio::test(start_paused = true)]
async fn a_handle_names_the_call_ostrel_accepted() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    assert_eq!(handle.call_id(), call_id());
    assert_eq!(handle.deadline(), at(DEADLINE));
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_stream_carries_its_final_frame_answers_with_it() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(vec![responded(b"the response")]));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(fake.attachments().len(), 0, "nothing re-attached");
}

#[tokio::test(start_paused = true)]
async fn progress_and_keepalives_do_not_end_the_wait() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            progress(),
            keepalive(),
            progress(),
            responded(b"the response"),
        ]),
    );

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_stream_breaks_after_it_was_accepted_re_attaches_with_the_remaining_deadline()
{
    let _logging = logging();
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    let attachments = fake.attachments();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].call_id, CALL);
    assert_eq!(
        attachments[0].timeout,
        Some(prost_types::Duration {
            seconds: 30,
            nanos: 0
        }),
        "what is left of the original deadline"
    );
}

#[tokio::test(start_paused = true)]
async fn a_moved_call_re_attaches_rather_than_failing() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(vec![moved("DRAINING")]));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(fake.attachments().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_misses_three_keepalives_re_attaches() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, then_silent(Vec::new()));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(
        fake.attachments().len(),
        1,
        "the silence of {MISSED_KEEPALIVES} keepalives of {KEEPALIVE_INTERVAL:?} broke the stream"
    );
}

#[tokio::test(start_paused = true)]
async fn a_re_attached_stream_is_broken_after_three_of_the_intervals_its_own_accepted_frame_named()
{
    let one_second = prost_types::Duration {
        seconds: 1,
        nanos: 0,
    };
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::Silent(vec![accepted_every(call_id(), at(DEADLINE), one_second)]),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, then_silent(Vec::new()));
    let started = tokio::time::Instant::now();

    let completion = within_real_time("the call ends", handle.result()).await;

    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
    assert_eq!(fake.attachments().len(), 2);
    assert_eq!(
        started.elapsed(),
        KEEPALIVE_INTERVAL * MISSED_KEEPALIVES + Duration::from_secs(1) * MISSED_KEEPALIVES,
        "the first stream was silent for the default interval three times, the re-attached one for the interval \
         its own Accepted named"
    );
}

#[tokio::test(start_paused = true)]
async fn each_re_attach_of_one_call_waits_in_a_wider_window_than_the_last() {
    let windows = Arc::new(Mutex::new(Vec::new()));
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::Closing(Vec::new()),
        Answer::Closing(Vec::new()),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = gateway(&fake, recording(&windows), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(
        *windows.lock().expect("the test's own windows"),
        vec![
            Duration::from_millis(100),
            Duration::from_millis(200),
            Duration::from_millis(400),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_whose_deadline_has_passed_never_re_attaches() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = Arc::new(Gateway::new(
        fake.rpcs(),
        tokens(),
        no_wait(),
        Time::runtime().with_wall(|| at(DEADLINE)),
    ));
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a call whose deadline passed failed, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    assert_eq!(fake.attachments().len(), 0, "nothing was attached");
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_the_gateway_refuses_for_a_transient_reason_is_tried_again() {
    let _logging = logging();
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::Refused(Code::Unavailable, "the node is draining"),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(fake.attachments().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_whose_connection_was_cancelled_is_tried_again() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::Refused(Code::Cancelled, "operation was canceled"),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(fake.attachments().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_the_gateway_refuses_for_good_reaches_the_caller() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Refused(
        Code::PermissionDenied,
        "the caller may not attach",
    )]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a refused re-attach failed the call, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Reattach {
            cause: StreamBroken::Rpc {
                code: RpcCode::PermissionDenied,
                message: "the caller may not attach".to_owned()
            }
        })
    );
    assert_eq!(fake.attachments().len(), 1, "it was tried once");
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_cannot_authenticate_a_re_attach_reports_it() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), no_tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a re-attach with no token failed the call, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        failure.executed(),
        Executed::Unknown,
        "the call was accepted, so the caller knows nothing of whether it ran"
    );
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::AttachUnauthenticated {
            cause: TokenError::UnexpectedStatus { status: 503 }
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_accepts_one_call_twice_on_one_stream_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(vec![accepted(call_id(), at(DEADLINE))]));

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a call accepted twice failed, got {completion:?}");
    };
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(ProtocolViolation::AcceptedTwice))
    );
}

#[tokio::test(start_paused = true)]
async fn a_gateway_that_attaches_the_caller_to_another_call_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        Frame::Accepted(AcceptedFrame {
            call_id: ANOTHER_CALL.to_owned(),
            attached: true,
            deadline: Some(at(DEADLINE).into()),
            ..AcceptedFrame::default()
        }),
        responded(b"another call's response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("an attachment to another call failed, got {completion:?}");
    };
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::AttachedAnotherCall {
                call_id: ANOTHER_CALL.to_owned()
            }
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_call_reaches_the_gateway_with_the_reason_it_was_given()
-> Result<(), RpcFailed> {
    let fake = FakeGateway::answering(Vec::new()).reporting(vec![Ok(CallStatus {
        call_id: CALL.to_owned(),
        op: "acme.orders.v1.Orders/Create".to_owned(),
        state: CallState::Completed.into(),
        cancel_requested: true,
        ..CallStatus::default()
    })]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, then_silent(Vec::new()));

    let snapshot = handle
        .cancel(CancelReason::try_from("the user aborted".to_owned()).expect("a reason"))
        .await?;

    assert!(snapshot.cancel_requested());
    let cancels = fake.cancels();
    assert_eq!(cancels.len(), 1);
    assert_eq!(
        cancels[0].selector,
        Some(cancel_request::Selector::CallId(CALL.to_owned()))
    );
    assert_eq!(cancels[0].reason, "the user aborted");
    assert_eq!(cancels[0].on_behalf_of, "", "the client token attaches");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn detaching_leaves_the_call_running() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, mut signals) = waiting_on(gateway, then_silent(Vec::new()));

    handle.detach().await;

    assert_eq!(signals.recv().await, Some(()), "the gateway was told");
    assert_eq!(fake.cancels().len(), 0, "and nothing was cancelled");
    assert_eq!(fake.attachments().len(), 0, "and nothing re-attached");
}

#[tokio::test(start_paused = true)]
async fn a_call_that_failed_on_its_own_stream_is_not_re_attached() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![failed(OutcomeCode::ResponderFailed, Executed::Yes)]),
    );

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a responder that failed is a failed call, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::ResponderFailed);
    assert_eq!(failure.interruption(), None, "Ostrel decided it");
    assert_eq!(fake.attachments().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_handle_reports_an_attachment_and_a_deprecated_op() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(gateway, then_silent(Vec::new()));

    assert!(!handle.attached());
    assert!(!handle.is_deprecated());
    assert!(
        format!("{handle:?}").contains(CALL),
        "a handle prints the call it is on: {handle:?}"
    );
}

/// A gateway whose wall clock moves with the paused clock of the test, as the wall clock of a real process moves
/// with time, so that what is left of a call's deadline shrinks while attempts are waited out.
fn ticking(fake: &Arc<FakeGateway>) -> Arc<Gateway> {
    let start = tokio::time::Instant::now();
    Arc::new(Gateway::new(
        fake.rpcs(),
        tokens(),
        no_wait(),
        Time::runtime().with_wall(move || at(NOW) + start.elapsed()),
    ))
}

/// `count` attaches no node ever answers.
fn silent_attaches(count: usize) -> Vec<Answer> {
    (0..count).map(|_| Answer::NeverAnswers).collect()
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_nobody_answers_is_tried_again_after_each_attempt_s_own_bound_and_ends_at_the_call_s_deadline()
 {
    let fake = FakeGateway::answering(Vec::new()).attaching(silent_attaches(3));
    let gateway = ticking(&fake);
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));
    let started = tokio::time::Instant::now();

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a re-attach that never answered ended the call, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    assert_eq!(
        fake.attachments().len(),
        3,
        "an attempt of 10 seconds, three times in the 30 seconds the call has"
    );
    assert_eq!(started.elapsed(), Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_nobody_answers_does_not_spend_the_deadline_the_next_attach_answers_in() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::NeverAnswers,
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = ticking(&fake);
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));
    let started = tokio::time::Instant::now();

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(fake.attachments().len(), 2);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_nobody_answers_gives_the_shared_connection_up_so_the_next_one_uses_a_new_connection()
 {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::NeverAnswers,
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = ticking(&fake);
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    within_real_time("the call ends", handle.result()).await;

    assert_eq!(fake.abandonments(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_the_gateway_refused_does_not_give_the_connection_up() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![
        Answer::Refused(Code::Unavailable, "tcp connect error"),
        Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ]),
    ]);
    let gateway = ticking(&fake);
    let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));

    within_real_time("the call ends", handle.result()).await;

    assert_eq!(fake.attachments().len(), 2);
    assert_eq!(fake.abandonments(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_re_attach_nobody_answers_for_a_call_with_less_time_than_an_attempt_ends_at_its_deadline()
{
    let fake = FakeGateway::answering(Vec::new()).attaching(silent_attaches(2));
    let gateway = ticking(&fake);
    let (detach, _signals) = channel(1);
    let handle = CallHandle::accepted(
        gateway,
        accepted_call(call_id(), at(NOW + 4)),
        Conversation::new(carrying(Vec::new()), detach, Time::runtime()),
    );
    let started = tokio::time::Instant::now();

    let completion = within_real_time("the call ends", handle.result()).await;

    let Completion::Failed(failure) = completion else {
        panic!("a call with no time left ended, got {completion:?}");
    };
    assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    assert_eq!(fake.attachments().len(), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(4));
}

#[test]
fn only_a_refusal_a_later_re_attach_may_pass_is_tried_again() {
    assert_eq!(
        retry_of(RpcFailed::Refused {
            code: RpcCode::Unavailable,
            message: "the node is draining".to_owned()
        }),
        Retry::Again
    );
    assert_eq!(
        retry_of(RpcFailed::Refused {
            code: RpcCode::PermissionDenied,
            message: "the caller may not attach".to_owned()
        }),
        Retry::Never(Interruption::Reattach {
            cause: StreamBroken::Rpc {
                code: RpcCode::PermissionDenied,
                message: "the caller may not attach".to_owned()
            }
        })
    );
    assert_eq!(
        retry_of(RpcFailed::NoToken(TokenError::UnexpectedStatus {
            status: 503
        })),
        Retry::Never(Interruption::AttachUnauthenticated {
            cause: TokenError::UnexpectedStatus { status: 503 }
        })
    );
    assert_eq!(
        retry_of(RpcFailed::Violated(ProtocolViolation::EmptyFrame)),
        Retry::Never(Interruption::Protocol(ProtocolViolation::EmptyFrame))
    );
}

#[tokio::test(start_paused = true)]
async fn detaching_from_a_stream_the_gateway_already_closed_affects_nothing() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, signals) = waiting_on(gateway, carrying(Vec::new()));
    drop(signals);

    handle.detach().await;

    assert_eq!(fake.cancels().len(), 0);
}

#[test]
fn what_is_left_of_a_deadline_is_rounded_down_to_whole_microseconds() {
    assert_eq!(
        whole_microseconds(Duration::new(27, 631_443_709)),
        Some(Duration::new(27, 631_443_000))
    );
}

#[test]
fn a_whole_number_of_microseconds_is_left_as_it_is() {
    assert_eq!(
        whole_microseconds(Duration::from_micros(1_500)),
        Some(Duration::from_micros(1_500))
    );
}

#[test]
fn less_than_a_microsecond_left_is_nothing_left() {
    assert_eq!(whole_microseconds(Duration::from_nanos(999)), None);
}

fn report(percent: u8, message: &str) -> ProgressReport {
    ProgressReport::new(Some(percent), message, None)
}

/// Waits on `handle` and answers what it reported to the observer, in order, and how the call ended.
async fn reported_while_waiting(handle: CallHandle) -> (Vec<ProgressReport>, Completion) {
    let mut reports = Vec::new();
    let completion = handle.result_reporting(|report| reports.push(report)).await;
    (reports, completion)
}

#[tokio::test(start_paused = true)]
async fn reports_reach_the_observer_in_the_order_they_were_sent_and_the_last_one_last() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            progress_of(Some(10), "reading", None),
            keepalive(),
            progress_of(Some(60), "writing", None),
            progress_of(Some(90), "closing", None),
            responded(b"the response"),
        ]),
    );

    let (reports, completion) = reported_while_waiting(handle).await;

    assert_eq!(
        reports,
        vec![
            report(10, "reading"),
            report(60, "writing"),
            report(90, "closing")
        ]
    );
    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
}

#[tokio::test(start_paused = true)]
async fn no_report_is_delivered_after_the_result() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            progress_of(Some(10), "reading", None),
            responded(b"the response"),
            progress_of(Some(99), "after the end", None),
        ]),
    );

    let (reports, completion) = reported_while_waiting(handle).await;

    assert_eq!(reports, vec![report(10, "reading")]);
    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
}

#[tokio::test(start_paused = true)]
async fn the_report_a_re_attached_stream_repeats_is_delivered_once_and_the_next_one_is_too() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        progress_of(Some(50), "writing", None),
        progress_of(Some(20), "writing again", None),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            progress_of(Some(10), "reading", None),
            progress_of(Some(50), "writing", None),
        ]),
    );

    let (reports, completion) = reported_while_waiting(handle).await;

    assert_eq!(
        reports,
        vec![
            report(10, "reading"),
            report(50, "writing"),
            report(20, "writing again")
        ],
        "the repeat of the report delivered last is dropped, a lower percent after it is news"
    );
    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
    assert_eq!(fake.attachments().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_new_message_at_the_same_percent_is_a_new_report() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        progress_of(Some(10), "still reading", None),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![progress_of(Some(10), "reading", None)]),
    );

    let (reports, _completion) = reported_while_waiting(handle).await;

    assert_eq!(
        reports,
        vec![report(10, "reading"), report(10, "still reading")]
    );
}

#[tokio::test(start_paused = true)]
async fn a_report_above_a_hundred_ends_the_wait_with_the_violation_and_is_not_delivered() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            progress_of(Some(10), "reading", None),
            progress_of(Some(101), "too far", None),
            responded(b"the response"),
        ]),
    );

    let (reports, completion) = reported_while_waiting(handle).await;

    assert_eq!(reports, vec![report(10, "reading")]);
    assert_eq!(
        completion,
        Completion::Failed(Failure::interrupted(Interruption::Protocol(
            ProtocolViolation::ProgressOutOfRange { percent: 101 }
        )))
    );
}

fn broadcasting_on(gateway: Arc<Gateway>, frames: ServerFrames) -> (BroadcastHandle, Receiver<()>) {
    let (handle, signals) = waiting_on(gateway, frames);
    (handle.broadcasting(), signals)
}

fn won(group: &str, payload: &[u8]) -> BranchResult {
    BranchResult::new(group, Completion::Response(payload.to_vec()))
}

fn violated(violation: ProtocolViolation) -> Completion {
    Completion::Failed(Failure::interrupted(Interruption::Protocol(violation)))
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_yields_each_branch_as_its_frame_arrives_and_then_the_decided_call() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            keepalive(),
            branch(branch_ended("west", OutcomeCode::ResponderLost)),
            decided(
                b"one",
                vec![
                    branch_result("east", b"one"),
                    branch_ended("west", OutcomeCode::ResponderLost),
                ],
            ),
        ]),
    );

    let first = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    let second = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    let end = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(
        second.map(|branch| branch.group().to_owned()),
        Some("west".to_owned())
    );
    assert_eq!(end, None);
    assert_eq!(collected.outcome(), &Completion::Response(b"one".to_vec()));
    assert_eq!(
        collected
            .branches()
            .iter()
            .map(BranchResult::group)
            .collect::<Vec<_>>(),
        vec!["east", "west"]
    );
    assert_eq!(collected.branches()[0], won("east", b"one"));
    assert_eq!(fake.attachments().len(), 0, "nothing re-attached");
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_only_collects_gets_every_branch_of_the_final_frame_in_its_order() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("west", b"two")),
            branch(branch_result("east", b"one")),
            decided(
                b"one",
                vec![branch_result("east", b"one"), branch_result("west", b"two")],
            ),
        ]),
    );

    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(
        collected,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        ),
        "the branches come in the order of the dispatch the final frame lists, not of arrival"
    );
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_decided_with_no_branch_collects_none() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![failed(OutcomeCode::Incomplete, Executed::No)]),
    );

    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(collected.branches(), &[]);
    assert!(matches!(
        collected.outcome(),
        Completion::Failed(failure) if failure.code() == OutcomeCode::Incomplete
    ));
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_without_branches_ends_the_call_and_leaves_the_branches_received_with_the_caller()
 {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            branch(branch_result("west", b"two")),
            failed(OutcomeCode::DeadlineExceeded, Executed::Unknown),
        ]),
    );

    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(
        collected.branches(),
        &[won("east", b"one"), won("west", b"two")]
    );
    assert!(
        matches!(
            collected.outcome(),
            Completion::Failed(failure)
                if failure.code() == OutcomeCode::DeadlineExceeded && failure.interruption().is_none()
        ),
        "the call's own outcome stands, got {:?}",
        collected.outcome()
    );
}

#[tokio::test(start_paused = true)]
async fn a_branchless_final_frame_leaves_the_branches_a_caller_read_one_by_one_as_they_were_yielded()
 {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            failed(OutcomeCode::DeadlineExceeded, Executed::Unknown),
        ]),
    );

    assert_eq!(
        within_real_time(
            "the next branch ends or the call is decided",
            handle.next_branch()
        )
        .await,
        Some(won("east", b"one"))
    );
    assert_eq!(
        within_real_time(
            "the next branch ends or the call is decided",
            handle.next_branch()
        )
        .await,
        None
    );
    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(collected.branches(), &[won("east", b"one")]);
}

#[tokio::test(start_paused = true)]
async fn a_branchless_final_frame_after_no_frame_ends_the_call_with_no_branch() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![failed(
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
        )]),
    );

    let collected = within_real_time("the Broadcast is collected", handle.collect()).await;

    assert_eq!(collected.branches(), &[]);
    assert!(matches!(
        collected.outcome(),
        Completion::Failed(failure)
            if failure.code() == OutcomeCode::DeadlineExceeded && failure.interruption().is_none()
    ));
}

#[tokio::test(start_paused = true)]
async fn a_dropped_broadcast_handle_reads_and_writes_nothing_more() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (writer, frames) = call_stream();
    let (mut handle, mut signals) = broadcasting_on(gateway, frames);
    writer.writes(branch(branch_result("east", b"one"))).await;

    let first = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    assert_eq!(first, Some(won("east", b"one")));
    assert!(
        !writer.is_dropped(),
        "the stream is still held while the handle is"
    );
    drop(handle);

    assert!(writer.is_dropped(), "the stream is no longer read");
    assert_eq!(
        signals.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected),
        "no detach was written, and the stream's own end of it is gone with the handle"
    );
    assert_eq!(fake.attachments().len(), 0);
    assert_eq!(fake.cancels().len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_branch_a_re_attached_stream_repeats_is_yielded_once() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        branch(branch_result("west", b"two")),
        decided(
            b"one",
            vec![branch_result("east", b"one"), branch_result("west", b"two")],
        ),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![branch(branch_result("east", b"one"))]),
    );

    let first = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    let second = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;
    let end = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(second, Some(won("west", b"two")));
    assert_eq!(end, None, "east is not yielded a second time");
    assert_eq!(fake.attachments().len(), 1);
    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

async fn next_of(stream: &mut BranchStream) -> Option<BranchResult> {
    std::future::poll_fn(|cx| Stream::poll_next(Pin::new(&mut *stream), cx)).await
}

fn streaming_on(gateway: Arc<Gateway>, frames: ServerFrames) -> (BranchStream, Receiver<()>) {
    let (handle, signals) = broadcasting_on(gateway, frames);
    (handle.into_stream(ProgressObserver::default()), signals)
}

#[tokio::test(start_paused = true)]
async fn a_stream_of_branches_yields_a_branch_a_re_attached_stream_repeats_once_and_then_ends() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"one")),
        branch(branch_result("west", b"two")),
        decided(
            b"one",
            vec![branch_result("east", b"one"), branch_result("west", b"two")],
        ),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut stream, _signals) = streaming_on(
        gateway,
        carrying(vec![branch(branch_result("east", b"one"))]),
    );

    let first = next_of(&mut stream).await;
    let second = next_of(&mut stream).await;
    let end = next_of(&mut stream).await;
    let after_the_end = next_of(&mut stream).await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(second, Some(won("west", b"two")));
    assert_eq!(end, None, "east is not yielded a second time");
    assert_eq!(after_the_end, None);
    assert_eq!(fake.attachments().len(), 1);
    assert_eq!(stream.call_id(), call_id());
    assert_eq!(
        within_real_time("the Broadcast is collected", stream.collect()).await,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_of_branches_collected_after_one_branch_was_read_collects_every_branch() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut stream, _signals) = streaming_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            branch(branch_result("west", b"two")),
            decided(
                b"one",
                vec![branch_result("east", b"one"), branch_result("west", b"two")],
            ),
        ]),
    );

    let first = next_of(&mut stream).await;
    let collected = within_real_time("the Broadcast is collected", stream.collect()).await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(
        collected,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_of_branches_a_violation_ends_yields_what_came_before_it_and_keeps_those_branches()
{
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut stream, _signals) = streaming_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            branch(branch_result("east", b"one")),
        ]),
    );

    let first = next_of(&mut stream).await;
    let end = next_of(&mut stream).await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(end, None);
    assert_eq!(
        within_real_time("the Broadcast is collected", stream.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchRepeated {
                group: "east".to_owned()
            }),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_stream_of_branches_hands_the_reports_of_the_call_to_the_function_it_was_given() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            progress_of(Some(7), "seven", None),
            branch(branch_result("east", b"one")),
            progress_of(Some(9), "nine", None),
            decided(b"one", vec![branch_result("east", b"one")]),
        ]),
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut stream = handle.into_stream(ProgressObserver::new(move |report| {
        sink.lock().expect("the sink").push(report);
    }));

    let first = next_of(&mut stream).await;
    let end = next_of(&mut stream).await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(end, None);
    assert_eq!(
        *seen.lock().expect("the sink"),
        vec![report(7, "seven"), report(9, "nine")]
    );
}

#[tokio::test(start_paused = true)]
async fn a_group_one_stream_carries_twice_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            branch(branch_result("east", b"one")),
            decided(b"one", vec![branch_result("east", b"one")]),
        ]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchRepeated {
                group: "east".to_owned()
            }),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_re_attached_stream_that_carries_a_branch_with_another_result_than_before_breaks_the_protocol()
 {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        branch(branch_result("east", b"other")),
        decided(b"other", vec![branch_result("east", b"other")]),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![branch(branch_result("east", b"one"))]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchChanged {
                group: "east".to_owned()
            }),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn reports_that_differ_only_in_when_they_were_made_are_each_delivered() {
    let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_001);
    let later = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_002);
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        progress_of(Some(10), "reading", Some(later)),
        progress_of(Some(10), "reading", Some(later)),
        responded(b"the response"),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![progress_of(Some(10), "reading", Some(first))]),
    );

    let (reports, _completion) = reported_while_waiting(handle).await;

    assert_eq!(
        reports,
        vec![
            ProgressReport::new(Some(10), "reading", Some(first)),
            ProgressReport::new(Some(10), "reading", Some(later)),
        ],
        "a report made later is news, and its repeat is not"
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_only_the_final_frame_lists_is_yielded_from_it_after_those_the_frames_carried() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            decided(
                b"one",
                vec![branch_result("east", b"one"), branch_result("west", b"two")],
            ),
        ]),
    );

    assert_eq!(
        within_real_time(
            "the next branch ends or the call is decided",
            handle.next_branch()
        )
        .await,
        Some(won("east", b"one"))
    );
    assert_eq!(
        within_real_time(
            "the next branch ends or the call is decided",
            handle.next_branch()
        )
        .await,
        Some(won("west", b"two"))
    );
    assert_eq!(
        within_real_time(
            "the next branch ends or the call is decided",
            handle.next_branch()
        )
        .await,
        None
    );
    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_decided_by_a_final_frame_alone_yields_every_branch_it_lists() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![decided(
            b"one",
            vec![branch_result("east", b"one"), branch_result("west", b"two")],
        )]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_that_leaves_out_a_branch_a_frame_carried_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            branch(branch_result("west", b"two")),
            decided(b"one", vec![branch_result("east", b"one")]),
        ]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchNotInFinal {
                group: "west".to_owned()
            }),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_that_gives_a_branch_another_result_than_its_frame_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            decided(
                b"one",
                vec![branch_ended("east", OutcomeCode::ResponderLost)],
            ),
        ]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchDiffersFromFinal {
                group: "east".to_owned()
            }),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_that_gives_a_branch_another_payload_than_its_frame_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            decided(b"one", vec![branch_result("east", b"other")]),
        ]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchDiffersFromFinal {
                group: "east".to_owned()
            }),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_without_an_outcome_breaks_the_protocol_and_is_not_yielded() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let mut without = branch_result("east", b"one");
    without.outcome = None;
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![branch(without), decided(b"", Vec::new())]),
    );

    let yielded = within_real_time(
        "the next branch ends or the call is decided",
        handle.next_branch(),
    )
    .await;

    assert_eq!(yielded, None);
    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            violated(ProtocolViolation::BranchWithoutOutcome {
                group: "east".to_owned()
            }),
            Vec::new()
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_frame_after_the_final_frame_is_never_read() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            decided(b"one", vec![branch_result("east", b"one")]),
            branch(branch_result("west", b"late")),
        ]),
    );

    assert_eq!(
        within_real_time("the Broadcast is collected", handle.collect()).await,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one")]
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_frame_on_a_call_that_is_no_broadcast_breaks_the_protocol() {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![
            branch(branch_result("east", b"one")),
            responded(b"the response"),
        ]),
    );

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        violated(ProtocolViolation::UnexpectedFrame {
            frame: ServerFrameKind::Branch
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_final_frame_that_lists_branches_to_a_call_that_is_no_broadcast_completes_it_with_the_outcome()
 {
    let fake = FakeGateway::answering(Vec::new());
    let gateway = gateway(&fake, no_wait(), tokens());
    let (handle, _signals) = waiting_on(
        gateway,
        carrying(vec![decided(b"one", vec![branch_result("east", b"one")])]),
    );

    assert_eq!(
        within_real_time("the call ends", handle.result()).await,
        Completion::Response(b"one".to_vec())
    );
}

#[tokio::test(start_paused = true)]
async fn progress_and_branch_frames_interleave_and_a_re_attach_repeats_neither() {
    let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
        accepted(call_id(), at(DEADLINE)),
        progress_of(Some(10), "asking", None),
        branch(branch_result("east", b"one")),
        progress_of(Some(60), "waiting", None),
        branch(branch_result("west", b"two")),
        decided(
            b"one",
            vec![branch_result("east", b"one"), branch_result("west", b"two")],
        ),
    ])]);
    let gateway = gateway(&fake, no_wait(), tokens());
    let (mut handle, _signals) = broadcasting_on(
        gateway,
        carrying(vec![
            progress_of(Some(10), "asking", None),
            branch(branch_result("east", b"one")),
        ]),
    );
    let mut reports = Vec::new();

    let first = handle
        .next_branch_reporting(|report| reports.push(report))
        .await;
    let second = handle
        .next_branch_reporting(|report| reports.push(report))
        .await;
    let collected = handle
        .collect_reporting(|report| reports.push(report))
        .await;

    assert_eq!(first, Some(won("east", b"one")));
    assert_eq!(second, Some(won("west", b"two")));
    assert_eq!(
        reports,
        vec![report(10, "asking"), report(60, "waiting")],
        "the repeat of the first report, after a branch frame, is not news"
    );
    assert_eq!(
        collected,
        Collected::new(
            Completion::Response(b"one".to_vec()),
            vec![won("east", b"one"), won("west", b"two")]
        )
    );
}

#[test]
fn a_progress_observer_hands_every_report_to_the_function_it_wraps_in_order() {
    let reports = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&reports);
    let mut observer = ProgressObserver::new(move |report| {
        seen.lock().expect("the test's own reports").push(report);
    });

    let mut observe = observer.observer();
    observe(report(10, "reading"));
    observe(report(60, "writing"));

    assert_eq!(
        *reports.lock().expect("the test's own reports"),
        vec![report(10, "reading"), report(60, "writing")]
    );
}

#[test]
fn a_progress_observer_nobody_gave_a_function_drops_every_report() {
    let mut observer = ProgressObserver::default();

    let mut observe = observer.observer();
    observe(report(10, "reading"));
}

mod on_a_time_source {
    use std::pin::pin;
    use std::task::Poll;

    use super::*;
    use crate::manual_time::{ManualTime, poll_now};
    use crate::time::{Moment, Time, waits};

    fn gateway_on(fake: &Arc<FakeGateway>, backoff: ReconnectBackoff, time: Time) -> Arc<Gateway> {
        Arc::new(Gateway::new(fake.rpcs(), tokens(), backoff, time))
    }

    fn after(wait: Duration) -> ReconnectBackoff {
        ReconnectBackoff::drawn_by(Arc::new(move |_window| wait))
    }

    #[tokio::test]
    async fn a_re_attach_waits_its_backoff_on_the_source_and_attaches_when_the_source_reaches_it() {
        let manual = ManualTime::new();
        let fake = FakeGateway::answering(Vec::new()).attaching(vec![Answer::Closing(vec![
            accepted(call_id(), at(DEADLINE)),
            responded(b"the response"),
        ])]);
        let gateway = gateway_on(&fake, after(Duration::from_millis(100)), manual.time());
        let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));
        let mut result = pin!(handle.result());
        manual
            .driven_until_asleep(&mut result, waits::REATTACH_BACKOFF, 1)
            .await;
        assert_eq!(
            manual.due(waits::REATTACH_BACKOFF),
            vec![Moment::START + Duration::from_millis(100)]
        );
        assert_eq!(fake.attachments().len(), 0);

        manual.advance(Duration::from_millis(100).saturating_sub(Duration::from_nanos(1)));
        assert!(poll_now(&mut result).is_pending());
        assert_eq!(
            fake.attachments().len(),
            0,
            "not attached before the backoff ended"
        );
        manual.advance(Duration::from_nanos(1));

        assert_eq!(
            poll_now(&mut result),
            Poll::Ready(Completion::Response(b"the response".to_vec()))
        );
        assert_eq!(fake.attachments().len(), 1);
    }

    #[tokio::test]
    async fn a_re_attach_nobody_answers_is_given_up_when_the_source_reaches_its_attempt_bound_and_the_call_ends_at_its_deadline()
     {
        let manual = ManualTime::new();
        let fake = FakeGateway::answering(Vec::new()).attaching(silent_attaches(3));
        let gateway = gateway_on(&fake, no_wait(), manual.time());
        let (handle, _signals) = waiting_on(gateway, carrying(Vec::new()));
        let mut result = pin!(handle.result());
        manual
            .driven_until_asleep(&mut result, waits::REATTACH_ATTEMPT, 1)
            .await;
        assert_eq!(
            manual.due(waits::REATTACH_ATTEMPT),
            vec![Moment::START + Duration::from_secs(10)]
        );
        assert_eq!(
            manual.due(waits::REATTACH_DEADLINE),
            vec![Moment::START + Duration::from_secs(30)]
        );

        manual.advance(Duration::from_secs(10).saturating_sub(Duration::from_nanos(1)));
        assert!(poll_now(&mut result).is_pending());
        assert_eq!(
            fake.attachments().len(),
            1,
            "no second attach before the bound"
        );
        manual.advance(Duration::from_nanos(1));
        assert!(poll_now(&mut result).is_pending());
        assert_eq!(fake.attachments().len(), 2, "attached again at the bound");
        assert_eq!(
            manual.due(waits::REATTACH_ATTEMPT),
            vec![Moment::START + Duration::from_secs(20)]
        );
        manual.advance(Duration::from_secs(10));
        assert!(poll_now(&mut result).is_pending());
        assert_eq!(fake.attachments().len(), 3);
        assert_eq!(
            manual.due(waits::REATTACH_ATTEMPT),
            vec![Moment::START + Duration::from_secs(30)]
        );
        manual.advance(Duration::from_secs(10));

        let Poll::Ready(Completion::Failed(failure)) = poll_now(&mut result) else {
            panic!("the deadline passed on a re-attach nobody answered");
        };
        assert_eq!(failure.interruption(), Some(&Interruption::DeadlinePassed));
    }
}
