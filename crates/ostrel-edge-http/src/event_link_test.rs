use ostrel_core::call_conversation::{BranchSink as _, Open, PartyLink as _};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Progress};

use super::EventLink;
use crate::sse::sse_channel;

#[tokio::test(start_paused = true)]
async fn a_link_whose_body_was_dropped_reports_every_write_as_not_open() {
    let (writer, body) = sse_channel();
    let mut link = EventLink::new(writer, CallId::generate(), None);
    drop(body);

    assert_eq!(link.keepalive().await, Open::No);
    assert_eq!(link.progress(Progress::default()).await, Open::No);
    assert_eq!(link.branch(BranchResult::default()).await, Open::No);
}

#[tokio::test(start_paused = true)]
async fn a_link_with_a_body_reports_a_write_as_open() {
    let (writer, body) = sse_channel();
    let mut link = EventLink::new(writer, CallId::generate(), None);
    let mut body = body.into_data_stream();

    assert_eq!(link.keepalive().await, Open::Yes);
    assert_eq!(
        futures_util::StreamExt::next(&mut body)
            .await
            .expect("a chunk")
            .expect("bytes")
            .as_ref(),
        b": ka\n\n"
    );
}

#[tokio::test(start_paused = true)]
async fn items_that_could_not_all_be_forwarded_end_the_stream_interrupted() {
    let (writer, body) = sse_channel();
    let mut link = EventLink::new(writer, CallId::generate(), None);
    let mut body = body.into_data_stream();

    link.end_items_not_forwarded().await;

    let chunk = futures_util::StreamExt::next(&mut body)
        .await
        .expect("a chunk")
        .expect("bytes");
    let text = String::from_utf8(chunk.to_vec()).expect("text");
    let data = text
        .strip_prefix("event: final\ndata: ")
        .and_then(|rest| rest.strip_suffix("\n\n"))
        .expect("a final event");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(data).expect("JSON"),
        serde_json::json!({"outcome": {
            "code": "STREAM_INTERRUPTED",
            "executed": "UNKNOWN",
            "detail": "not every item the Responder sent could be forwarded",
            "detailCode": "",
            "attempts": 0,
        }})
    );
}
