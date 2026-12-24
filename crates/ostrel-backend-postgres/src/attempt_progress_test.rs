use ostrel_backend::BackendError;
use ostrel_backend::types::AttemptState;

use super::*;

fn detail(error: &BackendError) -> String {
    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    source.to_string()
}

#[test]
fn the_position_and_time_of_a_lease_beyond_the_range_are_read_from_the_detail() {
    assert_eq!(
        beyond_range_at("3:1700000000000000").unwrap(),
        (3, 1_700_000_000_000_000)
    );
}

#[test]
fn a_detail_without_a_position_and_a_time_is_an_unexpected_reply() {
    for unreadable in ["", "3", "x:1", "3:y", "3:"] {
        let error = beyond_range_at(unreadable).unwrap_err();

        assert!(
            detail(&error)
                .starts_with("Postgres answered progress_attempts with something other than the ")
        );
    }
}

#[test]
fn a_state_is_read_from_its_tag_and_a_stopping_one_carries_its_reason() {
    assert_eq!(
        attempt_state("running", None).unwrap(),
        AttemptState::Running
    );
    assert_eq!(attempt_state("gone", None).unwrap(), AttemptState::Gone);
    assert_eq!(
        attempt_state("cancel_requested", Some("DEADLINE".to_owned())).unwrap(),
        AttemptState::CancelRequested {
            reason: "DEADLINE".to_owned()
        }
    );
    assert_eq!(
        attempt_state("cancel_requested", None).unwrap(),
        AttemptState::CancelRequested {
            reason: String::new()
        }
    );
}

#[test]
fn an_unknown_tag_is_an_unexpected_reply() {
    let error = attempt_state("paused", None).unwrap_err();

    assert_eq!(
        detail(&error),
        "Postgres answered progress_attempts with something other than a known attempt state"
    );
}

#[test]
fn fewer_or_more_states_than_entries_are_an_unexpected_reply() {
    assert!(one_state_per_entry(2, 2).is_ok());
    for rows in [1, 3] {
        let error = one_state_per_entry(rows, 2).unwrap_err();

        assert_eq!(
            detail(&error),
            "Postgres answered progress_attempts with something other than one state per heartbeat entry"
        );
    }
}
