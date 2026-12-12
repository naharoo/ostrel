use bytes::Bytes;
use ostrel_backend::types::{
    AppendResult, CallSelector, CancelRequest, ExpiryKind, ExpirySubject, StreamDirection,
    StreamItem, StreamRef, StreamState,
};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;

use super::*;
use crate::state::test_support::{create, due, new_call, ts};

fn item(seq: u64, text: &'static str) -> StreamItem {
    StreamItem::Item {
        seq,
        payload: Bytes::from_static(text.as_bytes()),
    }
}

fn channel_with(granted_seq: u64, granted_bytes: u64) -> StreamChannel {
    StreamChannel {
        granted_seq,
        granted_bytes,
        ..StreamChannel::default()
    }
}

fn admitted(state: &mut State, pattern: ExchangePattern) -> CallId {
    let mut call = new_call(&create(), ts(500));
    call.record.exchange_pattern = pattern.into();
    call.record.policy.as_mut().unwrap().stream = Some(policy_snapshot::Stream {
        window_items: 4,
        window_bytes: 64,
        max_item_bytes: 16,
        max_items: None,
        idle_timeout_ms: 1,
        validate_items: true,
    });
    state.admit(call.clone(), ts(0)).unwrap();
    call.call_id
}

fn stream(call_id: CallId, direction: StreamDirection) -> StreamRef {
    StreamRef { call_id, direction }
}

#[test]
fn an_entry_is_taken_when_it_is_the_next_seq_and_the_grant_covers_it() {
    let mut channel = channel_with(2, 5);
    assert_eq!(channel.verdict(&item(1, "abc")), Verdict::Take);
    channel.take(item(1, "abc"));

    assert_eq!(channel.verdict(&item(2, "de")), Verdict::Take);
    assert_eq!(
        channel.verdict(&item(2, "def")),
        Verdict::Refuse(AppendResult::NoCredit),
        "one byte over the grant"
    );
    channel.take(item(2, "de"));
    assert_eq!(
        channel.verdict(&item(3, "")),
        Verdict::Refuse(AppendResult::NoCredit),
        "one seq over the grant"
    );
    assert_eq!(
        channel.verdict(&StreamItem::End { seq: 3 }),
        Verdict::Take,
        "an end marker needs no credit"
    );
}

#[test]
fn a_seq_that_is_not_the_next_is_a_conflict_unless_it_repeats_the_last_entry() {
    let mut channel = channel_with(9, 99);
    channel.take(item(1, "a"));
    channel.take(item(2, "b"));

    assert_eq!(
        channel.verdict(&item(2, "b")),
        Verdict::Refuse(AppendResult::Duplicate),
        "the last entry sent again"
    );
    for (what, entry) in [
        ("another payload of the last seq", item(2, "c")),
        ("an older entry", item(1, "a")),
        ("a gap", item(4, "d")),
        ("seq zero", item(0, "")),
        (
            "an end marker on the seq of an item",
            StreamItem::End { seq: 2 },
        ),
        (
            "an end marker past the next seq",
            StreamItem::End { seq: 4 },
        ),
    ] {
        assert_eq!(
            channel.verdict(&entry),
            Verdict::Refuse(AppendResult::SeqConflict),
            "{what}"
        );
    }
}

#[test]
fn a_seq_past_the_largest_number_is_a_conflict_not_an_overflow() {
    let mut channel = channel_with(u64::MAX, u64::MAX);
    channel.last_seq = u64::MAX;

    assert_eq!(
        channel.verdict(&item(0, "a")),
        Verdict::Refuse(AppendResult::SeqConflict)
    );
}

#[test]
fn a_closed_channel_refuses_all_but_the_end_marker_it_holds() {
    let mut channel = channel_with(9, 99);
    channel.take(item(1, "a"));
    channel.take(StreamItem::End { seq: 2 });

    assert_eq!(
        channel.verdict(&StreamItem::End { seq: 2 }),
        Verdict::Refuse(AppendResult::Duplicate)
    );
    for entry in [
        item(3, "b"),
        StreamItem::End { seq: 3 },
        item(1, "a"),
        StreamItem::End { seq: 1 },
    ] {
        assert_eq!(
            channel.verdict(&entry),
            Verdict::Refuse(AppendResult::Closed),
            "{entry:?}"
        );
    }
    assert!(channel.state(false).closed);
}

#[test]
fn bytes_that_overflow_the_count_are_no_credit() {
    let mut channel = channel_with(9, u64::MAX);
    channel.cum_bytes = u64::MAX;

    assert_eq!(
        channel.verdict(&item(1, "a")),
        Verdict::Refuse(AppendResult::NoCredit)
    );
}

#[test]
fn a_call_that_is_unknown_or_has_no_such_channel_is_refused_naming_why() {
    let mut state = State::default();
    let unknown = CallId::generate();
    let request_stream = admitted(&mut state, ExchangePattern::RequestStream);
    let stream_request = admitted(&mut state, ExchangePattern::StreamRequest);
    let plain = new_call(&create(), ts(500));
    state.admit(plain.clone(), ts(0)).unwrap();

    let errors = [
        state.stream_state(&stream(unknown, StreamDirection::Up), ts(1)),
        state.stream_state(&stream(plain.call_id, StreamDirection::Up), ts(1)),
        state.stream_state(&stream(request_stream, StreamDirection::Up), ts(1)),
        state.stream_state(&stream(stream_request, StreamDirection::Down), ts(1)),
    ]
    .map(Result::unwrap_err);

    assert_eq!(
        errors,
        [
            StreamsError::UnknownCall { call_id: unknown },
            StreamsError::NotStreaming {
                call_id: plain.call_id
            },
            StreamsError::NoSuchChannel {
                call_id: request_stream,
                direction: StreamDirection::Up
            },
            StreamsError::NoSuchChannel {
                call_id: stream_request,
                direction: StreamDirection::Down
            },
        ]
    );
}

#[test]
fn a_read_of_seq_zero_or_of_no_items_is_refused() {
    let mut state = State::default();
    let call_id = admitted(&mut state, ExchangePattern::Channel);
    let up = stream(call_id, StreamDirection::Up);

    assert_eq!(
        state.read_stream(&up, 0, 1, ts(1)),
        Err(StreamsError::ReadFromZero)
    );
    assert_eq!(
        state.read_stream(&up, 1, 0, ts(1)),
        Err(StreamsError::ReadOfNothing)
    );
}

#[test]
fn an_append_moves_the_idle_entry_to_now_and_the_idle_timeout_and_a_refusal_does_not() {
    let mut state = State::default();
    let call_id = admitted(&mut state, ExchangePattern::Channel);
    let up = stream(call_id, StreamDirection::Up);
    state.grant_stream(&up, 2, 9, ts(10)).unwrap();

    assert_eq!(
        state.append_stream(&up, item(2, "gap"), ts(20)),
        Ok(AppendResult::SeqConflict)
    );
    assert_eq!(due(&mut state, ExpiryKind::StreamIdle, ts(2_000)), vec![]);
    assert_eq!(
        state.append_stream(&up, item(1, "a"), ts(30)),
        Ok(AppendResult::Ok)
    );

    assert_eq!(due(&mut state, ExpiryKind::StreamIdle, ts(1_029)), vec![]);
    assert_eq!(
        due(&mut state, ExpiryKind::StreamIdle, ts(1_030)),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn a_call_that_ended_refuses_an_append_and_ignores_a_grant() {
    let mut state = State::default();
    let call_id = admitted(&mut state, ExchangePattern::Channel);
    let up = stream(call_id, StreamDirection::Up);
    state.grant_stream(&up, 2, 9, ts(10)).unwrap();
    state.append_stream(&up, item(1, "a"), ts(20)).unwrap();
    state
        .cancel(
            &CallSelector::CallId(call_id),
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
            ts(30),
        )
        .unwrap();

    assert_eq!(
        state.append_stream(&up, item(2, "b"), ts(40)),
        Ok(AppendResult::Closed)
    );
    state.grant_stream(&up, 9, 99, ts(40)).unwrap();
    assert_eq!(
        state.stream_state(&up, ts(40)).unwrap(),
        StreamState {
            granted_seq: 2,
            granted_bytes: 9,
            last_seq: 1,
            cum_bytes: 1,
            closed: false,
            call_terminal: true,
        }
    );
    assert_eq!(due(&mut state, ExpiryKind::StreamIdle, ts(5_000)), vec![]);
}

#[test]
fn a_sweep_deletes_a_channel_a_retention_after_its_call_completed_and_not_before() {
    let mut state = State::default();
    let call_id = admitted(&mut state, ExchangePattern::Channel);
    let up = stream(call_id, StreamDirection::Up);
    state.grant_stream(&up, 1, 9, ts(10)).unwrap();
    state
        .cancel(
            &CallSelector::CallId(call_id),
            CancelRequest {
                reason: "stop".to_owned(),
                by: "client-a".to_owned(),
            },
            ts(30),
        )
        .unwrap();
    let batch = NonZeroU32::MIN;

    assert_eq!(state.sweep_streams(ts(59_999_999 + 30), batch), 0);
    assert_eq!(state.sweep_streams(ts(60_000_000 + 30), batch), 1);
    assert_eq!(state.sweep_streams(ts(60_000_000 + 30), batch), 0);
}
