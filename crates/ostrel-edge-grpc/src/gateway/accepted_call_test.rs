use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_core::attachments::{Attachment, CallRefused, Finished, Polled, Reported, Waiting};
use ostrel_core::cancellation::{CallRole, CancelReason};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CancelCall, Credits, Detach, Executed, HalfClose, InvokeClientFrame,
    InvokeServerFrame, Item, Outcome, OutcomeCode, Progress, RejectReason, invoke_client_frame,
    invoke_server_frame::Frame,
};
use ostrel_values::Ts;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tonic::Code;

use super::*;
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel};
use crate::gateway::frames::{branch_frame, finished_frame, progress_frame};
use crate::gateway::handed_waits::HandedWait;
use crate::gateway::invoke::asked_of_invoke;
use crate::gateway::test_support::{
    CLIENT, FakeNode, calling_client, cancel_finished, deadline, ok_outcome,
};
use ostrel_core::waits::Waits;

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
    start_call_listing(node, call_id, branches, ProgressFrames::Declined)
}

/// Serves an accepted call of a caller that lists, or not, the capabilities of a frame per branch and of
/// progress frames.
fn start_call_listing(
    node: &FakeNode,
    call_id: CallId,
    branches: BranchFrames,
    progress: ProgressFrames,
) -> (Call, JoinHandle<()>) {
    let (client, frames) = frame_channel::<InvokeClientFrame>();
    let (sink, server) = frame_channel::<InvokeServerFrame>();
    let service = node.service();
    let conversation = tokio::spawn(async move {
        serve(
            &service,
            &calling_client(),
            match branches {
                BranchFrames::Wanted => Attachment::of_broadcast(call_id, deadline()),
                BranchFrames::Declined => Attachment::new(call_id, deadline()),
            },
            Client {
                frames: Box::pin(frames),
                asked: asked_of_invoke,
                stream: None,
                role: CallRole::MadeTheCall,
                slot: None,
            },
            (branches, progress),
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
async fn the_keepalive_of_an_open_call_stream_is_the_wait_it_was_handed() {
    let call_id = CallId::generate();
    let keepalives = HandedWait::new();
    let node = FakeNode::keeping_alive_every(Duration::from_secs(30)).waiting_on(Waits {
        keepalive: keepalives.wait(),
        ..Waits::on_runtime()
    });
    node.will_keep_waiting(Duration::from_secs(1), 100);

    let mut call = serve_call(&node, call_id);

    assert_eq!(
        keepalives.asked_at_least(1).await,
        vec![Duration::from_secs(30)],
        "the stream waits one keepalive interval on the wait it was handed"
    );
    keepalives.end(0);
    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(
        keepalives.asked_at_least(2).await,
        vec![Duration::from_secs(30), Duration::from_secs(30)],
        "once the keepalive was sent the stream waits the interval again"
    );
    keepalives.end(1);
    assert_eq!(call.next_frame().await, keepalive());
}

#[tokio::test(start_paused = true)]
async fn the_keepalive_and_the_reads_of_a_call_stream_wait_as_instances_named_by_the_call() {
    let call_id = CallId::generate();
    let reads = HandedWait::new();
    let keepalives = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: reads.wait(),
        keepalive: keepalives.wait(),
        ..Waits::on_runtime()
    });
    node.will_keep_waiting(Duration::from_secs(1), 100);

    let _call = serve_call(&node, call_id);
    keepalives.asked_at_least(1).await;
    reads.asked_at_least(1).await;

    assert_eq!(keepalives.instances(), vec![call_id.to_string()]);
    assert_eq!(reads.instances(), vec![call_id.to_string()]);
}

#[tokio::test(start_paused = true)]
async fn a_call_stream_whose_watch_holds_a_subscription_holds_an_instance_named_by_the_call() {
    let call_id = CallId::generate();
    let reads = HandedWait::new();
    let watches = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: reads.wait(),
        call_watch: Some(watches.wait()),
        ..Waits::on_runtime()
    });
    node.will_keep_waiting(Duration::from_secs(1), 100);
    let _changes = node.will_watch(call_id);

    let _call = serve_call(&node, call_id);
    reads.asked_at_least(1).await;

    assert_eq!(watches.instances(), vec![call_id.to_string()]);
}

#[tokio::test(start_paused = true)]
async fn a_call_stream_whose_watch_found_no_subscription_holds_no_instance_of_an_open_watch() {
    let call_id = CallId::generate();
    let reads = HandedWait::new();
    let watches = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: reads.wait(),
        call_watch: Some(watches.wait()),
        ..Waits::on_runtime()
    });
    node.will_keep_waiting(Duration::from_secs(1), 100);

    let _call = serve_call(&node, call_id);
    reads.asked_at_least(1).await;

    assert_eq!(watches.instances(), Vec::<String>::new());
    assert_eq!(watches.held_instances(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_call_stream_whose_subscription_ended_no_longer_holds_its_instance_of_an_open_watch() {
    let call_id = CallId::generate();
    let reads = HandedWait::new();
    let watches = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: reads.wait(),
        call_watch: Some(watches.wait()),
        ..Waits::on_runtime()
    });
    node.will_keep_waiting(Duration::from_secs(1), 100);
    let changes = node.will_watch(call_id);

    let _call = serve_call(&node, call_id);
    reads.asked_at_least(1).await;
    assert_eq!(watches.held_instances(), vec![call_id.to_string()]);
    drop(changes);
    watches.until_no_instance_holds_its_wait().await;

    assert_eq!(watches.instances(), vec![call_id.to_string()]);
    assert_eq!(watches.held_instances(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_call_stream_answered_by_its_first_read_never_holds_an_instance_of_an_open_watch() {
    let call_id = CallId::generate();
    let watches = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        call_watch: Some(watches.wait()),
        ..Waits::on_runtime()
    });
    node.will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);
    call.next_frame().await;
    assert!(call.next().await.is_none(), "the stream ended");

    assert_eq!(watches.instances(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_wait_between_two_reads_of_a_call_is_the_wait_the_stream_was_handed() {
    let call_id = CallId::generate();
    let reads = HandedWait::new();
    let keepalives = HandedWait::new();
    let node = FakeNode::new().waiting_on(Waits {
        attachment_poll: reads.wait(),
        keepalive: keepalives.wait(),
        ..Waits::on_runtime()
    });
    node.will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(5),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(9),
    }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));

    let mut call = serve_call(&node, call_id);

    assert_eq!(
        reads.asked_at_least(1).await,
        vec![Duration::from_secs(5)],
        "the call said to look again in five seconds, on the wait the stream was handed"
    );
    reads.end(0);
    assert_eq!(
        reads.asked_at_least(2).await,
        vec![Duration::from_secs(5), Duration::from_secs(9)],
        "the second read is waited for as the call said"
    );
    reads.end(1);
    assert_eq!(
        call.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert_eq!(
        node.asked().polled.len(),
        4,
        "the call was read while its watch opened, again before the first wait, and once after each wait"
    );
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
        invoke_client_frame::Frame::HalfClose(HalfClose { seq: 0 }),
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

fn answered_with(branches: Vec<BranchResult>) -> Waiting {
    Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches,
    })
}

fn polling(after: Duration) -> Waiting {
    Waiting::Poll { after }
}

fn polled(branches: Vec<BranchResult>, waiting: Waiting) -> Polled {
    Polled {
        branches,
        waiting,
        progress: None,
    }
}

fn final_with(branches: Vec<BranchResult>) -> InvokeServerFrame {
    finished_frame(
        Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches,
        },
        usize::MAX,
    )
}

async fn closed(conversation: JoinHandle<()>) {
    tokio::time::timeout(Duration::from_secs(3_600), conversation)
        .await
        .expect("the conversation ended")
        .expect("the conversation did not panic");
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_lists_broadcast_is_sent_each_branch_as_it_ends_the_rest_at_the_answer_and_then_the_final_frame()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e")],
        polling(Duration::from_secs(1)),
    )))
    .will_poll_with_branches(Ok(polled(
        vec![ended("us", b"u"), ended("ap", b"a")],
        answered_with(vec![
            ended("eu", b"e"),
            ended("us", b"u"),
            ended("ap", b"a"),
        ]),
    )));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    assert_eq!(call.next_frame().await, branch_frame(ended("us", b"u")));
    assert_eq!(call.next_frame().await, branch_frame(ended("ap", b"a")));
    assert_eq!(
        call.next_frame().await,
        final_with(vec![
            ended("eu", b"e"),
            ended("us", b"u"),
            ended("ap", b"a")
        ]),
        "the final frame still carries every branch, each equal to the frame of its group"
    );
    assert!(
        call.next().await.is_none(),
        "nothing follows the final frame"
    );
    let attachment = Attachment::of_broadcast(call_id, deadline());
    assert_eq!(
        node.asked().branch_polled,
        vec![
            (attachment.clone(), given(&[])),
            (attachment, given(&["eu"])),
        ],
        "each wake names the branches the stream was already given"
    );
    assert_eq!(
        node.asked().polled,
        Vec::new(),
        "a caller that is sent branches is read through the one use case that reads them"
    );
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_with_no_branch_gets_its_final_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(Vec::new(), answered_with(Vec::new()))));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_does_not_list_broadcast_is_sent_its_final_alone_and_is_read_by_the_plain_poll()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll(Ok(answered_with(vec![ended("eu", b"e")])));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Declined);

    assert_eq!(call.next_frame().await, final_with(vec![ended("eu", b"e")]));
    assert!(call.next().await.is_none());
    assert_eq!(node.asked().branch_polled, Vec::new());
    assert_eq!(
        node.asked().polled,
        vec![Attachment::new(call_id, deadline())]
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_does_not_list_broadcast_is_woken_by_keepalives_and_is_sent_only_them_before_its_final()
 {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_secs(10));
    node.will_poll(Ok(polling(Duration::from_hours(1))))
        .will_poll(Ok(polling(Duration::from_hours(1))))
        .will_poll(Ok(polling(Duration::from_hours(1))))
        .will_poll(Ok(answered_with(vec![ended("eu", b"e")])));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Declined);

    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(call.next_frame().await, final_with(vec![ended("eu", b"e")]));
    assert!(call.next().await.is_none(), "nothing follows the Final");
    assert_eq!(
        node.asked().branch_polled,
        Vec::new(),
        "the wakes that preceded the end of the call read the call alone"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_wake_ends_the_stream_with_a_final_that_carries_no_branch_after_the_frames_of_earlier_wakes()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e")],
        polling(Duration::from_secs(1)),
    )))
    .will_poll_with_branches(Err(CallRefused::NotFound { call_id }));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(
        call.next_frame().await,
        branch_frame(ended("eu", b"e")),
        "a frame of an earlier wake, while the call ran, stays sent"
    );
    let frame = call.next_frame().await;
    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("the call ends with a final frame, got {frame:?}");
    };
    let outcome = ending.outcome.expect("an outcome");
    assert_eq!(outcome.code(), OutcomeCode::Rejected);
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
    assert_eq!(ending.branches, Vec::new());
    assert!(call.next().await.is_none(), "the rpc completes OK");
    assert_eq!(
        node.asked().branch_polled.len(),
        2,
        "the call is not read again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_give_up_final_is_the_last_frame_with_no_frame_before_it_in_its_wake() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(
        Vec::new(),
        Waiting::Answered(Finished {
            outcome: Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                executed: Executed::Unknown.into(),
                ..Outcome::default()
            },
            response: Vec::new().into(),
            branches: Vec::new(),
        }),
    )));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    let frame = call.next_frame().await;
    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("the first frame is the final, got {frame:?}");
    };
    assert_eq!(
        ending.outcome.expect("an outcome").code(),
        OutcomeCode::DeadlineExceeded
    );
    assert_eq!(ending.branches, Vec::new());
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_stream_the_party_stopped_reading_ends_at_the_failed_frame_and_nothing_is_read_after_it()
{
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e"), ended("us", b"u")],
        polling(Duration::from_secs(1)),
    )));

    let (call, conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);
    drop(call.server);
    closed(conversation).await;

    assert_eq!(
        node.asked().branch_polled.len(),
        1,
        "nothing is read after a frame that could not be sent"
    );
}

#[tokio::test(start_paused = true)]
async fn a_draining_node_ends_a_stream_that_was_sent_branches_with_the_moved_frame() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e")],
        polling(Duration::from_hours(1)),
    )))
    .will_poll_with_branches(Ok(polled(Vec::new(), polling(Duration::from_hours(1)))));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);
    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    node.drain();

    assert_eq!(call.next_frame().await, moved());
    assert!(call.next().await.is_none(), "moved is the last frame");
}

#[tokio::test(start_paused = true)]
async fn a_wake_by_keepalive_or_by_a_client_frame_resends_no_branch() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_secs(10));
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e")],
        polling(Duration::from_hours(1)),
    )))
    .will_poll_with_branches(Ok(polled(Vec::new(), polling(Duration::from_hours(1)))))
    .will_poll_with_branches(Ok(polled(Vec::new(), polling(Duration::from_hours(1)))))
    .will_poll_with_branches(Ok(polled(Vec::new(), polling(Duration::from_hours(1)))))
    .will_cancel(Ok(cancel_finished(call_id, ok_outcome())));

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    assert_eq!(
        call.next_frame().await,
        keepalive(),
        "the keepalive wakes the stream"
    );
    call.send(invoke_client_frame::Frame::Cancel(CancelCall {
        reason: "stop".to_owned(),
    }))
    .await;
    tokio::time::timeout(Duration::from_secs(3_600), async {
        while node.asked().branch_polled.len() < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the client frame woke the stream");

    let attachment = Attachment::of_broadcast(call_id, deadline());
    assert_eq!(
        node.asked().branch_polled,
        vec![
            (attachment.clone(), given(&[])),
            (attachment.clone(), given(&["eu"])),
            (attachment.clone(), given(&["eu"])),
            (attachment, given(&["eu"])),
        ],
        "each later wake names the group already given, so core sends it no more"
    );
}

#[tokio::test(start_paused = true)]
async fn a_branch_found_by_the_first_read_is_sent_while_the_watch_is_still_opening() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    node.will_poll_with_branches(Ok(polled(
        vec![ended("eu", b"e")],
        polling(Duration::from_hours(1)),
    )));
    let _held = node.will_hold_the_watch();

    let (mut call, _conversation) = start_call_sending(&node, call_id, BranchFrames::Wanted);

    let sent = tokio::time::timeout(Duration::from_secs(3_600), call.next_frame()).await;
    assert_eq!(
        sent.expect("sent with the watch still held"),
        branch_frame(ended("eu", b"e"))
    );
}

const SECOND: i64 = 1_000_000;

fn report(percent: Option<u32>, message: &str) -> Progress {
    Progress {
        percent,
        message: message.to_owned(),
        at: None,
    }
}

/// The report a read found at the Backend time `micros`.
fn found(percent: Option<u32>, message: &str, micros: i64) -> Reported {
    Reported {
        report: report(percent, message),
        read_at: Ts::try_from(micros).expect("an instant"),
    }
}

fn polled_with(waiting: Waiting, progress: Option<Reported>) -> Polled {
    Polled {
        branches: Vec::new(),
        waiting,
        progress,
    }
}

fn start_reporting(node: &FakeNode, call_id: CallId) -> (Call, JoinHandle<()>) {
    start_call_listing(
        node,
        call_id,
        BranchFrames::Declined,
        ProgressFrames::Wanted,
    )
}

#[tokio::test(start_paused = true)]
async fn a_progress_frame_carries_exactly_the_time_the_backend_stamped_on_the_report() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    let stamped = Progress {
        at: Some(Ts::try_from(7 * SECOND + 250).expect("an instant").into()),
        ..report(Some(40), "exporting")
    };
    node.will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(Reported {
            report: stamped.clone(),
            read_at: Ts::try_from(10 * SECOND).expect("an instant"),
        }),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(call.next_frame().await, progress_frame(stamped));
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_lists_progress_is_sent_the_report_a_read_found_and_is_read_by_the_wake_that_reads_it()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(40), "exporting", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(40), "exporting"))
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    assert_eq!(
        node.asked().polled,
        Vec::new(),
        "the plain poll reads no report"
    );
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_does_not_list_progress_is_sent_none_though_every_read_found_one() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(40), "exporting", 10 * SECOND)),
    )))
    .will_poll_with_branches(Ok(polled_with(
        answered_with(Vec::new()),
        Some(found(Some(41), "exporting", 20 * SECOND)),
    )));

    let (mut call, _conversation) = start_call_listing(
        &node,
        call_id,
        BranchFrames::Wanted,
        ProgressFrames::Declined,
    );

    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_report_is_sent_after_the_branches_of_its_wake_and_before_the_next_read() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(Polled {
        branches: vec![ended("eu", b"e")],
        waiting: polling(Duration::from_secs(1)),
        progress: Some(found(Some(10), "a", 10 * SECOND)),
    }))
    .will_poll_with_branches(Ok(polled_with(
        answered_with(vec![ended("eu", b"e")]),
        None,
    )));

    let (mut call, _conversation) =
        start_call_listing(&node, call_id, BranchFrames::Wanted, ProgressFrames::Wanted);

    assert_eq!(call.next_frame().await, branch_frame(ended("eu", b"e")));
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(10), "a"))
    );
    assert_eq!(call.next_frame().await, final_with(vec![ended("eu", b"e")]));
}

#[tokio::test(start_paused = true)]
async fn the_report_a_stream_already_sent_is_not_sent_again_by_a_later_wake() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    for micros in [10 * SECOND, 12 * SECOND, 40 * SECOND] {
        node.will_poll_with_progress(Ok(polled_with(
            polling(Duration::from_secs(1)),
            Some(found(Some(40), "exporting", micros)),
        )));
    }
    node.will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(40), "exporting"))
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
}

#[tokio::test(start_paused = true)]
async fn a_report_that_changed_after_the_window_is_sent_by_the_wake_that_finds_it() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(40), "a", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(41), "a", 11 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(40), "a"))
    );
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(41), "a"))
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
}

#[tokio::test(start_paused = true)]
async fn a_report_that_changed_inside_the_window_is_held_and_read_again_when_the_window_opens_not_at_the_poll_interval()
 {
    let call_id = CallId::generate();
    let poll_interval = Duration::from_hours(1);
    let node = FakeNode::new();
    // The first read opens the stream and the loop reads once more, so the report A is found twice.
    node.will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(10), "a", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_millis(100)),
        Some(found(Some(10), "a", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(20), "a", 10 * SECOND + 100_000)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(30), "a", 11 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));
    let started = Instant::now();

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(10), "a"))
    );
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(30), "a")),
        "the report the read at the window's end found wins over the one held before it"
    );
    assert_eq!(
        started.elapsed(),
        Duration::from_millis(100) + Duration::from_millis(900),
        "the stream woke when the window opened, not at its poll interval"
    );
    assert_eq!(node.asked().progress_polled.len(), 4);
}

#[tokio::test(start_paused = true)]
async fn an_answer_is_followed_by_no_report_even_one_the_read_carries() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        answered_with(Vec::new()),
        Some(found(Some(99), "late", 10 * SECOND)),
    )));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_refused_wake_ends_with_its_final_and_no_report() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Err(CallRefused::NotFound { call_id }));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    let last = call.next_frame().await;
    assert!(matches!(last.frame, Some(Frame::Final(_))), "{last:?}");
    assert!(call.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_report_whose_frame_could_not_be_sent_ends_the_stream_and_nothing_is_read_after_it() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(10), "a", 10 * SECOND)),
    )));

    let (call, conversation) = start_reporting(&node, call_id);
    drop(call.server);
    closed(conversation).await;

    assert_eq!(node.asked().progress_polled.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_keepalive_resends_no_report() {
    let call_id = CallId::generate();
    let keepalive_every = Duration::from_secs(5);
    let node = FakeNode::keeping_alive_every(keepalive_every);
    for micros in [10 * SECOND, 10 * SECOND, 15 * SECOND, 20 * SECOND] {
        node.will_poll_with_progress(Ok(polled_with(
            polling(Duration::from_hours(1)),
            Some(found(Some(10), "a", micros)),
        )));
    }

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(10), "a"))
    );
    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(call.next_frame().await, keepalive());
    assert_eq!(
        node.asked().progress_polled.len(),
        4,
        "each keepalive wake reads the call, and the report found again is not sent again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_change_of_the_call_that_leaves_the_report_as_it_was_sends_no_frame() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_hours(24));
    for _ in 0..2 {
        node.will_poll_with_progress(Ok(polled_with(
            polling(Duration::from_hours(1)),
            Some(found(Some(40), "exporting", 10 * SECOND)),
        )));
    }
    node.will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));
    let changes = node.will_watch(call_id);
    let (mut call, _conversation) = start_reporting(&node, call_id);
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(40), "exporting"))
    );

    changes.changed(call_id);
    for _ in 0..10_000 {
        if node.asked().progress_polled.len() >= 2 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        node.asked().progress_polled.len(),
        2,
        "the change woke the stream, which read the call and found the same report"
    );
    changes.changed(call_id);

    assert_eq!(
        call.next_frame().await,
        final_with(Vec::new()),
        "the frame after the first report is the Final: the wake that found the report again sent none"
    );
}

#[tokio::test(start_paused = true)]
async fn a_report_with_no_percent_with_zero_and_with_an_empty_message_is_sent_as_it_is() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    for (percent, message, micros) in [
        (None, "", 10 * SECOND),
        (Some(0), "", 12 * SECOND),
        (Some(100), "done", 14 * SECOND),
    ] {
        node.will_poll_with_progress(Ok(polled_with(
            polling(Duration::from_secs(1)),
            Some(found(percent, message, micros)),
        )));
    }
    node.will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(call.next_frame().await, progress_frame(report(None, "")));
    assert_eq!(call.next_frame().await, progress_frame(report(Some(0), "")));
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(100), "done"))
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
}

/// How many reads of each kind a stream made before it ended: plain, with branches, with the report alone.
async fn reads_of(node: &FakeNode, branches: BranchFrames, progress: ProgressFrames) -> [usize; 3] {
    let call_id = CallId::generate();
    let (mut call, _conversation) = start_call_listing(node, call_id, branches, progress);
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    let asked = node.asked();
    [
        asked.polled.len(),
        asked.branch_polled.len(),
        asked.progress_polled.len(),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_is_sent_neither_branches_nor_progress_reads_the_call_plainly() {
    let node = FakeNode::new();
    node.will_poll(Ok(answered_with(Vec::new())));

    let reads = reads_of(&node, BranchFrames::Declined, ProgressFrames::Declined).await;

    assert_eq!(reads, [1, 0, 0]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_is_sent_progress_alone_reads_the_report_and_not_the_branches() {
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let reads = reads_of(&node, BranchFrames::Declined, ProgressFrames::Wanted).await;

    assert_eq!(reads, [0, 0, 1]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_is_sent_branches_alone_reads_them_with_the_call() {
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled_with(answered_with(Vec::new()), None)));

    let reads = reads_of(&node, BranchFrames::Wanted, ProgressFrames::Declined).await;

    assert_eq!(reads, [0, 1, 0]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_is_sent_branches_and_progress_reads_them_with_the_call_and_nothing_else() {
    let node = FakeNode::new();
    node.will_poll_with_branches(Ok(polled_with(answered_with(Vec::new()), None)));

    let reads = reads_of(&node, BranchFrames::Wanted, ProgressFrames::Wanted).await;

    assert_eq!(reads, [0, 1, 0]);
}

#[tokio::test(start_paused = true)]
async fn a_held_report_wakes_the_stream_at_its_poll_when_the_poll_comes_before_the_window_opens() {
    let call_id = CallId::generate();
    let poll_interval = Duration::from_hours(1);
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(10), "a", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_millis(100)),
        Some(found(Some(10), "a", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_millis(200)),
        Some(found(Some(20), "a", 10 * SECOND + 100_000)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(20), "a", 10 * SECOND + 300_000)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(poll_interval),
        Some(found(Some(20), "a", 11 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));
    let started = Instant::now();

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(10), "a"))
    );
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(20), "a"))
    );
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(1),
        "the stream woke at its own poll 200 ms after the hold, then at the window's end 700 ms later"
    );
    assert_eq!(node.asked().progress_polled.len(), 5);
}

#[tokio::test(start_paused = true)]
async fn the_report_of_an_attempt_a_retry_replaced_is_not_sent_again_to_a_stream_that_was_sent_it_and_the_new_attempts_lower_report_is()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(80), "attempt 1", 10 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(80), "attempt 1", 11 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(80), "attempt 1", 12 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(
        polling(Duration::from_secs(1)),
        Some(found(Some(5), "attempt 2", 13 * SECOND)),
    )))
    .will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(80), "attempt 1"))
    );
    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(5), "attempt 2")),
        "the report the retry left on the record is not resent, and the new attempt's lower percent is sent"
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_starts_while_a_retry_has_not_reported_is_sent_the_old_attempts_report_once()
{
    let call_id = CallId::generate();
    let node = FakeNode::new();
    for micros in [10 * SECOND, 11 * SECOND, 12 * SECOND] {
        node.will_poll_with_progress(Ok(polled_with(
            polling(Duration::from_secs(1)),
            Some(found(Some(80), "attempt 1", micros)),
        )));
    }
    node.will_poll_with_progress(Ok(polled_with(answered_with(Vec::new()), None)));

    let (mut call, _conversation) = start_reporting(&node, call_id);

    assert_eq!(
        call.next_frame().await,
        progress_frame(report(Some(80), "attempt 1"))
    );
    assert_eq!(call.next_frame().await, final_with(Vec::new()));
    assert!(call.next().await.is_none());
}
