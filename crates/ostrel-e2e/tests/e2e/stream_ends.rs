//! The ways a stream ends that its two natural completions are not: each is the end of the call, and each side of
//! it is told what it ends with. The Responder is told by `CancelInvocation` and `StreamEnd`, the caller by the
//! `Final` frame after the last item. Every end here goes through the Backend, on one node and across two.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_proto::ostrel::gateway::v1::{
    CancelAck, CancelCall, Detach, Executed, Outcome, OutcomeCode, Result as WireResult,
    SessionClientFrame, invoke_client_frame, invoke_server_frame, result as wire_result,
    session_client_frame, session_server_frame,
};

use ostrel_core::armed_waits::STREAM_DRAIN_GRACE_LABEL;

use crate::session::{frame, next_frame};
use crate::stream_capability::CHAT;
use crate::stream_invocation::item;
use crate::stream_items::{
    Placement, Stream, open_stream_idling, open_stream_stopping, open_stream_with,
};
use crate::support::{Test, triple};

/// How long the ops of these scenarios may take no item before their stream ends.
const IDLE_TIMEOUT: &str = "10s";

/// A move of the clock past the idle timeout that stays inside the lease of a node (fifteen seconds).
const PAST_THE_IDLE_TIMEOUT: Duration = Duration::from_secs(11);

/// The Responder acknowledges the stop it was told, which ends its attempt and so the call.
fn cancel_ack(stream: &Stream) -> SessionClientFrame {
    frame(session_client_frame::Frame::Result(WireResult {
        r#ref: Some(stream.attempt.clone()),
        result: Some(wire_result::Result::Cancelled(CancelAck {})),
    }))
}

impl Stream {
    /// What the Responder is told when its stream ends: the stop, then the end of the stream with its outcome.
    async fn responder_is_told_the_stream_ended(
        &mut self,
    ) -> Result<(String, Outcome), Box<dyn std::error::Error>> {
        let cancel = loop {
            let frame = next_frame(&mut self.session).await?;
            if let session_server_frame::Frame::Cancel(cancel) = frame {
                break cancel;
            }
            if !matches!(frame, session_server_frame::Frame::StreamCredits(_)) {
                return Err(format!("the Responder was sent {frame:?}, not a stop").into());
            }
        };
        let end = loop {
            let frame = next_frame(&mut self.session).await?;
            if let session_server_frame::Frame::StreamEnd(end) = frame {
                break end;
            }
            if !matches!(frame, session_server_frame::Frame::StreamCredits(_)) {
                return Err(
                    format!("the Responder was sent {frame:?}, not the end of its stream").into(),
                );
            }
        };
        assert_eq!(end.r#ref, Some(self.attempt.clone()));
        Ok((
            cancel.reason,
            end.outcome.ok_or("the end of the stream has no outcome")?,
        ))
    }

    /// The outcome the caller is sent in its `Final` frame.
    async fn caller_is_told_the_call_ended(
        &mut self,
    ) -> Result<Outcome, Box<dyn std::error::Error>> {
        let read = self.caller_reads().await?;
        let invoke_server_frame::Frame::Final(done) = read else {
            return Err(format!("the caller was sent {read:?}, not the final frame").into());
        };
        Ok(done.outcome.ok_or("the final frame has no outcome")?)
    }
}

async fn an_idle_stream_ends_for_both_sides(placement: Placement) -> Test {
    let mut stream = open_stream_idling(CHAT, placement, (0, 0), Some(IDLE_TIMEOUT)).await?;
    stream.until_both_watch().await?;

    stream.cluster.advance_clock(PAST_THE_IDLE_TIMEOUT).await?;
    stream
        .cluster
        .until_reapers_passed(ExpiryKind::StreamIdle)
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "IDLE_TIMEOUT");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::DeadlineExceeded, "IDLE_TIMEOUT")
    );
    assert_eq!(
        triple(&outcome),
        (
            OutcomeCode::DeadlineExceeded,
            Executed::Unknown,
            "IDLE_TIMEOUT"
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_stream_ends_for_both_sides_on_one_node() -> Test {
    Box::pin(an_idle_stream_ends_for_both_sides(Placement::OneNode)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_stream_ends_for_both_sides_across_two_nodes() -> Test {
    Box::pin(an_idle_stream_ends_for_both_sides(Placement::TwoNodes)).await
}

/// A move of the clock past the lease of a node (fifteen seconds).
const PAST_THE_NODE_LEASE: Duration = Duration::from_secs(16);

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_whose_caller_node_is_lost_ends_interrupted_for_its_responder() -> Test {
    let mut stream = open_stream_idling(CHAT, Placement::TwoNodes, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream
        .cluster
        .nodes
        .get_mut(stream.caller_node)
        .ok_or("the caller's node is no node")?
        .kill()
        .await?;
    stream
        .cluster
        .advance_clock_past_a_node_lease(PAST_THE_NODE_LEASE)
        .await?;
    stream
        .cluster
        .until_reapers_passed(ExpiryKind::NodeLease)
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;

    assert_eq!(reason, "STREAM_INTERRUPTED");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::StreamInterrupted, "")
    );
    Ok(())
}

async fn a_caller_that_cancels_ends_the_stream_for_both_sides(placement: Placement) -> Test {
    let mut stream = open_stream_idling(CHAT, placement, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream
        .caller_sends(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: "no longer wanted".to_owned(),
        }))
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "no longer wanted");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::Cancelled, "")
    );
    assert_eq!(
        triple(&outcome),
        (OutcomeCode::Cancelled, Executed::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_cancels_ends_the_stream_for_both_sides_on_one_node() -> Test {
    Box::pin(a_caller_that_cancels_ends_the_stream_for_both_sides(
        Placement::OneNode,
    ))
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_cancels_ends_the_stream_for_both_sides_across_two_nodes() -> Test {
    Box::pin(a_caller_that_cancels_ends_the_stream_for_both_sides(
        Placement::TwoNodes,
    ))
    .await
}

async fn a_caller_that_detaches_ends_the_stream_for_its_responder(placement: Placement) -> Test {
    let mut stream = open_stream_idling(CHAT, placement, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream
        .caller_sends(invoke_client_frame::Frame::Detach(Detach {}))
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;

    assert_eq!(reason, "CALLER_DETACHED");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::Cancelled, "CALLER_DETACHED")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_detaches_ends_the_stream_for_its_responder_on_one_node() -> Test {
    Box::pin(a_caller_that_detaches_ends_the_stream_for_its_responder(
        Placement::OneNode,
    ))
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_detaches_ends_the_stream_for_its_responder_across_two_nodes() -> Test {
    Box::pin(a_caller_that_detaches_ends_the_stream_for_its_responder(
        Placement::TwoNodes,
    ))
    .await
}

/// How long the nodes of a scenario give the streams of a draining node (`node.stream_drain_grace`).
const STREAM_DRAIN_GRACE: Duration = Duration::from_secs(1);

/// Which node of a stream drains.
#[derive(Clone, Copy)]
enum Draining {
    TheCallersNode,
    TheRespondersNode,
}

async fn a_draining_node_ends_its_streams_after_the_grace_for_both_sides(
    draining: Draining,
) -> Test {
    let mut stream = open_stream_idling(CHAT, Placement::TwoNodes, (0, 0), None).await?;
    stream.until_both_watch().await?;
    let node = match draining {
        Draining::TheCallersNode => stream.caller_node,
        Draining::TheRespondersNode => stream.responder_node,
    };

    stream.cluster.node(node).terminate()?;
    stream
        .cluster
        .until_asleep(node, STREAM_DRAIN_GRACE_LABEL)
        .await?;
    stream.responder_item(1, "in flight").await?;
    let flushed = stream.caller_reads_an_item().await?;
    stream.cluster.advance_clock(STREAM_DRAIN_GRACE).await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(
        flushed,
        (1, item("in flight")),
        "an item in flight is delivered during the grace"
    );
    assert_eq!(reason, "STREAM_INTERRUPTED");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::StreamInterrupted, "")
    );
    assert_eq!(
        triple(&outcome),
        (OutcomeCode::StreamInterrupted, Executed::Unknown, "")
    );
    let drain_timeout = stream.cluster.timing().drain_timeout;
    let exit = stream
        .cluster
        .nodes
        .get_mut(node)
        .ok_or("the draining node is no node")?
        .exited_within(drain_timeout + ostrel_e2e::wait::GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draining_callers_node_ends_its_streams_after_the_grace_for_both_sides() -> Test {
    Box::pin(
        a_draining_node_ends_its_streams_after_the_grace_for_both_sides(Draining::TheCallersNode),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draining_responders_node_ends_its_streams_after_the_grace_for_both_sides() -> Test {
    Box::pin(
        a_draining_node_ends_its_streams_after_the_grace_for_both_sides(
            Draining::TheRespondersNode,
        ),
    )
    .await
}

/// How long a node lets an attempt that was told to stop run on before it counts as gone.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// A move of the clock past `STOP_GRACE` that stays inside the lease of a node (fifteen seconds).
const PAST_THE_STOP_GRACE: Duration = Duration::from_secs(11);

async fn until_the_stop_grace_ends_the_call(stream: &Stream) -> Test {
    stream
        .cluster
        .advance_clock_past_a_node_lease(PAST_THE_STOP_GRACE)
        .await?;
    stream
        .cluster
        .until_reapers_passed(ExpiryKind::StopGrace)
        .await?;
    Ok(())
}

async fn a_responder_whose_session_drops_ends_its_stream_interrupted_for_its_caller(
    placement: Placement,
) -> Test {
    let mut stream = open_stream_stopping(CHAT, placement, (0, 0), None, Some(STOP_GRACE)).await?;
    stream.until_both_watch().await?;

    stream.session.close();
    while stream
        .session
        .next(ostrel_e2e::wait::GRACE)
        .await?
        .is_some()
    {}
    until_the_stop_grace_ends_the_call(&stream).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(
        triple(&outcome),
        (OutcomeCode::StreamInterrupted, Executed::Unknown, ""),
        "the stream was interrupted when its Session dropped, and the attempt nobody ends is given up at its stop grace, a lease away"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_session_drops_ends_its_stream_interrupted_for_its_caller_on_one_node()
-> Test {
    Box::pin(
        a_responder_whose_session_drops_ends_its_stream_interrupted_for_its_caller(
            Placement::OneNode,
        ),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_session_drops_ends_its_stream_interrupted_for_its_caller_across_two_nodes()
-> Test {
    Box::pin(
        a_responder_whose_session_drops_ends_its_stream_interrupted_for_its_caller(
            Placement::TwoNodes,
        ),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_whose_responder_node_is_lost_ends_interrupted_for_its_caller() -> Test {
    let mut stream =
        open_stream_stopping(CHAT, Placement::TwoNodes, (0, 0), None, Some(STOP_GRACE)).await?;
    stream.until_both_watch().await?;

    stream
        .cluster
        .nodes
        .get_mut(stream.responder_node)
        .ok_or("the Responder's node is no node")?
        .kill()
        .await?;
    stream
        .cluster
        .advance_clock_past_a_node_lease(PAST_THE_NODE_LEASE)
        .await?;
    stream
        .cluster
        .until_reapers_passed(ExpiryKind::NodeLease)
        .await?;
    until_the_stop_grace_ends_the_call(&stream).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(
        triple(&outcome),
        (OutcomeCode::StreamInterrupted, Executed::Unknown, "")
    );
    Ok(())
}

/// The deadline of the calls of the scenario that ends at it, which stays inside the lease of a node.
const CALL_DEADLINE: Duration = Duration::from_secs(10);

async fn a_stream_that_reaches_its_call_deadline_ends_for_both_sides(placement: Placement) -> Test {
    let mut stream = open_stream_with(CHAT, placement, (0, 0), None, None, |header| {
        header.timeout = prost_types::Duration::try_from(CALL_DEADLINE).ok();
    })
    .await?;
    stream.until_both_watch().await?;

    stream.cluster.advance_clock(PAST_THE_IDLE_TIMEOUT).await?;
    stream
        .cluster
        .until_reapers_passed(ExpiryKind::CallDeadline)
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "DEADLINE");
    assert_eq!(
        (end.code(), end.detail_code.as_str()),
        (OutcomeCode::DeadlineExceeded, "")
    );
    assert_eq!(
        triple(&outcome),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_that_reaches_its_call_deadline_ends_for_both_sides_on_one_node() -> Test {
    Box::pin(a_stream_that_reaches_its_call_deadline_ends_for_both_sides(
        Placement::OneNode,
    ))
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_that_reaches_its_call_deadline_ends_for_both_sides_across_two_nodes() -> Test {
    Box::pin(a_stream_that_reaches_its_call_deadline_ends_for_both_sides(
        Placement::TwoNodes,
    ))
    .await
}

const STREAM_ITEMS: &str = "ostrel_stream_items_total";

#[tokio::test(flavor = "multi_thread")]
async fn the_items_appended_to_a_stream_are_counted_by_op_and_direction_on_the_node_that_appended_them()
-> Test {
    let mut stream = open_stream_idling(CHAT, Placement::TwoNodes, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream.caller_item(2, "second").await?;
    stream.responder_reads_an_item().await?;
    stream.responder_item(1, "first down").await?;
    stream.responder_item(2, "second down").await?;
    stream.caller_reads_an_item().await?;
    stream.caller_reads_an_item().await?;

    let (up, down) = (
        &[("op", CHAT), ("direction", "up")][..],
        &[("op", CHAT), ("direction", "down")][..],
    );
    let counted = ostrel_e2e::wait::until("the items counted", ostrel_e2e::wait::GRACE, || async {
        let up = crate::support::per_node(&stream.cluster, STREAM_ITEMS, up)
            .await
            .ok()?;
        let down = crate::support::per_node(&stream.cluster, STREAM_ITEMS, down)
            .await
            .ok()?;
        (up == [2.0, 0.0] && down == [0.0, 2.0]).then_some((up, down))
    })
    .await?;

    assert_eq!(
        counted,
        (vec![2.0, 0.0], vec![0.0, 2.0]),
        "the header's item and the second item on the caller's node, the two of the Responder on its own"
    );
    Ok(())
}

/// A message that fits no op's `max_item_bytes` of the scenarios (64).
fn oversized() -> Vec<u8> {
    item(&"x".repeat(70))
}

async fn a_caller_whose_item_is_over_the_limit_has_its_call_rejected(placement: Placement) -> Test {
    let mut stream = open_stream_idling(CHAT, placement, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream
        .caller_sends(invoke_client_frame::Frame::Item(
            ostrel_proto::ostrel::gateway::v1::Item {
                seq: 2,
                payload: oversized(),
            },
        ))
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "REJECTED");
    assert_eq!(end.code(), OutcomeCode::Rejected);
    assert_eq!(
        (outcome.code(), outcome.reject_reason(), outcome.executed()),
        (
            OutcomeCode::Rejected,
            ostrel_proto::ostrel::gateway::v1::RejectReason::PayloadTooLarge,
            Executed::Unknown
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_item_is_over_the_limit_has_its_call_rejected_on_one_node() -> Test {
    Box::pin(a_caller_whose_item_is_over_the_limit_has_its_call_rejected(
        Placement::OneNode,
    ))
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_item_is_over_the_limit_has_its_call_rejected_across_two_nodes() -> Test {
    Box::pin(a_caller_whose_item_is_over_the_limit_has_its_call_rejected(
        Placement::TwoNodes,
    ))
    .await
}

async fn a_responder_whose_item_is_over_the_limit_has_its_call_failed(
    placement: Placement,
) -> Test {
    let mut stream = open_stream_idling(CHAT, placement, (0, 0), None).await?;
    stream.until_both_watch().await?;

    stream
        .responder_sends(session_client_frame::Frame::Item(
            ostrel_proto::ostrel::gateway::v1::SessionItem {
                r#ref: Some(stream.attempt.clone()),
                seq: 1,
                payload: oversized(),
            },
        ))
        .await?;
    let (reason, end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "RESPONDER_FAILED");
    assert_eq!(end.code(), OutcomeCode::ResponderFailed);
    assert_eq!(
        (outcome.code(), outcome.detail_code.as_str()),
        (OutcomeCode::ResponderFailed, "PAYLOAD_TOO_LARGE")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_item_is_over_the_limit_has_its_call_failed_on_one_node() -> Test {
    Box::pin(a_responder_whose_item_is_over_the_limit_has_its_call_failed(Placement::OneNode)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_item_is_over_the_limit_has_its_call_failed_across_two_nodes() -> Test {
    Box::pin(a_responder_whose_item_is_over_the_limit_has_its_call_failed(Placement::TwoNodes))
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_sends_more_items_than_the_op_allows_has_its_call_failed_with_max_items()
-> Test {
    let mut stream = open_stream_idling(CHAT, Placement::TwoNodes, (0, 0), None).await?;
    stream.until_both_watch().await?;

    for seq in 1..=10 {
        stream.responder_item(seq, "an item").await?;
        if seq < 10 {
            stream.caller_reads_an_item().await?;
            stream
                .caller_sends(invoke_client_frame::Frame::Credits(
                    ostrel_proto::ostrel::gateway::v1::Credits {
                        items: 1,
                        bytes: 64,
                    },
                ))
                .await?;
        }
    }
    let (reason, _end) = stream.responder_is_told_the_stream_ended().await?;
    stream.session.send(cancel_ack(&stream)).await?;
    let outcome = stream.caller_is_told_the_call_ended().await?;

    assert_eq!(reason, "RESPONDER_FAILED");
    assert_eq!(
        (outcome.code(), outcome.detail_code.as_str()),
        (OutcomeCode::ResponderFailed, "MAX_ITEMS")
    );
    Ok(())
}
