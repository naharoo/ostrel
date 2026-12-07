use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_core::attachments::{Attachment, CallRefused, Finished, Waiting};
use ostrel_core::cancellation::CancelReason;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CancelCall, Credits, Detach, Executed, HalfClose, InvokeClientFrame,
    InvokeServerFrame, Item, Outcome, OutcomeCode, RejectReason, invoke_client_frame,
    invoke_server_frame::Frame,
};
use tokio::task::JoinHandle;
use tonic::Code;

use super::*;
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel};
use crate::gateway::frames::{branch_frame, finished_frame};
use crate::gateway::invoke::asked_of_invoke;
use crate::gateway::test_support::{
    CLIENT, FakeNode, calling_client, cancel_finished, deadline, ok_outcome,
};

/// One accepted call: the client frames the test sends, and the server frames it reads.
struct Call {
    client: FrameSink<InvokeClientFrame>,
    server: FrameStream<InvokeServerFrame>,
}

fn invoke_frame(frame: invoke_client_frame::Frame) -> InvokeClientFrame {
    InvokeClientFrame { frame: Some(frame) }
}

/// Serves an accepted call of `node` in its own task, as the Gateway service does.
fn serve_call(node: &FakeNode, call_id: CallId) -> Call {
    let (call, conversation) = start_call(node, call_id);
    drop(conversation);
    call
}

/// Serves an accepted call, with the conversation to await where a test needs it to end.
fn start_call(node: &FakeNode, call_id: CallId) -> (Call, JoinHandle<()>) {
    start_call_sending(node, call_id, BranchFrames::Declined)
}

/// Serves an accepted call of a caller that is sent, or not, a frame per branch as it ends.
fn start_call_sending(
    node: &FakeNode,
    call_id: CallId,
    branches: BranchFrames,
) -> (Call, JoinHandle<()>) {
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    let (sink, server) = frame_channel::<InvokeServerFrame>();
    let service = node.service();
    let conversation = tokio::spawn(async move {
        serve(
            &service,
            &calling_client(),
            Attachment::new(call_id, deadline()),
            Box::pin(frames),
            asked_of_invoke,
            branches,
            &sink,
        )
        .await;
    });
    (Call { client, server }, conversation)
}

impl Call {
    async fn next(&mut self) -> Option<Result<InvokeServerFrame, Status>> {
        next_frame(&mut self.server).await
    }

    async fn next_frame(&mut self) -> InvokeServerFrame {
        self.next()
            .await
            .expect("a server frame")
            .expect("a frame, not a status")
    }

    async fn send(&self, frame: invoke_client_frame::Frame) {
        self.client
            .send(invoke_frame(frame))
            .await
            .expect("the conversation reads");
    }
}

#[tokio::test(start_paused = true)]
async fn an_accepted_call_ends_with_the_outcome_it_waited_for() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert!(
        call.next().await.is_none(),
        "the final frame is the last one, and the rpc completes OK"
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_the_node_can_no_longer_read_ends_with_what_the_refusal_says() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll(Err(CallRefused::NotFound { call_id }));

    let mut call = serve_call(&node, call_id);

    let frame = call.next_frame().await;
    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("the call ends with a final frame, got {frame:?}");
    };
    let outcome = ending.outcome.expect("an outcome");
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
    assert_eq!(outcome.detail, "unknown call");
    assert!(call.next().await.is_none(), "the rpc completes OK");
}

#[tokio::test(start_paused = true)]
async fn an_open_call_stream_carries_a_keepalive_every_interval() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_secs(30));
    node.will_keep_waiting(Duration::from_secs(1), 100);

    let mut call = serve_call(&node, call_id);

    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(call.next_frame().await, keepalive());
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_moves_an_open_call_stream_and_closes_it() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_keep_waiting(Duration::from_secs(1), 10);

    let mut call = serve_call(&node, call_id);
    tokio::task::yield_now().await;
    node.drain();

    assert_eq!(call.next_frame().await, moved());
    assert!(
        call.next().await.is_none(),
        "a moved stream closes without a final frame"
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_cancels_its_call_waits_for_the_outcome_of_the_cancel() {
    let call_id = CallId::generate();
    let cancelled = Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::No.into(),
        ..Outcome::default()
    };
    let node = FakeNode::new();
    node.will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Ok(cancel_finished(call_id, cancelled.clone())))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: cancelled.clone(),
        response: "".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);
    call.send(invoke_client_frame::Frame::Cancel(CancelCall {
        reason: "the caller changed its mind".to_owned(),
    }))
    .await;

    assert_eq!(call.next_frame().await, final_outcome(cancelled, &[]));
    assert_eq!(
        node.asked().cancelled,
        vec![(
            CLIENT.to_owned(),
            call_id,
            CancelReason::try_from("the caller changed its mind").expect("a reason")
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_detaches_stops_waiting_without_touching_the_call() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_keep_waiting(Duration::from_secs(1), 10);

    let mut call = serve_call(&node, call_id);
    call.send(invoke_client_frame::Frame::Detach(Detach {}))
        .await;

    assert!(
        call.next().await.is_none(),
        "a detached stream closes without a final frame"
    );
    assert!(
        node.asked().cancelled.is_empty(),
        "a detach cancels nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_closes_its_stream_detaches() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_keep_waiting(Duration::from_secs(1), 10);

    let Call { client, mut server } = serve_call(&node, call_id);
    drop(client);

    assert!(next_frame(&mut server).await.is_none(), "the stream closes");
    assert!(
        node.asked().cancelled.is_empty(),
        "a closed stream cancels nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn an_accepted_request_response_call_refuses_every_other_frame() {
    let others = [
        invoke_client_frame::Frame::Item(Item {
            seq: 1,
            payload: b"an item".to_vec(),
        }),
        invoke_client_frame::Frame::Credits(Credits { items: 1, bytes: 0 }),
        invoke_client_frame::Frame::HalfClose(HalfClose {}),
        invoke_client_frame::Frame::Header(CallHeader::default()),
    ];

    for other in others {
        let call_id = CallId::generate();
        let node = FakeNode::new();
        node.will_keep_waiting(Duration::from_secs(1), 10);

        let mut call = serve_call(&node, call_id);
        call.send(other.clone()).await;

        let status = call
            .next()
            .await
            .expect("a status")
            .expect_err("the stream fails");
        assert_eq!(status.code(), Code::InvalidArgument, "{other:?}");
        assert_eq!(
            status.message(),
            "an accepted request-response call takes only a cancel or a detach frame"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_cancel_reason_longer_than_a_call_keeps_fails_the_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_keep_waiting(Duration::from_secs(1), 10);

    let mut call = serve_call(&node, call_id);
    call.send(invoke_client_frame::Frame::Cancel(CancelCall {
        reason: "x".repeat(CancelReason::MAX_CHARACTERS + 1),
    }))
    .await;

    let status = call
        .next()
        .await
        .expect("a status")
        .expect_err("the stream fails");
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the cancel reason is not one a call keeps: a cancel reason has 257 characters, more than 256"
    );
    assert!(node.asked().cancelled.is_empty(), "nothing was cancelled");
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_stopped_reading_ends_the_conversation() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_secs(30));
    node.will_keep_waiting(Duration::from_secs(1), 100);

    let (call, conversation) = start_call(&node, call_id);
    drop(call.server);

    conversation
        .await
        .expect("the conversation ends when nothing reads its frames");
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_breaks_under_a_waiting_party_stops_the_waiting() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_keep_waiting(Duration::from_secs(1), 10);

    let (call, conversation) = start_call(&node, call_id);
    call.client
        .fail(Status::cancelled("the caller hung up"))
        .await;

    conversation
        .await
        .expect("the conversation ends with the broken stream");
    assert!(
        node.asked().cancelled.is_empty(),
        "a broken stream cancels nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cancel_the_node_could_not_make_leaves_the_party_waiting() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Err(CallRefused::BackendTimeOutOfRange { call_id }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);
    call.send(invoke_client_frame::Frame::Cancel(CancelCall {
        reason: "no longer needed".to_owned(),
    }))
    .await;

    assert_eq!(
        call.next_frame().await,
        final_outcome(ok_outcome(), &[]),
        "the party keeps waiting for the call's own outcome"
    );
}

#[tokio::test(start_paused = true)]
async fn the_attachment_of_the_waiting_party_is_the_one_that_is_read() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);
    call.next_frame().await;

    assert_eq!(
        node.asked().polled,
        vec![Attachment::new(call_id, deadline())]
    );
}

#[tokio::test(start_paused = true)]
async fn a_party_is_answered_as_soon_as_its_call_changes_and_not_at_the_next_poll() {
    let call_id = CallId::generate();
    let cancelled = Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::Unknown.into(),
        ..Outcome::default()
    };
    let poll_interval = Duration::from_hours(1);
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    node.will_poll(Ok(Waiting::Poll {
        after: poll_interval,
    }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: cancelled.clone(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let changes = node.will_watch(call_id);
    let started = Instant::now();

    let mut call = serve_call(&node, call_id);
    changes.changed(call_id);

    assert_eq!(call.next_frame().await, final_outcome(cancelled, &[]));
    assert!(
        started.elapsed() < poll_interval,
        "answered after {:?}, which is the poll interval and not the wake",
        started.elapsed()
    );
    assert_eq!(node.asked().watched, vec![call_id]);
}

#[tokio::test(start_paused = true)]
async fn a_party_whose_call_never_announces_a_change_is_read_at_the_poll_interval() {
    let call_id = CallId::generate();
    let ended = Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        ..Outcome::default()
    };
    let poll_interval = Duration::from_hours(1);
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    node.will_poll(Ok(Waiting::Poll {
        after: poll_interval,
    }))
    .will_poll(Ok(Waiting::Poll {
        after: poll_interval,
    }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ended.clone(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let _unused = node.will_watch(call_id);
    let started = Instant::now();

    let mut call = serve_call(&node, call_id);

    assert_eq!(call.next_frame().await, final_outcome(ended, &[]));
    assert_eq!(started.elapsed(), poll_interval);
}

#[tokio::test(start_paused = true)]
async fn a_call_that_has_its_outcome_is_answered_while_its_watch_is_still_opening() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));
    let _held = node.will_hold_the_watch();

    let mut call = serve_call(&node, call_id);

    let answered = tokio::time::timeout(Duration::from_secs(3_600), call.next_frame()).await;
    assert_eq!(
        answered.expect("answered with the watch still held"),
        final_outcome(ok_outcome(), b"the response")
    );
}

#[tokio::test(start_paused = true)]
async fn a_call_that_ended_while_its_watch_opened_is_answered_by_the_read_after_the_watch_is_open()
{
    let call_id = CallId::generate();
    let poll_interval = Duration::from_hours(1);
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    node.will_poll(Ok(Waiting::Poll {
        after: poll_interval,
    }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));
    let gate = node.will_hold_the_watch();
    let started = Instant::now();

    let mut call = serve_call(&node, call_id);
    gate.open_one();

    assert_eq!(
        call.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "the second read came with the open watch, not at the poll interval"
    );
    assert_eq!(node.asked().polled.len(), 2);
}

fn ended(group: &str, payload: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: Some(ok_outcome()),
        payload: payload.to_vec(),
    }
}

fn given(groups: &[&str]) -> BTreeSet<String> {
    groups.iter().map(|group| (*group).to_owned()).collect()
}

fn finished_with(branches: Vec<BranchResult>) -> Waiting {
    Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches,
    })
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_lists_broadcast_is_sent_each_branch_as_it_ends_and_then_the_final_frame() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_read_branches(Ok(vec![ended("eu", b"e")]))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_read_branches(Ok(vec![ended("us", b"u")]))
        .will_poll(Ok(finished_with(vec![
            ended("eu", b"e"),
            ended("us", b"u"),
        ])));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    assert_eq!(call.next_frame().await, branch_frame(ended("us", b"u")));
    assert_eq!(
        call.next_frame().await,
        finished_frame(Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![ended("eu", b"e"), ended("us", b"u")],
        }),
        "the final frame still carries every branch"
    );
    assert!(
        call.next().await.is_none(),
        "nothing follows the final frame"
    );
    let attachment = Attachment::new(call_id, deadline());
    assert_eq!(
        node.asked().branches_read,
        vec![
            (attachment.clone(), given(&[])),
            (attachment, given(&["eu"])),
        ],
        "each read names the branches the stream was already given"
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_the_core_reports_again_is_not_sent_twice_on_one_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_read_branches(Ok(vec![ended("eu", b"e")]))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_read_branches(Ok(vec![ended("eu", b"e"), ended("us", b"u")]))
        .will_poll(Ok(finished_with(Vec::new())));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    assert_eq!(call.next_frame().await, branch_frame(ended("us", b"u")));
    assert!(matches!(
        call.next_frame().await.frame,
        Some(Frame::Final(_))
    ));
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_does_not_list_broadcast_is_sent_its_final_alone_and_no_branch_is_read() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_read_branches(Ok(vec![ended("eu", b"e")]))
        .will_poll(Ok(finished_with(vec![ended("eu", b"e")])));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Declined);

    assert_eq!(
        call.next_frame().await,
        finished_frame(Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![ended("eu", b"e")],
        })
    );
    assert!(call.next().await.is_none());
    assert_eq!(node.asked().branches_read, Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_failed_read_of_the_branches_ends_the_stream_as_a_failed_poll_does() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_read_branches(Err(CallRefused::NotFound { call_id }));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    let frame = call.next_frame().await;
    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("the call ends with a final frame, got {frame:?}");
    };
    let outcome = ending.outcome.expect("an outcome");
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
    assert!(call.next().await.is_none(), "the rpc completes OK");
    assert_eq!(
        node.asked().polled,
        Vec::new(),
        "the call is not read again"
    );
}
