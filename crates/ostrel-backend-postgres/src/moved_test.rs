use ostrel_backend::BackendError;
use ostrel_backend::types::AttemptPhase;

use super::*;

fn detail(error: &BackendError) -> String {
    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    source.to_string()
}

#[test]
fn every_phase_is_read_from_the_name_it_is_stored_under() {
    assert_eq!(phase("RUNNING", "f").unwrap(), AttemptPhase::Running);
    assert_eq!(phase("STOPPING", "f").unwrap(), AttemptPhase::Stopping);
    assert_eq!(phase("ENDED", "f").unwrap(), AttemptPhase::Ended);
}

#[test]
fn a_name_that_is_not_a_phase_is_an_unexpected_reply_naming_the_function() {
    let error = phase("running", "complete_attempt").unwrap_err();

    assert_eq!(
        detail(&error),
        "Postgres answered complete_attempt with something other than an attempt phase"
    );
}

#[test]
fn an_attempt_number_above_zero_is_read_and_zero_is_an_unexpected_reply() {
    assert_eq!(attempt_number(7, "f").unwrap().get(), 7);
    assert_eq!(
        detail(&attempt_number(0, "resolve_call").unwrap_err()),
        "Postgres answered resolve_call with something other than an attempt number above zero"
    );
    assert_eq!(
        detail(&attempt_number(-1, "resolve_call").unwrap_err()),
        "Postgres answered resolve_call with something other than a number in range"
    );
}
