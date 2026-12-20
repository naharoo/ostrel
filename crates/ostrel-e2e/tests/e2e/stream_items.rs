//! The items, the credits and the half-close of a stream reach the other client: what a caller writes is read by
//! the node of the Responder and sent to it, and what the Responder writes is read by the node of the caller and
//! sent to it, on one node and across two, whichever of the notification of the stream and its poll wakes the reader.
//! Every stream goes through the Backend, so no scenario here is a same-node shortcut.

use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::pb::Invoice;
use ostrel_core::armed_waits::{CALL_WATCH_LABEL, STREAM_POLL_LABEL, instance_label};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::raw_client::{RawClient, RawError, RawStream, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, Credits, HalfClose, Invocation, InvokeClientFrame, InvokeServerFrame, Item,
    OutcomeCode, SessionClientFrame, SessionCredits, SessionHalfClose, SessionItem,
    invoke_client_frame, invoke_server_frame, session_client_frame, session_server_frame,
};
use prost::Message as _;

use crate::session::{Session, next_frame, result_frame};
use crate::stream_capability::{CALLER_WITH_STREAMS, CHAT, UPLOAD, WATCH, streaming_billing};
use crate::stream_invocation::{
    WINDOW_BYTES, WINDOW_ITEMS, header_frame, invocation_of, item, serving, windowed,
};
use crate::support::{
    BILLING_PACKAGE, Test, accepted_call_id, cluster_with, on_a_manual_clock, triple,
    with_tokens_out_of_reach_of_the_clock,
};

/// The advance of the clock that reaches a stream poll made just before it.
pub(crate) const STREAM_POLL: Duration = Duration::from_millis(200);

pub(crate) type Call = RawStream<InvokeClientFrame, InvokeServerFrame>;

/// One stream of a call that a caller and a Responder hold open.
pub(crate) struct Stream {
    pub(crate) cluster: Cluster,
    pub(crate) call: Call,
    pub(crate) session: Session,
    pub(crate) call_id: CallId,
    pub(crate) attempt: AttemptRef,
    pub(crate) invocation: Invocation,
    pub(crate) caller_node: usize,
    pub(crate) responder_node: usize,
}

/// Where the caller and the Responder of a stream are served.
#[derive(Clone, Copy)]
pub(crate) enum Placement {
    OneNode,
    TwoNodes,
}

impl Placement {
    pub(crate) fn nodes(self) -> usize {
        match self {
            Self::OneNode => 1,
            Self::TwoNodes => 2,
        }
    }

    pub(crate) fn responder_node(self) -> usize {
        match self {
            Self::OneNode => 0,
            Self::TwoNodes => 1,
        }
    }
}

/// A streaming call of `op` that is accepted and whose invocation the Responder read. `initial` is the grant of
/// the channel the Responder writes that the caller states.
async fn open_stream(
    op: &str,
    placement: Placement,
    initial: (u32, u64),
) -> Result<Stream, Box<dyn std::error::Error>> {
    open_stream_idling(op, placement, initial, None).await
}

/// As [`open_stream`] for ops that end after `idle_timeout` without an item, where one is given.
pub(crate) async fn open_stream_idling(
    op: &str,
    placement: Placement,
    initial: (u32, u64),
    idle_timeout: Option<&'static str>,
) -> Result<Stream, Box<dyn std::error::Error>> {
    open_stream_stopping(op, placement, initial, idle_timeout, None).await
}

/// As [`open_stream_idling`] for nodes that give up an attempt that was told to stop and never ended after
/// `stop_grace`.
pub(crate) async fn open_stream_stopping(
    op: &str,
    placement: Placement,
    initial: (u32, u64),
    idle_timeout: Option<&'static str>,
    stop_grace: Option<Duration>,
) -> Result<Stream, Box<dyn std::error::Error>> {
    open_stream_with(
        op,
        placement,
        initial,
        idle_timeout,
        stop_grace,
        |_header| {},
    )
    .await
}

/// As [`open_stream_stopping`], with `adjust` changing the header of the call.
pub(crate) async fn open_stream_with(
    op: &str,
    placement: Placement,
    initial: (u32, u64),
    idle_timeout: Option<&'static str>,
    stop_grace: Option<Duration>,
    adjust: impl FnOnce(&mut ostrel_gateway_proto::ostrel::gateway::v1::CallHeader),
) -> Result<Stream, Box<dyn std::error::Error>> {
    let windowed = move |options: &mut ostrel_gateway_proto::ostrel::OpOptions| {
        windowed(options);
        if let Some(stream) = options.stream.as_mut() {
            stream.idle_timeout = idle_timeout.map(str::to_owned);
        }
    };
    let mut options = on_a_manual_clock(placement.nodes());
    options.timing.stop_grace = stop_grace;
    options.extra.interference = true;
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract: Contract = streaming_billing()?
        .with_op_options("Invoices", "Watch", windowed)?
        .with_op_options("Invoices", "Upload", windowed)?
        .with_op_options("Invoices", "Chat", windowed)?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let responder_node = placement.responder_node();
    let responder: RawClient = cluster.raw_client(responder_node).await?;
    let mut session = serving(&responder, &contract, op).await?;
    let caller: RawClient = cluster.raw_client(0).await?;
    let mut call = caller.invoke_listing(CALLER_WITH_STREAMS);
    let mut header = call_header(op, item("one"));
    header.initial_credits = initial.0;
    header.initial_credit_bytes = initial.1;
    adjust(&mut header);
    call.send(header_frame(header)).await?;
    let call_id = accepted_call_id(&mut call).await?;
    let invocation = invocation_of(&mut session).await?;
    let attempt = invocation
        .r#ref
        .clone()
        .ok_or("the invocation names no attempt")?;
    Ok(Stream {
        cluster,
        call,
        session,
        call_id,
        attempt,
        invocation,
        caller_node: 0,
        responder_node,
    })
}

impl Stream {
    /// Waits until the node of the caller and the node of the Responder each hold a live watch of the call for
    /// their reader, so that an entry written next is announced to both.
    pub(crate) async fn until_both_watch(&self) -> Test {
        self.cluster
            .until_exactly_instances_live(
                self.caller_node,
                &instance_label(CALL_WATCH_LABEL, &self.call_id),
                1,
            )
            .await?;
        self.cluster
            .until_exactly_instances_live(
                self.responder_node,
                &instance_label(CALL_WATCH_LABEL, &format!("{}/responder", self.call_id)),
                1,
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn caller_sends(&self, frame: invoke_client_frame::Frame) -> Test {
        self.call
            .send(InvokeClientFrame { frame: Some(frame) })
            .await?;
        Ok(())
    }

    pub(crate) async fn caller_item(&self, seq: u64, name: &str) -> Test {
        self.caller_sends(invoke_client_frame::Frame::Item(Item {
            seq,
            payload: item(name),
        }))
        .await
    }

    pub(crate) async fn responder_sends(&self, frame: session_client_frame::Frame) -> Test {
        self.session
            .send(SessionClientFrame { frame: Some(frame) })
            .await?;
        Ok(())
    }

    pub(crate) async fn responder_item(&self, seq: u64, name: &str) -> Test {
        self.responder_sends(session_client_frame::Frame::Item(SessionItem {
            r#ref: Some(self.attempt.clone()),
            seq,
            payload: item(name),
        }))
        .await
    }

    /// The next frame the caller is sent, but a keepalive.
    pub(crate) async fn caller_reads(
        &mut self,
    ) -> Result<invoke_server_frame::Frame, Box<dyn std::error::Error>> {
        loop {
            match self.call.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                Some(other) => return Ok(other),
                None => return Err("the stream of the caller ended".into()),
            }
        }
    }

    pub(crate) async fn caller_reads_an_item(
        &mut self,
    ) -> Result<(u64, Vec<u8>), Box<dyn std::error::Error>> {
        let read = self.caller_reads().await?;
        if let invoke_server_frame::Frame::Item(item) = read {
            Ok((item.seq, item.payload))
        } else {
            Err(format!("the caller was sent {read:?}, not an item").into())
        }
    }

    pub(crate) async fn responder_reads_an_item(
        &mut self,
    ) -> Result<(u64, Vec<u8>), Box<dyn std::error::Error>> {
        let read = next_frame(&mut self.session).await?;
        if let session_server_frame::Frame::Item(item) = read {
            Ok((item.seq, item.payload))
        } else {
            Err(format!("the Responder was sent {read:?}, not an item").into())
        }
    }

    /// The Responder's result, after which the call ends and the caller is sent its `Final`.
    async fn responder_completes(&self, number: &str) -> Test {
        self.session
            .send(result_frame(&self.attempt, number))
            .await?;
        Ok(())
    }

    /// The `Final` frame of the call and what its response says.
    async fn caller_reads_the_final(
        &mut self,
    ) -> Result<(OutcomeCode, Vec<u8>), Box<dyn std::error::Error>> {
        let read = self.caller_reads().await?;
        let invoke_server_frame::Frame::Final(done) = read else {
            return Err(format!("the caller was sent {read:?}, not the final frame").into());
        };
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        Ok((triple(outcome).0, done.payload))
    }
}

fn invoice(number: &str) -> Vec<u8> {
    Invoice {
        number: number.to_owned(),
    }
    .encode_to_vec()
}

async fn a_stream_request_moves_items_credits_and_the_half_close(placement: Placement) -> Test {
    let mut stream = open_stream(UPLOAD, placement, (0, 0)).await?;
    assert_eq!(stream.invocation.payload, Some(item("one")));
    stream.until_both_watch().await?;

    stream.caller_item(2, "two").await?;
    stream.caller_item(3, "three").await?;
    stream
        .caller_sends(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 4 }))
        .await?;
    let first = stream.responder_reads_an_item().await?;
    let second = stream.responder_reads_an_item().await?;
    let closed = next_frame(&mut stream.session).await?;
    stream
        .responder_sends(session_client_frame::Frame::StreamCredits(SessionCredits {
            r#ref: Some(stream.attempt.clone()),
            items: 3,
            bytes: 300,
        }))
        .await?;
    let credits = stream.caller_reads().await?;
    stream.responder_completes("INV-1").await?;
    let done = stream.caller_reads_the_final().await?;

    assert_eq!(
        (first, second),
        ((2, item("two")), (3, item("three"))),
        "the items of the caller reach the Responder in order, after the item its header carried"
    );
    assert_eq!(
        closed,
        session_server_frame::Frame::HalfClose(SessionHalfClose {
            r#ref: Some(stream.attempt.clone()),
            seq: 4
        })
    );
    assert_eq!(
        credits,
        invoke_server_frame::Frame::Credits(Credits {
            items: 3,
            bytes: 300
        }),
        "the caller is told what the Responder added to the window it began with"
    );
    assert_eq!(done, (OutcomeCode::Ok, invoice("INV-1")));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_request_moves_items_credits_and_the_half_close_on_one_node() -> Test {
    Box::pin(a_stream_request_moves_items_credits_and_the_half_close(
        Placement::OneNode,
    ))
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_request_moves_items_credits_and_the_half_close_across_two_nodes() -> Test {
    Box::pin(a_stream_request_moves_items_credits_and_the_half_close(
        Placement::TwoNodes,
    ))
    .await
}

async fn a_request_stream_moves_items_both_ways_and_credits_as_granted(
    placement: Placement,
) -> Test {
    let mut stream = open_stream(WATCH, placement, (2, 100)).await?;
    assert_eq!(
        (
            stream.invocation.initial_credits,
            stream.invocation.initial_credit_bytes
        ),
        (2, 100)
    );
    stream.until_both_watch().await?;

    stream.responder_item(1, "first").await?;
    stream.responder_item(2, "second").await?;
    let first = stream.caller_reads_an_item().await?;
    let second = stream.caller_reads_an_item().await?;
    stream
        .caller_sends(invoke_client_frame::Frame::Credits(Credits {
            items: 2,
            bytes: 100,
        }))
        .await?;
    let credits = next_frame(&mut stream.session).await?;
    stream.responder_item(3, "third").await?;
    stream.responder_item(4, "fourth").await?;
    stream
        .responder_sends(session_client_frame::Frame::HalfClose(SessionHalfClose {
            r#ref: Some(stream.attempt.clone()),
            seq: 5,
        }))
        .await?;
    let third = stream.caller_reads_an_item().await?;
    let fourth = stream.caller_reads_an_item().await?;
    stream.responder_completes("INV-2").await?;
    let done = stream.caller_reads_the_final().await?;

    assert_eq!(
        (first, second, third, fourth),
        (
            (1, item("first")),
            (2, item("second")),
            (3, item("third")),
            (4, item("fourth"))
        ),
        "the items of the Responder reach the caller in order, the last two only after it granted credit"
    );
    assert_eq!(
        credits,
        session_server_frame::Frame::StreamCredits(SessionCredits {
            r#ref: Some(stream.attempt.clone()),
            items: 2,
            bytes: 100
        }),
        "the Responder is told what the caller added to the grant its invocation carried"
    );
    assert_eq!(done, (OutcomeCode::Ok, invoice("INV-2")));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_stream_moves_items_both_ways_and_credits_as_granted_on_one_node() -> Test {
    Box::pin(a_request_stream_moves_items_both_ways_and_credits_as_granted(Placement::OneNode))
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_stream_moves_items_both_ways_and_credits_as_granted_across_two_nodes() -> Test {
    Box::pin(a_request_stream_moves_items_both_ways_and_credits_as_granted(Placement::TwoNodes))
        .await
}

async fn a_channel_moves_items_in_both_directions_and_closes_each_independently(
    placement: Placement,
) -> Test {
    let mut stream = open_stream(CHAT, placement, (0, 0)).await?;
    assert_eq!(
        (
            stream.invocation.initial_credits,
            stream.invocation.initial_credit_bytes
        ),
        (WINDOW_ITEMS, WINDOW_BYTES)
    );
    stream.until_both_watch().await?;

    stream.caller_item(2, "from the caller").await?;
    stream.responder_item(1, "from the responder").await?;
    let to_the_responder = stream.responder_reads_an_item().await?;
    let to_the_caller = stream.caller_reads_an_item().await?;
    stream
        .caller_sends(invoke_client_frame::Frame::HalfClose(HalfClose { seq: 3 }))
        .await?;
    let caller_closed = next_frame(&mut stream.session).await?;
    stream.responder_item(2, "after the caller closed").await?;
    let after_the_close = stream.caller_reads_an_item().await?;
    stream
        .responder_sends(session_client_frame::Frame::HalfClose(SessionHalfClose {
            r#ref: Some(stream.attempt.clone()),
            seq: 3,
        }))
        .await?;
    stream.responder_completes("INV-3").await?;
    let done = stream.caller_reads_the_final().await?;

    assert_eq!(to_the_responder, (2, item("from the caller")));
    assert_eq!(to_the_caller, (1, item("from the responder")));
    assert_eq!(
        caller_closed,
        session_server_frame::Frame::HalfClose(SessionHalfClose {
            r#ref: Some(stream.attempt.clone()),
            seq: 3
        })
    );
    assert_eq!(
        after_the_close,
        (2, item("after the caller closed")),
        "the direction of the Responder is open after the caller closed its own"
    );
    assert_eq!(done, (OutcomeCode::Ok, invoice("INV-3")));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_moves_items_in_both_directions_and_closes_each_independently_on_one_node() -> Test
{
    Box::pin(
        a_channel_moves_items_in_both_directions_and_closes_each_independently(Placement::OneNode),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_moves_items_in_both_directions_and_closes_each_independently_across_two_nodes()
-> Test {
    Box::pin(
        a_channel_moves_items_in_both_directions_and_closes_each_independently(Placement::TwoNodes),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_a_responder_sends_beyond_the_credit_of_the_caller_ends_its_session() -> Test {
    let mut stream = open_stream(WATCH, Placement::TwoNodes, (2, 100)).await?;
    stream.until_both_watch().await?;

    stream.responder_item(1, "first").await?;
    stream.responder_item(2, "second").await?;
    let first = stream.caller_reads_an_item().await?;
    let second = stream.caller_reads_an_item().await?;
    stream.responder_item(3, "beyond the credit").await?;
    let refused = loop {
        match stream.session.next(GRACE).await {
            Err(RawError::Status(status)) => break (status.code(), status.message().to_owned()),
            Err(other) => return Err(other.into()),
            Ok(Some(_other_frame)) => {}
            Ok(None) => return Err("the session ended without a status".into()),
        }
    };

    assert_eq!((first, second), ((1, item("first")), (2, item("second"))));
    assert_eq!(
        refused,
        (
            tonic::Code::ResourceExhausted,
            "an item was sent beyond the credit granted".to_owned()
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_of_a_caller_reaches_its_responder_by_the_poll_when_the_notification_is_dropped()
-> Test {
    let mut stream = open_stream(CHAT, Placement::TwoNodes, (0, 0)).await?;
    stream.until_both_watch().await?;
    let interventions = Interventions::in_dir(stream.cluster.dir().to_path_buf());
    let launch = stream
        .cluster
        .nodes
        .get(stream.responder_node)
        .ok_or("the node of the Responder is no node")?
        .launch_token()
        .to_owned();
    interventions.drop_notifications(&launch, "StreamActivity")?;
    stream
        .cluster
        .until_exactly_instances_asleep(
            stream.responder_node,
            &instance_label(STREAM_POLL_LABEL, &format!("{}/responder", stream.call_id)),
            1,
        )
        .await?;

    stream.caller_item(2, "polled").await?;
    interventions
        .until_acknowledged(&launch, "dropped StreamActivity")
        .await?;
    stream.cluster.advance_clock(STREAM_POLL).await?;
    let polled = stream.responder_reads_an_item().await?;

    assert_eq!(polled, (2, item("polled")));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_of_a_responder_reaches_its_caller_by_the_poll_when_the_notification_is_dropped()
-> Test {
    let mut stream = open_stream(CHAT, Placement::TwoNodes, (0, 0)).await?;
    stream.until_both_watch().await?;
    let interventions = Interventions::in_dir(stream.cluster.dir().to_path_buf());
    let launch = stream
        .cluster
        .nodes
        .get(stream.caller_node)
        .ok_or("the node of the caller is no node")?
        .launch_token()
        .to_owned();
    interventions.drop_notifications(&launch, "StreamActivity")?;
    stream
        .cluster
        .until_exactly_instances_asleep(
            stream.caller_node,
            &instance_label(STREAM_POLL_LABEL, &stream.call_id),
            1,
        )
        .await?;

    stream.responder_item(1, "polled").await?;
    interventions
        .until_acknowledged(&launch, "dropped StreamActivity")
        .await?;
    stream.cluster.advance_clock(STREAM_POLL).await?;
    let polled = stream.caller_reads_an_item().await?;

    assert_eq!(polled, (1, item("polled")));
    Ok(())
}

/// A Backend that lost an entry of a channel (here the second item of `down`, removed from Redis while the node of
/// the caller was told of nothing and so had read none of them) is not read past: the entries before the gap are
/// told, the caller's stream ends with a status and no final frame, and the call ends `STREAM_INTERRUPTED` with the
/// detail code `SEQ_GAP` in its record, instead of waiting for its idle timeout.
#[tokio::test(flavor = "multi_thread")]
async fn a_gap_in_the_channel_a_caller_reads_ends_the_call_interrupted_seq_gap_after_the_items_before_it()
-> Test {
    let mut stream = open_stream(CHAT, Placement::TwoNodes, (0, 0)).await?;
    stream.until_both_watch().await?;
    let interventions = Interventions::in_dir(stream.cluster.dir().to_path_buf());
    let launch = stream
        .cluster
        .nodes
        .get(stream.caller_node)
        .ok_or("the node of the caller is no node")?
        .launch_token()
        .to_owned();
    interventions.drop_notifications(&launch, "StreamActivity")?;
    stream
        .cluster
        .until_exactly_instances_asleep(
            stream.caller_node,
            &instance_label(STREAM_POLL_LABEL, &stream.call_id),
            1,
        )
        .await?;
    stream.responder_item(1, "first").await?;
    stream.responder_item(2, "lost").await?;
    stream.responder_item(3, "after").await?;
    interventions
        .until_acknowledged(&launch, "dropped StreamActivity")
        .await?;
    let id = stream.call_id.to_string();
    ostrel_e2e::wait::until("the three items in the Backend", GRACE, || async {
        (stream
            .cluster
            .redis
            .stream_entries(&id, "down")
            .await
            .ok()?
            == 3)
            .then_some(())
    })
    .await?;
    assert!(
        stream
            .cluster
            .redis
            .drop_stream_entry(&id, "down", 1)
            .await?,
        "the second entry of the channel was there to lose"
    );

    stream.cluster.advance_clock(STREAM_POLL).await?;

    assert_eq!(
        stream.caller_reads_an_item().await?,
        (1, item("first")),
        "what comes before the gap is told"
    );
    let stopped = loop {
        let frame = next_frame(&mut stream.session).await?;
        if let session_server_frame::Frame::Cancel(cancel) = frame {
            break cancel;
        }
    };
    assert_eq!(stopped.r#ref, Some(stream.attempt.clone()));
    stream
        .responder_sends(session_client_frame::Frame::Result(
            ostrel_gateway_proto::ostrel::gateway::v1::Result {
                r#ref: Some(stream.attempt.clone()),
                result: Some(
                    ostrel_gateway_proto::ostrel::gateway::v1::result::Result::Cancelled(
                        ostrel_gateway_proto::ostrel::gateway::v1::CancelAck {},
                    ),
                ),
            },
        ))
        .await?;
    let ended = stream.caller_reads().await;
    let Err(not_forwarded) = ended else {
        return Err(format!(
            "the caller was sent {ended:?} after a gap, not the end of its stream"
        )
        .into());
    };
    assert!(
        not_forwarded
            .to_string()
            .contains("not every item the Responder sent could be forwarded"),
        "the stream of a caller whose channel holds a gap ends with a status and no final frame: {not_forwarded}"
    );
    let record = stream
        .cluster
        .raw_client(0)
        .await?
        .get_call(ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest {
            call_id: stream.call_id.to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        })
        .await?;
    let outcome = record.outcome.ok_or("the ended call has no outcome")?;
    assert_eq!(
        (outcome.code(), outcome.detail_code.as_str()),
        (OutcomeCode::StreamInterrupted, "SEQ_GAP"),
        "the call was ended for the gap and its record says so"
    );
    Ok(())
}

/// A Responder whose node reads nothing of `up` is the slowest consumer there is: the items its caller sent stay
/// in the Backend, and the Backend takes no more than the window the Responder granted.
#[tokio::test(flavor = "multi_thread")]
async fn a_consumer_that_reads_nothing_bounds_what_the_backend_holds_to_the_window() -> Test {
    let mut options = on_a_manual_clock(2);
    options.extra.interference = true;
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract: Contract =
        streaming_billing()?.with_op_options("Invoices", "Upload", windowed)?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let responder: RawClient = cluster.raw_client(1).await?;
    let _session = serving(&responder, &contract, UPLOAD).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster
        .nodes
        .get(1)
        .ok_or("the node of the Responder is no node")?
        .launch_token()
        .to_owned();
    interventions.hold(&launch, "read")?;
    let caller: RawClient = cluster.raw_client(0).await?;
    let mut call = caller.invoke_listing(CALLER_WITH_STREAMS);
    call.send(header_frame(call_header(UPLOAD, item("one"))))
        .await?;
    let call_id = accepted_call_id(&mut call).await?;

    for seq in 2..=u64::from(WINDOW_ITEMS) {
        call.send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq,
                payload: item("within the window"),
            })),
        })
        .await?;
    }
    call.send(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Item(Item {
            seq: u64::from(WINDOW_ITEMS) + 1,
            payload: item("beyond the window"),
        })),
    })
    .await?;
    let refused = loop {
        match call.next(GRACE).await {
            Err(RawError::Status(status)) => break (status.code(), status.message().to_owned()),
            Err(other) => return Err(other.into()),
            Ok(Some(_other_frame)) => {}
            Ok(None) => return Err("the call ended without a status".into()),
        }
    };

    let id = call_id.to_string();
    assert_eq!(
        refused,
        (
            tonic::Code::ResourceExhausted,
            "an item was sent beyond the credit granted".to_owned()
        )
    );
    assert_eq!(
        cluster.redis.stream_entries(&id, "up").await?,
        u64::from(WINDOW_ITEMS),
        "the channel holds the window and not the item beyond it"
    );
    assert_eq!(
        cluster.redis.call_field(&id, "s:up:last").await?,
        WINDOW_ITEMS.to_string(),
        "the last item the Backend took is the last of the window"
    );
    Ok(())
}
