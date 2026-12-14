//! A node that drains tells an event stream that follows a call it holds to reconnect, through the drain signal
//! the node hands its HTTP edge.

use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_testkit::forms_contract::Bookings;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, booking_json, client_token, cluster_of_forms,
    web_url,
};
use crate::support::Test;

/// The mutation that fails it: the HTTP edge is handed a drain signal of its own, which no drain starts, so the
/// stream is cut when the node ends and carries no `reconnect`.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_tells_the_event_stream_of_a_call_it_holds_to_reconnect() -> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let stream = Request::post(&format!("{url}/v1/ops/{}", Bookings::HOLD))
        .bearer(&token)
        .header("accept", "text/event-stream")
        .body(JSON, booking_json("b-drain").into_bytes())
        .send();
    let drain_once_held = async {
        responder.invocation().await?;
        cluster.node(0).terminate()?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };

    let (answer, ()) = bounded("the stream of a draining node", GRACE * 3, async {
        tokio::try_join!(stream, drain_once_held)
    })
    .await??;

    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.header("content-type"), Some("text/event-stream"));
    let body = String::from_utf8(answer.body.clone())?;
    let call_id = answer.call_id()?;
    assert!(
        body.starts_with(&format!(
            "event: accepted\ndata: {{\"callId\":\"{call_id}\","
        )),
        "{body}"
    );
    assert!(
        body.ends_with("event: reconnect\ndata: {}\n\n"),
        "the stream ends with a reconnect: {body}"
    );
    Ok(())
}
