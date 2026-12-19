use bytes::Bytes;
use ostrel_backend::types::{StreamDirection, StreamItem, StreamRef};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;
use crate::test_backend::FailingMethod;
use crate::test_support::{CallFixture, CallSettings};

fn channel(call_id: CallId, direction: StreamDirection) -> StreamRef {
    StreamRef { call_id, direction }
}

#[tokio::test]
async fn a_channel_call_shows_both_channels_untouched() {
    let fixture =
        CallFixture::admitted_stream_of(ExchangePattern::Channel, CallSettings::default()).await;

    let view = stream_view(&fixture.backend, fixture.call_id, ExchangePattern::Channel)
        .await
        .unwrap();

    let untouched = ChannelView {
        last_seq: 0,
        bytes_sent: 0,
        granted_seq: 0,
        granted_bytes: 0,
        half_closed: false,
    };
    assert_eq!(
        view,
        Some(StreamView {
            up: Some(untouched),
            down: Some(untouched)
        })
    );
}

#[tokio::test]
async fn a_request_stream_call_has_only_its_down_channel() {
    let fixture =
        CallFixture::admitted_stream_of(ExchangePattern::RequestStream, CallSettings::default())
            .await;

    let view = stream_view(
        &fixture.backend,
        fixture.call_id,
        ExchangePattern::RequestStream,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(view.up, None);
    assert!(view.down.is_some());
}

#[tokio::test]
async fn a_stream_request_call_has_only_its_up_channel() {
    let fixture =
        CallFixture::admitted_stream_of(ExchangePattern::StreamRequest, CallSettings::default())
            .await;

    let view = stream_view(
        &fixture.backend,
        fixture.call_id,
        ExchangePattern::StreamRequest,
    )
    .await
    .unwrap()
    .unwrap();

    assert!(view.up.is_some());
    assert_eq!(view.down, None);
}

#[tokio::test]
async fn a_call_that_is_not_a_stream_has_no_stream_view_and_the_backend_is_not_asked() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;

    for pattern in [
        ExchangePattern::RequestResponse,
        ExchangePattern::Unspecified,
    ] {
        let view = stream_view(&fixture.backend, fixture.call_id, pattern)
            .await
            .unwrap();
        assert_eq!(view, None, "{pattern:?}");
    }
    assert_eq!(fixture.backend.take_calls().len(), 0);
}

#[tokio::test]
async fn what_a_channel_has_taken_is_its_last_sequence_bytes_grant_and_close_and_never_an_item() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    let up = channel(fixture.call_id, StreamDirection::Up);
    fixture.backend.grant(&up, 4, 64).await.unwrap();
    for seq in [1, 2] {
        fixture
            .backend
            .append(
                &up,
                StreamItem::Item {
                    seq,
                    payload: Bytes::from_static(b"secret-item"),
                    charged: 11,
                },
            )
            .await
            .unwrap();
    }
    fixture
        .backend
        .append(&up, StreamItem::End { seq: 3 })
        .await
        .unwrap();

    let view = stream_view(&fixture.backend, fixture.call_id, ExchangePattern::Channel)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        view.up,
        Some(ChannelView {
            last_seq: 3,
            bytes_sent: 22,
            granted_seq: 4,
            granted_bytes: 64,
            half_closed: true,
        })
    );
    assert_eq!(
        view.down,
        Some(ChannelView {
            last_seq: 0,
            bytes_sent: 0,
            granted_seq: 0,
            granted_bytes: 0,
            half_closed: false,
        })
    );
    assert!(
        !format!("{view:?}").contains("secret-item"),
        "an item never leaves the Backend into a view"
    );
}

#[tokio::test]
async fn a_backend_that_cannot_read_a_channel_fails_the_read() {
    let fixture =
        CallFixture::admitted_stream_of(ExchangePattern::Channel, CallSettings::default()).await;
    fixture.backend.fail(FailingMethod::StreamState, 1);

    assert!(
        stream_view(&fixture.backend, fixture.call_id, ExchangePattern::Channel)
            .await
            .is_err()
    );
}
