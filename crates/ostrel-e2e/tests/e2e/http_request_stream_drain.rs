//! A node that drains ends the request-stream of an HTTP caller the way it ends one of a gRPC caller: after
//! `node.stream_drain_grace` the call ends `STREAM_INTERRUPTED`, which the SSE body tells with a `final` event
//! and not with `reconnect`, since a stream cannot be resumed.

use std::time::Duration;

use ostrel_core::armed_waits::{CALL_WATCH_LABEL, STREAM_DRAIN_GRACE_LABEL, instance_label};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CancelAck, Result as WireResult, result as wire_result, session_client_frame,
    session_server_frame,
};

use crate::http_support::{JSON, Request, Web, client_token, http_listener, web_url};
use crate::session::{frame, next_frame};
use crate::stream_capability::{WATCH, streaming_billing};
use crate::stream_invocation::{invocation_of, serving};
use crate::support::{
    BILLING_PACKAGE, Test, cluster_with, on_a_manual_clock, with_tokens_out_of_reach_of_the_clock,
};

/// How long the nodes of the scenario give the streams of a draining node (`node.stream_drain_grace`).
const STREAM_DRAIN_GRACE: Duration = Duration::from_secs(1);

/// The mutation that fails it: the node's streams are not ended at the grace, so the body never gets its final
/// and the drain runs to its timeout, where the connection is cut.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_ends_the_request_stream_of_an_http_caller_with_an_interrupted_final_after_the_grace()
-> Test {
    let mut options = on_a_manual_clock(1);
    options.extra.more_listeners = vec![http_listener(&Web::of_clients())];
    let mut cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract = streaming_billing()?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let responder = cluster.raw_client(0).await?;
    let mut session = serving(&responder, &contract, WATCH).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let stream = Request::post(&format!("{url}/v1/ops/{WATCH}"))
        .bearer(&token)
        .header("accept", "text/event-stream")
        .body(JSON, br#"{"orderId":"one"}"#.to_vec())
        .send_whatever_the_body_comes_to();
    let drain_once_held = async {
        let invocation = invocation_of(&mut session).await?;
        let attempt = invocation.r#ref.ok_or("the invocation names no attempt")?;
        let call_id = attempt.call_id.clone();
        cluster
            .until_exactly_instances_live(0, &instance_label(CALL_WATCH_LABEL, &call_id), 1)
            .await?;
        cluster.node(0).terminate()?;
        cluster.until_asleep(0, STREAM_DRAIN_GRACE_LABEL).await?;
        cluster.advance_clock(STREAM_DRAIN_GRACE).await?;
        loop {
            let frame = next_frame(&mut session).await?;
            if let session_server_frame::Frame::Cancel(cancel) = frame {
                assert_eq!(cancel.reason, "STREAM_INTERRUPTED");
                break;
            }
        }
        session
            .send(frame(session_client_frame::Frame::Result(WireResult {
                r#ref: Some(attempt),
                result: Some(wire_result::Result::Cancelled(CancelAck {})),
            })))
            .await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };

    let (answer, ()) = bounded("the stream of a draining node", GRACE * 3, async {
        tokio::try_join!(stream, drain_once_held)
    })
    .await??;

    let body = String::from_utf8(answer.body.clone())?;
    assert_eq!(answer.status, 200, "{answer:?} {body}");
    assert_eq!(answer.header("content-type"), Some("text/event-stream"));
    assert_eq!(answer.cut, None, "{body}");
    assert!(body.starts_with("event: accepted\n"), "{body}");
    let call_id = answer.call_id()?;
    let interrupted = format!(
        "event: final\ndata: {{\"outcome\":{{\"attempts\":1,\"callId\":\"{call_id}\",\"code\":\"STREAM_INTERRUPTED\",\"detailCode\":\"\",\"executed\":\"UNKNOWN\"}}}}\n\n"
    );
    assert!(
        body.ends_with(&interrupted),
        "the stream ends with the final that says it was interrupted: {body}"
    );
    assert!(
        !body.contains("reconnect"),
        "a stream cannot be resumed: {body}"
    );
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster
        .nodes
        .get_mut(0)
        .ok_or("the draining node is no node")?
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(
        exit.code(),
        Some(0),
        "the node finished its drain with the clock short of its timeout"
    );
    Ok(())
}
