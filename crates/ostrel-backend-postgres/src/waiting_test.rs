use super::made;
use ostrel_backend::types::Made;

#[test]
fn the_two_words_a_function_answers_are_the_two_ways_a_transition_is_made() {
    assert_eq!(made("new", "wait_call").unwrap(), Made::New);
    assert_eq!(made("replay", "wait_call").unwrap(), Made::Replay);
    assert!(made("again", "wait_call").is_err());
}
