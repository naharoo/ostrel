use ostrel_backend::BackendError;
use ostrel_backend::types::{CallState, Cursor, StateFilter};
use ostrel_gateway_proto::identifiers::CallId;

use super::{call_after, names_matching};

#[test]
fn a_cursor_of_a_call_id_stands_for_that_call_id() {
    let call_id = CallId::generate();
    let cursor = Cursor::try_from(call_id.to_string()).unwrap();

    assert_eq!(call_after(cursor).unwrap(), call_id.to_string());
}

#[test]
fn a_cursor_that_is_not_a_call_id_is_a_cursor_the_listing_did_not_hand_out() {
    let cursor = Cursor::try_from("page-2".to_owned()).unwrap();

    let error = BackendError::from(call_after(cursor).unwrap_err());

    assert!(
        matches!(&error, BackendError::Invalid { detail }
            if detail == "the calls listing did not hand out cursor page-2"),
        "{error:?}"
    );
}

#[test]
fn one_state_names_itself_and_the_non_terminal_ones_name_every_state_but_completed() {
    assert_eq!(
        names_matching(StateFilter::Is(CallState::Backoff)),
        ["BACKOFF"]
    );
    assert_eq!(
        names_matching(StateFilter::NonTerminal),
        ["ADMITTED", "WAITING", "QUEUED", "RUNNING", "BACKOFF"]
    );
}
