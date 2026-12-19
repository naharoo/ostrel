use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_core::admission::rejection::{AdmissionError, Rejection};
use ostrel_core::attachments::{Attached, Attachment, CallRefused, Finished, Polled, Waiting};
use ostrel_core::cancellation::CallRole;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, AttachHeader, BranchResult, CancelCall, InvokeServerFrame,
    attach_client_frame, invoke_server_frame::Frame,
};
use tonic::Code;

use super::*;
use crate::gateway::frame_stream::{FrameSink, FrameStream, frame_channel, next_frame};
use crate::gateway::frames::{attached, branch_frame, final_outcome};
use crate::gateway::test_support::{
    CLIENT, FakeNode, access_token, authenticated_client, authentication_trusting_users,
    cancel_stopping, capturing_logs, conversation_ended, deadline, ok_outcome,
    until_the_stream_ends,
};

/// One `Attach`: the client frames the test sends, and what the conversation answered.
struct Attach {
    client: FrameSink<AttachClientFrame>,
    server: Result<FrameStream<InvokeServerFrame>, Status>,
}

async fn attach(node: &FakeNode, first: AttachClientFrame) -> Attach {
    attach_sending(node, first, BranchFrames::Declined).await
}

async fn attach_sending(
    node: &FakeNode,
    first: AttachClientFrame,
    branches: BranchFrames,
) -> Attach {
    attach_listing(node, first, branches, ProgressFrames::Declined).await
}

/// A call whose caller lists, or not, the capabilities that make it a frame per branch and its progress.
async fn attach_listing(
    node: &FakeNode,
    first: AttachClientFrame,
    branches: BranchFrames,
    progress: ProgressFrames,
) -> Attach {
    let (client, frames) = frame_channel::<AttachClientFrame>();
    client.send(first).await.expect("the conversation reads");
    let server = serve(
        &node.service(),
        authenticated_client().await,
        branches,
        progress,
        Box::pin(frames),
    )
    .await;
    Attach { client, server }
}

/// An `Attach` whose client closes its stream without sending anything.
async fn attach_without_frames(node: &FakeNode) -> Status {
    let (client, frames) = frame_channel::<AttachClientFrame>();
    drop(client);
    serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        Box::pin(frames),
    )
    .await
    .err()
    .expect("the attach was refused")
}

fn header(header: AttachHeader) -> AttachClientFrame {
    AttachClientFrame {
        frame: Some(attach_client_frame::Frame::Header(header)),
    }
}

fn to_call(call_id: CallId) -> AttachHeader {
    AttachHeader {
        call_id: call_id.to_string(),
        ..AttachHeader::default()
    }
}

impl Attach {
    fn stream(&mut self) -> &mut FrameStream<InvokeServerFrame> {
        self.server.as_mut().expect("the attach was accepted")
    }

    async fn next_frame(&mut self) -> InvokeServerFrame {
        next_frame(self.stream())
            .await
            .expect("a server frame")
            .expect("a frame, not a status")
    }

    async fn ended(&mut self) -> bool {
        next_frame(self.stream()).await.is_none()
    }

    async fn until_ended(&mut self) -> Vec<Result<InvokeServerFrame, Status>> {
        until_the_stream_ends(self.stream()).await
    }

    fn refusal(self) -> Status {
        self.server.err().expect("the attach was refused")
    }
}

#[tokio::test]
async fn the_first_frame_of_an_attach_must_be_its_header() {
    let node = FakeNode::new();

    let refused = attach(
        &node,
        AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Cancel(CancelCall {
                reason: "before any header".to_owned(),
            })),
        },
    )
    .await;

    let status = refused.refusal();
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the first frame of a call stream must be its header"
    );
    assert!(
        node.asked().attached.is_empty(),
        "a broken protocol attaches to nothing"
    );
}

#[tokio::test]
async fn an_attach_that_ends_before_its_header_is_refused() {
    let node = FakeNode::new();

    let refused = attach_without_frames(&node).await;

    assert_eq!(
        refused.message(),
        "the call stream ended before its header frame"
    );
}

#[tokio::test]
async fn an_attach_whose_client_stream_fails_carries_the_failure() {
    let node = FakeNode::new();
    let (client, frames) = frame_channel::<AttachClientFrame>();
    client.fail(Status::cancelled("the caller hung up")).await;

    let refused = serve(
        &node.service(),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        Box::pin(frames),
    )
    .await
    .err()
    .expect("the attach was refused");

    assert_eq!(refused.code(), Code::Cancelled);
    assert_eq!(refused.message(), "the caller hung up");
}

#[tokio::test]
async fn an_attachment_whose_caller_stopped_reading_is_not_waited_on() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))));

    let attach = attach(&node, header(to_call(call_id))).await;
    drop(attach.server);
    conversation_ended(&attach.client).await;

    assert_eq!(
        node.asked().attached,
        vec![(CLIENT.to_owned(), call_id, None, None)]
    );
    assert!(
        node.asked().polled.is_empty(),
        "a caller that is gone has nothing read for it"
    );
}

#[tokio::test]
async fn an_attach_whose_header_names_no_call_is_refused() {
    let node = FakeNode::new();

    let refused = attach(
        &node,
        header(AttachHeader {
            call_id: "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            ..AttachHeader::default()
        }),
    )
    .await;

    let status = refused.refusal();
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the frame names no call: identifier must start with `c_`"
    );
    assert!(
        node.asked().attached.is_empty(),
        "a refused attach joins no call"
    );
}

#[tokio::test]
async fn an_attachment_to_a_running_call_is_accepted_and_then_final() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })));

    let mut attach = attach(&node, header(to_call(call_id))).await;

    assert_eq!(
        attach.next_frame().await,
        attached(
            &Attachment::new(call_id, deadline()),
            node.keepalive_interval()
        )
    );
    assert_eq!(
        attach.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert!(attach.ended().await, "the rpc completes OK after its final");
    assert_eq!(
        node.asked().attached,
        vec![(CLIENT.to_owned(), call_id, None, None)]
    );
}

fn ended_branch(group: &str, payload: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: Some(ok_outcome()),
        payload: payload.to_vec(),
    }
}

#[tokio::test]
async fn an_attachment_that_lists_broadcast_is_sent_the_branches_that_ended_first_and_in_the_order_given()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::of_broadcast(
        call_id,
        deadline(),
    ))))
    .will_poll_with_branches(Ok(Polled {
        progress: None,
        branches: vec![ended_branch("eu", b"e"), ended_branch("us", b"u")],
        waiting: Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![ended_branch("eu", b"e"), ended_branch("us", b"u")],
        }),
    }));

    let mut attach = attach_sending(&node, header(to_call(call_id)), BranchFrames::Wanted).await;

    assert_eq!(
        attach.next_frame().await,
        attached(
            &Attachment::of_broadcast(call_id, deadline()),
            node.keepalive_interval()
        )
    );
    assert_eq!(
        attach.next_frame().await,
        branch_frame(ended_branch("eu", b"e"))
    );
    assert_eq!(
        attach.next_frame().await,
        branch_frame(ended_branch("us", b"u"))
    );
    let last = attach.next_frame().await;
    assert!(matches!(last.frame, Some(Frame::Final(_))), "{last:?}");
    assert!(attach.ended().await);
    assert_eq!(
        node.asked().branch_polled,
        vec![(
            Attachment::of_broadcast(call_id, deadline()),
            BTreeSet::new()
        )],
        "the attachment starts from the start: it was given no branch yet"
    );
}

#[tokio::test]
async fn an_attachment_that_does_not_list_broadcast_is_sent_its_final_alone() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: Vec::new().into(),
            branches: vec![ended_branch("eu", b"e")],
        })));

    let mut attach = attach(&node, header(to_call(call_id))).await;

    attach.next_frame().await;
    let last = attach.next_frame().await;
    assert!(matches!(last.frame, Some(Frame::Final(_))), "{last:?}");
    assert!(attach.ended().await);
    assert_eq!(node.asked().branch_polled, Vec::new());
}

#[tokio::test]
async fn an_attachment_to_a_finished_call_gets_its_final_at_once() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Finished(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));

    let mut attach = attach(&node, header(to_call(call_id))).await;

    assert_eq!(
        attach.next_frame().await,
        final_outcome(ok_outcome(), b"the response"),
        "a finished call needs no accepted frame"
    );
    assert!(attach.ended().await, "the rpc completes OK after its final");
}

#[tokio::test]
async fn an_attachment_to_a_finished_broadcast_gets_its_final_with_the_branches() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    let branches = vec![BranchResult {
        group: "east".to_owned(),
        outcome: Some(ok_outcome()),
        payload: b"east".to_vec(),
    }];
    node.will_attach(Ok(Attached::Finished(Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches: branches.clone(),
    })));

    let mut attach = attach(&node, header(to_call(call_id))).await;
    let frame = attach.next_frame().await;

    let Some(Frame::Final(ending)) = frame.frame else {
        panic!("a finished call ends with a final frame, got {frame:?}");
    };
    assert_eq!(ending.branches, branches);
    assert!(attach.ended().await, "the rpc completes OK after its final");
}

#[tokio::test]
async fn a_refused_party_and_an_unknown_call_are_answered_alike() {
    let call_id = CallId::generate();
    let refused_party = FakeNode::new();
    refused_party.will_attach(Err(CallRefused::NotFound { call_id }));
    let unknown_call = FakeNode::new();
    unknown_call.will_attach(Err(CallRefused::NotFound {
        call_id: CallId::generate(),
    }));

    let mut refused = attach(&refused_party, header(to_call(call_id))).await;
    let mut unknown = attach(&unknown_call, header(to_call(call_id))).await;

    let to_the_refused = refused.next_frame().await;
    assert_eq!(to_the_refused, unknown.next_frame().await);
    assert_eq!(
        to_the_refused,
        final_outcome(CallRefused::NotFound { call_id }.outcome(), &[])
    );
    assert!(refused.ended().await, "the rpc completes OK");
    assert!(unknown.ended().await, "the rpc completes OK");
}

#[tokio::test]
async fn an_attachment_waits_the_timeout_its_header_asks_for() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));

    let mut attach = attach(
        &node,
        header(AttachHeader {
            call_id: call_id.to_string(),
            timeout: Some(prost_types::Duration {
                seconds: 5,
                nanos: 500_000_000,
            }),
            ..AttachHeader::default()
        }),
    )
    .await;
    attach.next_frame().await;

    assert_eq!(
        node.asked().attached,
        vec![(
            CLIENT.to_owned(),
            call_id,
            Some(Duration::from_millis(5_500)),
            None
        )]
    );
}

#[tokio::test]
async fn an_attachment_timeout_that_is_not_positive_is_refused() {
    let call_id = CallId::generate();
    let refused = [
        prost_types::Duration {
            seconds: 0,
            nanos: 0,
        },
        prost_types::Duration {
            seconds: -1,
            nanos: 0,
        },
    ];

    for timeout in refused {
        let node = FakeNode::new();

        let mut attach = attach(
            &node,
            header(AttachHeader {
                call_id: call_id.to_string(),
                timeout: Some(timeout),
                ..AttachHeader::default()
            }),
        )
        .await;

        assert_eq!(
            attach.next_frame().await,
            final_outcome(
                AdmissionError::Rejected(Rejection::TimeoutNotPositive).outcome(),
                &[]
            ),
            "{timeout:?} is no wait at all"
        );
        assert!(
            node.asked().attached.is_empty(),
            "{timeout:?} attaches to nothing"
        );
    }
}

#[tokio::test]
async fn an_attach_that_names_a_user_is_refused_where_the_node_trusts_no_user_issuer() {
    let call_id = CallId::generate();
    let node = FakeNode::new();

    let mut attach = attach(
        &node,
        header(AttachHeader {
            call_id: call_id.to_string(),
            on_behalf_of: "a.user.jwt".to_owned(),
            ..AttachHeader::default()
        }),
    )
    .await;

    assert_eq!(
        attach.next_frame().await,
        final_outcome(
            AdmissionError::Rejected(Rejection::UserTokenInvalid(IssuedTokenError::MissingIssuer))
                .outcome(),
            &[]
        )
    );
    assert!(
        node.asked().attached.is_empty(),
        "a user token attaches to nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn an_attachment_takes_a_cancel_from_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_cancel(Ok(cancel_stopping(call_id)))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));

    let mut attach = attach(&node, header(to_call(call_id))).await;
    attach.next_frame().await;
    attach
        .client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Cancel(CancelCall {
                reason: "no longer needed".to_owned(),
            })),
        })
        .await
        .expect("the conversation reads");
    attach.next_frame().await;

    assert_eq!(
        node.asked().roles,
        vec![CallRole::Attached],
        "an attachment did not make the call, so the cancel rule judges its cancel"
    );
    assert_eq!(
        node.asked().cancelled.first().expect("one cancel").0,
        CLIENT
    );
}

#[tokio::test]
async fn an_attachment_takes_a_detach_from_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_keep_waiting(Duration::from_secs(1), 10);

    let mut attach = attach(&node, header(to_call(call_id))).await;
    attach.next_frame().await;
    attach
        .client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Detach(
                ostrel_gateway_proto::ostrel::gateway::v1::Detach {},
            )),
        })
        .await
        .expect("the conversation reads");

    assert!(attach.ended().await, "a detached stream closes");
}

#[tokio::test]
async fn an_attachment_refuses_a_second_header_on_its_own_stream() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_keep_waiting(Duration::from_secs(1), 10);

    let mut attach = attach(&node, header(to_call(call_id))).await;
    attach.next_frame().await;
    attach
        .client
        .send(header(to_call(call_id)))
        .await
        .expect("the conversation reads");

    let status = next_frame(attach.stream())
        .await
        .expect("a status")
        .expect_err("the stream fails");
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "an accepted request-response call takes only a cancel or a detach frame"
    );
}

#[tokio::test(start_paused = true)]
async fn what_an_attach_logs_is_in_the_context_of_the_call_it_waits_on() {
    let (logs, _logger) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_poll(Ok(Waiting::Poll {
            after: Duration::from_secs(1),
        }))
        .will_cancel(Err(CallRefused::NotFound { call_id }))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "".into(),
            branches: Vec::new(),
        })));
    let mut attach = attach(&node, header(to_call(call_id))).await;
    attach.next_frame().await;

    attach
        .client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Cancel(CancelCall {
                reason: "no longer needed".to_owned(),
            })),
        })
        .await
        .expect("the conversation reads");
    attach.next_frame().await;

    let line = logs
        .line_with("a cancel from a call's own stream failed")
        .expect("the failed cancel is logged");
    for field in [
        format!("call{{call_id={call_id}"),
        format!("client_id=\"{CLIENT}\""),
    ] {
        assert!(line.contains(&field), "{field} is not in {line}");
    }
}

#[tokio::test]
async fn an_attachment_is_accepted_with_the_keepalive_interval_the_node_keeps() {
    let call_id = CallId::generate();
    let node = FakeNode::keeping_alive_every(Duration::from_millis(7_500));
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll(Ok(Waiting::Answered(Finished {
            outcome: ok_outcome(),
            response: "the response".into(),
            branches: Vec::new(),
        })));

    let mut attach = attach(&node, header(to_call(call_id))).await;

    match attach.next_frame().await.frame {
        Some(Frame::Accepted(accepted)) => {
            assert!(accepted.attached, "an attachment joins a call by its id");
            assert_eq!(
                accepted.keepalive_interval,
                Some(prost_types::Duration {
                    seconds: 7,
                    nanos: 500_000_000
                })
            );
        }
        other => panic!("expected an accepted frame, got {other:?}"),
    }
}

#[tokio::test]
async fn an_attach_asks_for_the_call_on_the_listener_it_arrived_on_and_a_refusal_is_an_unknown_calls()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Err(CallRefused::NotFound { call_id }));

    let attach = attach(&node, header(to_call(call_id))).await;
    drop(attach.server);
    conversation_ended(&attach.client).await;

    assert_eq!(node.asked().listeners_of_named_calls, ["internal"]);
}

#[tokio::test]
async fn an_attachment_that_lists_broadcast_to_a_finished_broadcast_is_sent_every_branch_and_then_its_final()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    let branches = vec![
        ended_branch("us", b"u"),
        ended_branch("eu", b"e"),
        ended_branch("ap", b"a"),
    ];
    node.will_attach(Ok(Attached::Finished(Finished {
        outcome: ok_outcome(),
        response: Vec::new().into(),
        branches: branches.clone(),
    })));

    let mut attach = attach_sending(&node, header(to_call(call_id)), BranchFrames::Wanted).await;

    for branch in &branches {
        assert_eq!(attach.next_frame().await, branch_frame(branch.clone()));
    }
    let last = attach.next_frame().await;
    let Some(Frame::Final(ending)) = last.frame else {
        panic!("the call ends with a final frame, got {last:?}");
    };
    assert_eq!(
        ending.branches, branches,
        "the final carries what the frames did"
    );
    assert!(attach.ended().await, "nothing follows the final");
}

#[tokio::test]
async fn an_attachment_that_lists_broadcast_to_a_finished_call_with_no_branch_is_sent_its_final_alone()
 {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Finished(Finished {
        outcome: ok_outcome(),
        response: "the response".into(),
        branches: Vec::new(),
    })));

    let mut attach = attach_sending(&node, header(to_call(call_id)), BranchFrames::Wanted).await;

    assert_eq!(
        attach.next_frame().await,
        final_outcome(ok_outcome(), b"the response")
    );
    assert!(attach.ended().await);
}

fn reported(percent: u32, message: &str) -> ostrel_core::attachments::Reported {
    ostrel_core::attachments::Reported {
        report: ostrel_gateway_proto::ostrel::gateway::v1::Progress {
            percent: Some(percent),
            message: message.to_owned(),
            at: None,
        },
        read_at: ostrel_gateway_proto::identifiers::Ts::try_from(10_000_000_i64)
            .expect("an instant"),
    }
}

#[tokio::test(start_paused = true)]
async fn an_attachment_that_lists_progress_is_sent_the_latest_report_once_the_first_read_finds_it()
{
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_poll_with_progress(Ok(Polled {
            branches: Vec::new(),
            waiting: Waiting::Poll {
                after: Duration::from_secs(1),
            },
            progress: Some(reported(70, "joined mid-call")),
        }))
        .will_poll_with_progress(Ok(Polled {
            branches: Vec::new(),
            waiting: Waiting::Poll {
                after: Duration::from_secs(1),
            },
            progress: Some(reported(70, "joined mid-call")),
        }))
        .will_poll_with_progress(Ok(Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(Finished {
                outcome: ok_outcome(),
                response: Vec::new().into(),
                branches: Vec::new(),
            }),
            progress: None,
        }));

    let mut attach = attach_listing(
        &node,
        header(to_call(call_id)),
        BranchFrames::Declined,
        ProgressFrames::Wanted,
    )
    .await;

    assert_eq!(
        attach.next_frame().await,
        attached(
            &Attachment::new(call_id, deadline()),
            node.keepalive_interval()
        )
    );
    assert_eq!(
        attach.next_frame().await,
        crate::gateway::frames::progress_frame(reported(70, "joined mid-call").report)
    );
    let last = attach.next_frame().await;
    assert!(
        matches!(last.frame, Some(Frame::Final(_))),
        "the same report is sent once, not again by the wake that reads it again: {last:?}"
    );
}

const AMEND: &str = "acme.orders.v1.Orders/Amend";
const CREATE: &str = "acme.orders.v1.Orders/Create";

fn expecting(call_id: CallId, op: &str) -> AttachHeader {
    AttachHeader {
        call_id: call_id.to_string(),
        expected_op: op.to_owned(),
        ..AttachHeader::default()
    }
}

#[tokio::test]
async fn an_attach_that_names_the_op_it_expects_asks_the_node_for_a_call_of_that_op() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))));

    let attach = attach(&node, header(expecting(call_id, AMEND))).await;
    drop(attach.server);
    conversation_ended(&attach.client).await;

    assert_eq!(
        node.asked().attached,
        vec![(
            CLIENT.to_owned(),
            call_id,
            None,
            Some(AMEND.parse().expect("an op id"))
        )]
    );
}

#[tokio::test]
async fn an_attach_that_names_no_op_asks_the_node_for_a_call_of_any_op() {
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))));

    let attach = attach(&node, header(to_call(call_id))).await;
    drop(attach.server);
    conversation_ended(&attach.client).await;

    assert_eq!(
        node.asked().attached,
        vec![(CLIENT.to_owned(), call_id, None, None)]
    );
}

#[tokio::test]
async fn an_attach_whose_expected_op_is_not_an_op_id_fails_the_rpc_and_joins_no_call() {
    let node = FakeNode::new();

    let refused = attach(&node, header(expecting(CallId::generate(), "not an op"))).await;

    let status = refused.refusal();
    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the op an attach expects is not an op id: OpId must separate the service from the method with `/`"
    );
    assert!(
        node.asked().attached.is_empty(),
        "a refused attach joins no call"
    );
}

#[tokio::test]
async fn an_attach_the_node_refuses_for_another_op_ends_with_that_refusal_and_sends_nothing_of_the_call()
 {
    let call_id = CallId::generate();
    let refused = CallRefused::OtherOp {
        call_id,
        expected: Box::new(AMEND.parse().expect("an op id")),
        actual: Box::new(CREATE.parse().expect("an op id")),
    };
    let outcome = refused.outcome();
    let node = FakeNode::new();
    node.will_attach(Err(refused));

    let mut attach = attach(&node, header(expecting(call_id, AMEND))).await;

    assert_eq!(attach.next_frame().await, final_outcome(outcome, &[]));
    assert!(attach.ended().await, "the rpc completes OK after its final");
    assert!(
        node.asked().polled.is_empty(),
        "the call is not read for a party that was refused"
    );
}

#[tokio::test]
async fn an_attach_to_a_call_that_streams_is_answered_with_the_final_of_the_refusal_the_core_gave()
{
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach(Err(CallRefused::NotAttachable { call_id }));

    let mut attach = attach(&node, header(to_call(call_id))).await;

    assert_eq!(
        attach.next_frame().await,
        final_outcome(CallRefused::NotAttachable { call_id }.outcome(), &[]),
    );
    assert!(attach.ended().await);
}

#[tokio::test(start_paused = true)]
async fn what_an_attach_logs_carries_the_trace_and_span_of_the_call_it_waits_on() {
    let (logs, _logger) = capturing_logs();
    let call_id = CallId::generate();
    let node = FakeNode::new();
    node.will_attach_in(
        LogTrace {
            trace_id: ostrel_core::trace_context::TraceId::from_traceparent(
                "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            )
            .expect("a trace id"),
            call_span: ostrel_core::responders::SpanId::from_nonzero(
                std::num::NonZeroU64::new(0xa1).expect("a span number"),
            ),
        },
        Ok(Attached::Waiting(Attachment::new(call_id, deadline()))),
    )
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_poll(Ok(Waiting::Poll {
        after: Duration::from_secs(1),
    }))
    .will_cancel(Err(CallRefused::NotFound { call_id }))
    .will_poll(Ok(Waiting::Answered(Finished {
        outcome: ok_outcome(),
        response: "".into(),
        branches: Vec::new(),
    })));
    let mut attach = attach(&node, header(to_call(call_id))).await;
    attach.next_frame().await;

    attach
        .client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Cancel(CancelCall {
                reason: "no longer needed".to_owned(),
            })),
        })
        .await
        .expect("the conversation reads");
    attach.next_frame().await;

    let line = logs
        .line_with("a cancel from a call's own stream failed")
        .expect("the failed cancel is logged");
    for field in [
        "trace_id=0af7651916cd43dd8448eb211c80319c",
        "span_id=00000000000000a1",
    ] {
        assert!(line.contains(field), "{field} is not in {line}");
    }
}

// ---- the streams a user holds

/// An `Attach` of the user the fixtures' token names, on a listener that trusts its issuer.
async fn user_attach(node: &FakeNode, call_id: CallId) -> Attach {
    let (client, frames) = frame_channel::<AttachClientFrame>();
    client
        .send(header(AttachHeader {
            on_behalf_of: access_token().await,
            ..to_call(call_id)
        }))
        .await
        .expect("the conversation reads");
    let server = serve(
        &node.service_authenticating(authentication_trusting_users()),
        authenticated_client().await,
        BranchFrames::Declined,
        ProgressFrames::Declined,
        Box::pin(frames),
    )
    .await;
    Attach { client, server }
}

#[tokio::test(start_paused = true)]
async fn an_attach_of_a_user_at_the_cap_of_streams_is_refused_and_attaches_to_nothing() {
    let call_id = CallId::generate();
    let node = FakeNode::capping_user_streams(1);
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_keep_waiting(Duration::from_hours(1), 10);
    let mut held = user_attach(&node, call_id).await;
    held.next_frame().await;

    let refused = user_attach(&node, call_id).await.refusal();

    assert_eq!(refused.code(), Code::ResourceExhausted);
    assert_eq!(
        refused.message(),
        "the user holds 1 streams on this listener, the most it allows"
    );
    assert_eq!(node.asked().attached.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_attach_whose_user_holds_no_place_is_refused_at_a_cap_of_nothing_and_one_with_no_user_is_not()
 {
    let call_id = CallId::generate();
    let node = FakeNode::capping_user_streams(0);
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_keep_waiting(Duration::from_hours(1), 10);

    let refused = user_attach(&node, call_id).await.refusal();
    let mut client = attach(&node, header(to_call(call_id))).await;
    client.next_frame().await;

    assert_eq!(refused.code(), Code::ResourceExhausted);
    assert_eq!(node.asked().attached.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_attach_that_ended_gives_its_stream_slot_back() {
    let call_id = CallId::generate();
    let node = FakeNode::capping_user_streams(1);
    node.will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_attach(Ok(Attached::Waiting(Attachment::new(call_id, deadline()))))
        .will_keep_waiting(Duration::from_hours(1), 10);
    let mut first = user_attach(&node, call_id).await;
    first.next_frame().await;
    first
        .client
        .send(AttachClientFrame {
            frame: Some(attach_client_frame::Frame::Detach(
                ostrel_gateway_proto::ostrel::gateway::v1::Detach {},
            )),
        })
        .await
        .expect("the conversation reads");
    first.until_ended().await;

    let mut second = user_attach(&node, call_id).await;

    second.next_frame().await;
    assert_eq!(node.asked().attached.len(), 2);
}
