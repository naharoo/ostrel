use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::made;
use ostrel_backend::types::Made;

#[test]
fn the_two_words_a_function_answers_are_the_two_ways_a_transition_is_made() {
    assert_eq!(made("new", "wait_call").unwrap(), Made::New);
    assert_eq!(made("replay", "wait_call").unwrap(), Made::Replay);
    assert!(made("again", "wait_call").is_err());
}

#[test]
fn a_wait_refused_for_its_times_says_which_call_and_which_times() {
    let call_id = CallId::generate();
    let until = Ts::try_from(5).unwrap();
    let recheck_at = Ts::try_from(9).unwrap();

    let error = super::WaitError::RecheckAfterEnd {
        call_id,
        until,
        recheck_at,
    };

    assert_eq!(
        error.to_string(),
        format!("the re-check {recheck_at} of call {call_id} is after the end of its wait {until}")
    );
}
