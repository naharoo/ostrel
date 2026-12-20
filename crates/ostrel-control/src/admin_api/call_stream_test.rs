//! The `stream` member of a streaming call's detail: the state of its channels, and never an item.

use axum::Router;
use axum::http::StatusCode;
use ostrel_core::call_listing::CallRecord;
use ostrel_core::stream_view::{ChannelView, StreamView};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use serde_json::json;

use super::*;
use crate::admin_api::call_detail_test;
use crate::admin_api::test_support::{
    Queries, app_over, get_json, scripted_read, unreachable_reads, viewer_token,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn record(pattern: ExchangePattern) -> CallRecord {
    let mut record = call_detail_test::record();
    record.init.exchange_pattern = pattern.into();
    record
}

fn streaming(
    pattern: ExchangePattern,
    view: Option<StreamView>,
) -> (Router, Queries<(CallId, ExchangePattern)>) {
    let (call, _calls) = scripted_read(move || Ok(Some(record(pattern))));
    let (streams, queries) = scripted_read(move || Ok(view));
    (
        app_over(AdminReads {
            call,
            streams,
            ..unreachable_reads()
        }),
        queries,
    )
}

fn channel(last_seq: u64) -> ChannelView {
    ChannelView {
        last_seq,
        bytes_sent: last_seq * 10,
        granted_seq: 8,
        granted_bytes: 4096,
        half_closed: last_seq == 3,
    }
}

#[tokio::test]
async fn a_channel_call_shows_both_channels_with_their_sequence_bytes_grant_and_close() {
    let (app, queries) = streaming(
        ExchangePattern::Channel,
        Some(StreamView {
            up: Some(channel(3)),
            down: Some(channel(1)),
        }),
    );

    let (status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["stream"],
        json!({
            "up": {"lastSeq": 3, "bytesSent": 30, "grantedSeq": 8, "grantedBytes": 4096, "halfClosed": true},
            "down": {"lastSeq": 1, "bytesSent": 10, "grantedSeq": 8, "grantedBytes": 4096, "halfClosed": false},
        })
    );
    assert_eq!(
        queries.received(),
        vec![(CALL.parse().unwrap(), ExchangePattern::Channel)]
    );
}

#[tokio::test]
async fn a_one_way_stream_shows_only_its_channel() {
    let (app, _queries) = streaming(
        ExchangePattern::RequestStream,
        Some(StreamView {
            up: None,
            down: Some(channel(2)),
        }),
    );

    let (_status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    assert!(body["stream"].get("up").is_none(), "{body}");
    assert_eq!(body["stream"]["down"]["lastSeq"], 2);
}

#[tokio::test]
async fn the_stream_member_holds_no_item_and_nothing_but_the_numbers_of_its_channels() {
    let (app, _queries) = streaming(
        ExchangePattern::Channel,
        Some(StreamView {
            up: Some(channel(3)),
            down: Some(channel(1)),
        }),
    );

    let (_status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    for channel in ["up", "down"] {
        let members: Vec<&String> = body["stream"][channel]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(
            members,
            [
                "bytesSent",
                "grantedBytes",
                "grantedSeq",
                "halfClosed",
                "lastSeq"
            ],
            "{channel}"
        );
    }
}

#[tokio::test]
async fn a_streaming_call_the_backend_has_no_channel_state_for_has_no_stream_member() {
    let (app, _queries) = streaming(ExchangePattern::Channel, None);

    let (status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert!(body.get("stream").is_none(), "{body}");
}

#[tokio::test]
async fn a_unary_call_has_no_stream_member_and_its_channels_are_not_read() {
    let (call, _calls) = scripted_read(|| Ok(Some(record(ExchangePattern::RequestResponse))));
    let app = app_over(AdminReads {
        call,
        ..unreachable_reads()
    });

    let (status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    assert_eq!(status, StatusCode::OK);
    assert!(body.get("stream").is_none(), "{body}");
}

#[tokio::test]
async fn a_failed_channel_read_is_a_problem_by_what_failed() {
    let (call, _calls) = scripted_read(|| Ok(Some(record(ExchangePattern::Channel))));
    let (streams, _queries) =
        scripted_read::<(CallId, ExchangePattern), Option<StreamView>>(|| {
            Err(ReadError::Unavailable(
                "the channels cannot be read".to_owned(),
            ))
        });
    let app = app_over(AdminReads {
        call,
        streams,
        ..unreachable_reads()
    });

    let (status, body) = get_json(app, &format!("/api/v1/calls/{CALL}"), &viewer_token()).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["detail"], "the channels cannot be read");
}
