use ostrel_backend::BackendError;
use ostrel_backend::types::{AuditEvent, Cursor};

use super::{AuditError, check_event, cursor_at, micros, seq_after};

fn event(id: &str, action: &str, at_unix_us: i64) -> AuditEvent {
    AuditEvent {
        id: id.to_owned(),
        action: action.to_owned(),
        at_unix_us,
        ..AuditEvent::default()
    }
}

#[test]
fn an_event_with_an_id_an_action_and_a_time_at_or_after_the_epoch_is_kept() {
    assert_eq!(check_event(&event("a1", "contract.pushed", 0)), Ok(()));
}

#[test]
fn an_event_without_an_id_is_refused_before_its_action_is_looked_at() {
    assert_eq!(check_event(&event("", "", -1)), Err(AuditError::MissingId));
}

#[test]
fn an_event_without_an_action_is_refused_naming_its_id() {
    assert_eq!(
        check_event(&event("a1", "", 0)),
        Err(AuditError::MissingAction {
            id: "a1".to_owned()
        })
    );
}

#[test]
fn an_event_dated_one_microsecond_before_the_epoch_is_refused_and_one_at_it_is_not() {
    assert_eq!(
        check_event(&event("a1", "contract.pushed", -1)),
        Err(AuditError::BeforeUnixEpoch {
            id: "a1".to_owned(),
            at_unix_us: -1
        })
    );
    assert_eq!(check_event(&event("a1", "contract.pushed", 0)), Ok(()));
}

#[test]
fn a_refused_event_is_invalid_and_says_why() {
    let error: BackendError = AuditError::MissingId.into();

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "an audit event needs an id"),
        "{error:?}"
    );
}

#[test]
fn a_cursor_names_the_position_it_goes_on_from_and_is_read_back() {
    assert_eq!(cursor_at(42).as_str(), "audit:42");
    assert_eq!(seq_after(&cursor_at(42)), Ok(42));
    assert_eq!(seq_after(&cursor_at(i64::MAX)), Ok(i64::MAX));
}

#[test]
fn a_cursor_the_listing_did_not_hand_out_is_refused() {
    for foreign in [
        "not-an-audit-cursor",
        "audit:",
        "audit:x",
        "audit:-1x",
        "audit:-1",
        "audit:-0",
        "audit:-9223372036854775808",
        "call:5",
        "5",
    ] {
        let cursor = Cursor::try_from(foreign).unwrap();

        assert_eq!(
            seq_after(&cursor),
            Err(AuditError::ForeignCursor {
                cursor: cursor.clone()
            }),
            "{foreign}"
        );
    }
}

#[test]
fn a_position_beyond_what_the_database_holds_is_a_cursor_it_did_not_hand_out() {
    let cursor = Cursor::try_from("audit:9223372036854775808").unwrap();

    assert!(matches!(
        seq_after(&cursor),
        Err(AuditError::ForeignCursor { .. })
    ));
}

#[test]
fn a_length_of_time_is_sent_as_its_microseconds_and_a_longer_one_than_the_database_holds_as_its_largest()
 {
    assert_eq!(micros(std::time::Duration::from_secs(2)), 2_000_000);
    assert_eq!(micros(std::time::Duration::MAX), i64::MAX);
}
