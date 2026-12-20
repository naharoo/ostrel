use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use super::*;

fn stream(direction: StreamDirection) -> StreamRef {
    StreamRef {
        call_id: CallId::generate(),
        direction,
    }
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn reply(fields: Vec<Value>) -> Value {
    Value::Array(fields)
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

#[test]
fn a_grant_sends_the_call_the_direction_and_the_two_cumulative_values() {
    let up = stream(StreamDirection::Up);
    let down = stream(StreamDirection::Down);

    assert_eq!(
        grant_args(&up, 3, 100).unwrap(),
        ScriptArgs::new()
            .text(up.call_id)
            .text("up")
            .text(3)
            .text(100)
    );
    assert_eq!(
        grant_args(&down, 0, 0).unwrap(),
        ScriptArgs::new()
            .text(down.call_id)
            .text("down")
            .text(0)
            .text(0)
    );
}

#[test]
fn a_grant_or_seq_beyond_what_scripts_hold_exactly_is_refused_before_it_is_sent() {
    let up = stream(StreamDirection::Up);
    let limit = 9_007_199_254_740_992;

    assert!(grant_args(&up, limit, limit).is_ok());
    assert_eq!(
        grant_args(&up, limit + 1, 0),
        Err(StreamsError::BeyondRange {
            what: "a granted seq",
            value: limit + 1
        })
    );
    assert_eq!(
        grant_args(&up, 0, limit + 1),
        Err(StreamsError::BeyondRange {
            what: "granted bytes",
            value: limit + 1
        })
    );
    assert_eq!(
        append_args(&up, &StreamItem::End { seq: limit + 1 }),
        Err(StreamsError::BeyondRange {
            what: "a seq",
            value: limit + 1
        })
    );
    assert_eq!(
        read_args(&up, limit + 1, 1),
        Err(StreamsError::BeyondRange {
            what: "a seq",
            value: limit + 1
        })
    );
}

#[test]
fn an_append_sends_an_item_with_its_payload_and_an_end_marker_with_none() {
    let up = stream(StreamDirection::Up);

    assert_eq!(
        append_args(
            &up,
            &StreamItem::Item {
                seq: 2,
                payload: Bytes::from_static(b"a\0b"),
                charged: 7
            }
        )
        .unwrap(),
        ScriptArgs::new()
            .text(up.call_id)
            .text("up")
            .text("item")
            .text(2)
            .bytes(b"a\0b")
            .text(7)
    );
    assert_eq!(
        append_args(&up, &StreamItem::End { seq: 5 }).unwrap(),
        ScriptArgs::new()
            .text(up.call_id)
            .text("up")
            .text("end")
            .text(5)
            .bytes(b"")
            .text(0)
    );
}

#[test]
fn a_read_sends_where_to_start_and_how_many_and_refuses_none() {
    let down = stream(StreamDirection::Down);

    assert_eq!(
        read_args(&down, 4, 10).unwrap(),
        ScriptArgs::new()
            .text(down.call_id)
            .text("down")
            .text(4)
            .text(10)
    );
    assert_eq!(read_args(&down, 0, 10), Err(StreamsError::ReadFromZero));
    assert_eq!(read_args(&down, 1, 0), Err(StreamsError::ReadOfNothing));
    assert_eq!(
        invalid_detail(StreamsError::ReadFromZero.into()),
        "a read starts at seq 1 or later"
    );
}

#[test]
fn every_tag_an_append_replies_is_its_result() {
    let up = stream(StreamDirection::Up);

    for (tag, expected) in [
        ("ok", AppendResult::Ok),
        ("duplicate", AppendResult::Duplicate),
        ("no_credit", AppendResult::NoCredit),
        ("conflict", AppendResult::SeqConflict),
        ("closed", AppendResult::Closed),
    ] {
        assert_eq!(
            appended(&up, reply(vec![text(tag)])).unwrap(),
            expected,
            "{tag}"
        );
    }
}

#[test]
fn a_script_that_finds_the_call_or_channel_unusable_is_an_invalid_request_naming_it() {
    let up = stream(StreamDirection::Up);

    for (tag, detail) in [
        ("unknown", format!("call {} is unknown", up.call_id)),
        (
            "not_streaming",
            format!("call {} is not a streaming call", up.call_id),
        ),
        (
            "no_channel",
            format!("call {} has no Up channel", up.call_id),
        ),
        (
            "idle_beyond_time_range",
            format!(
                "the idle timeout of call {} ends beyond the backend time range",
                up.call_id
            ),
        ),
    ] {
        assert_eq!(
            invalid_detail(appended(&up, reply(vec![text(tag)])).unwrap_err()),
            detail,
            "{tag}"
        );
        assert_eq!(
            invalid_detail(granted(&up, reply(vec![text(tag)])).unwrap_err()),
            detail,
            "{tag}"
        );
    }
}

#[test]
fn a_reply_that_is_not_what_the_script_sends_is_an_unexpected_reply() {
    let up = stream(StreamDirection::Up);

    assert!(appended(&up, reply(vec![text("surprise")])).is_err());
    assert!(appended(&up, reply(vec![text("ok"), text("extra")])).is_err());
    assert!(granted(&up, reply(vec![text("surprise")])).is_err());
    assert!(state(&up, reply(vec![text("state")])).is_err());
    assert!(
        read(
            &up,
            reply(vec![
                text("items"),
                reply(vec![Value::Int(1), text("odd"), text("")])
            ])
        )
        .is_err()
    );
}

#[test]
fn the_state_is_the_granted_seq_and_bytes_the_last_seq_the_bytes_appended_and_two_flags() {
    let up = stream(StreamDirection::Up);

    assert_eq!(
        state(
            &up,
            reply(vec![
                text("state"),
                Value::Int(3),
                Value::Int(100),
                Value::Int(2),
                Value::Int(11),
                Value::Int(1),
                Value::Int(0),
            ])
        )
        .unwrap(),
        StreamState {
            granted_seq: 3,
            granted_bytes: 100,
            last_seq: 2,
            cum_bytes: 11,
            closed: true,
            call_terminal: false,
        }
    );
}

#[test]
fn a_read_reply_holds_each_entry_as_an_item_with_its_payload_or_an_end_marker() {
    let up = stream(StreamDirection::Up);

    assert_eq!(
        read(
            &up,
            reply(vec![
                text("items"),
                reply(vec![Value::Int(1), text("item"), text("a"), Value::Int(1)]),
                reply(vec![Value::Int(2), text("end"), text(""), Value::Int(0)]),
            ])
        )
        .unwrap(),
        vec![
            StreamItem::Item {
                seq: 1,
                payload: Bytes::from_static(b"a"),
                charged: 1
            },
            StreamItem::End { seq: 2 }
        ]
    );
    assert_eq!(read(&up, reply(vec![text("items")])).unwrap(), Vec::new());
}

#[test]
fn the_calls_of_a_node_are_read_by_call_id_and_a_member_that_is_no_call_id_is_refused() {
    let first = CallId::generate();
    let second = CallId::generate();
    let (low, high) = if first < second {
        (first, second)
    } else {
        (second, first)
    };

    assert_eq!(
        node_calls(&[high.to_string(), low.to_string()]).unwrap(),
        vec![low, high]
    );
    assert_eq!(node_calls(&[]).unwrap(), Vec::new());
    let refused = node_calls(&["not a call".to_owned()]).unwrap_err();
    assert!(
        matches!(&refused, BackendError::Internal { .. }),
        "{refused:?}"
    );
}
