use std::num::NonZeroU32;

use proptest::prelude::*;

use super::*;

fn capacity(number: u32) -> Capacity {
    Capacity::new(number).expect("a capacity of the test's own")
}

fn credits(number: u32) -> Credits {
    Credits::new(capacity(number))
}

fn granted(number: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(number)
}

#[test]
fn a_capacity_of_nothing_is_refused() {
    let error = Capacity::new(0).expect_err("a responder that holds no invocation serves nothing");

    assert_eq!(error, CapacityError::Zero);
    assert_eq!(error.to_string(), "a capacity of zero serves no invocation");
}

#[test]
fn a_capacity_keeps_its_number() {
    assert_eq!(capacity(8).get(), 8);
}

#[test]
fn the_first_grant_is_the_whole_capacity() {
    assert_eq!(credits(8).next_grant(0), granted(8));
}

#[test]
fn a_second_grant_with_nothing_finished_grants_nothing() {
    let mut credits = credits(8);
    credits.next_grant(0);

    assert_eq!(credits.next_grant(0), None);
}

#[test]
fn an_invocation_that_arrives_keeps_its_credit_used_while_it_runs() {
    let mut credits = credits(8);
    credits.next_grant(0);
    credits.invoked().expect("the node used a credit it held");

    assert_eq!(credits.next_grant(1), None);
}

#[test]
fn a_finished_attempt_frees_one_credit() {
    let mut credits = credits(8);
    credits.next_grant(0);
    credits.invoked().expect("the node used a credit it held");

    assert_eq!(credits.next_grant(0), granted(1));
}

#[test]
fn more_attempts_in_flight_than_the_capacity_grant_nothing_rather_than_underflow() {
    assert_eq!(credits(8).next_grant(10), None);
}

#[test]
fn a_grant_is_what_the_capacity_leaves_after_the_attempts_in_flight() {
    assert_eq!(credits(8).next_grant(3), granted(5));
}

#[test]
fn an_invocation_nobody_granted_a_credit_for_is_refused() {
    let mut credits = credits(8);

    let error = credits
        .invoked()
        .expect_err("the node claimed more than it was granted");

    assert_eq!(error, CreditsError::Unrequested);
    assert_eq!(
        error.to_string(),
        "the node sent an invocation the responder granted no credit for"
    );
}

#[test]
fn a_new_session_forgets_the_credits_the_old_node_held() {
    let mut credits = credits(8);
    credits.next_grant(0);

    credits.new_session();

    assert_eq!(credits.next_grant(3), granted(5));
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Grant,
    Invoke,
    Finish,
    Reconnect,
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            Just(Step::Grant),
            Just(Step::Invoke),
            Just(Step::Finish),
            Just(Step::Reconnect)
        ],
        0..200,
    )
}

proptest! {
    /// What a node holds plus what runs never exceeds the capacity, whatever order the responder grants,
    /// the node claims and the handlers finish in.
    #[test]
    fn credits_held_plus_attempts_in_flight_never_exceed_the_capacity(
        number in 1_u32..64,
        steps in steps(),
    ) {
        let mut credits = credits(number);
        let mut node_holds = 0_u32;
        let mut in_flight = 0_u32;
        for step in steps {
            match step {
                Step::Grant => {
                    if let Some(grant) = credits.next_grant(in_flight) {
                        node_holds += grant.get();
                    }
                }
                Step::Invoke if node_holds > 0 => {
                    credits.invoked().expect("the node held a credit");
                    node_holds -= 1;
                    in_flight += 1;
                }
                Step::Invoke => {
                    prop_assert_eq!(credits.invoked(), Err(CreditsError::Unrequested));
                }
                Step::Finish => in_flight = in_flight.saturating_sub(1),
                Step::Reconnect => {
                    credits.new_session();
                    node_holds = 0;
                }
            }
            prop_assert!(node_holds + in_flight <= number);
        }
    }
}
