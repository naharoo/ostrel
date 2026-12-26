use ostrel_backend::BackendError;
use ostrel_backend::types::{AppendResult, StreamDirection, StreamRef};
use ostrel_gateway_proto::identifiers::CallId;

use super::{StreamsError, append_result, direction_text, refusal, stored};

fn stream(direction: StreamDirection) -> StreamRef {
    StreamRef {
        call_id: CallId::generate(),
        direction,
    }
}

#[test]
fn the_two_directions_are_stored_under_their_names() {
    assert_eq!(direction_text(StreamDirection::Up), "up");
    assert_eq!(direction_text(StreamDirection::Down), "down");
}

#[test]
fn a_number_the_database_holds_is_stored_and_one_more_is_refused() {
    assert_eq!(stored("a seq", 0), Ok(0));
    assert_eq!(stored("a seq", i64::MAX.unsigned_abs()), Ok(i64::MAX));
    assert_eq!(
        stored("a seq", i64::MAX.unsigned_abs() + 1),
        Err(StreamsError::BeyondRange {
            what: "a seq",
            value: i64::MAX.unsigned_abs() + 1
        })
    );
}

#[test]
fn the_three_refusals_of_a_function_name_the_call_and_the_direction() {
    let down = stream(StreamDirection::Down);

    assert_eq!(
        refusal("unknown", &down),
        Some(StreamsError::UnknownCall {
            call_id: down.call_id
        })
    );
    assert_eq!(
        refusal("not_streaming", &down),
        Some(StreamsError::NotStreaming {
            call_id: down.call_id
        })
    );
    assert_eq!(
        refusal("no_channel", &down),
        Some(StreamsError::NoSuchChannel {
            call_id: down.call_id,
            direction: StreamDirection::Down
        })
    );
    assert_eq!(refusal("ok", &down), None);
}

#[test]
fn every_answer_of_an_append_is_the_result_it_stands_for() {
    assert_eq!(append_result("ok"), Some(AppendResult::Ok));
    assert_eq!(append_result("duplicate"), Some(AppendResult::Duplicate));
    assert_eq!(append_result("no_credit"), Some(AppendResult::NoCredit));
    assert_eq!(append_result("conflict"), Some(AppendResult::SeqConflict));
    assert_eq!(append_result("closed"), Some(AppendResult::Closed));
    assert_eq!(append_result("unknown"), None);
}

#[test]
fn a_refused_stream_method_is_invalid_and_says_why() {
    let error: BackendError = StreamsError::ReadFromZero.into();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a read starts at seq 1 or later"),
        "{error:?}"
    );
}
