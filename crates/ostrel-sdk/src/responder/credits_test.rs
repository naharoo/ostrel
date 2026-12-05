use std::num::NonZeroU32;

use ostrel_proto::identifiers::{AttemptRef, OpId, RegId};
use proptest::prelude::*;

use super::*;
use crate::responder::handlers::Handlers;
use crate::responder::registration::Draft;
use crate::responder::registrations::{ChargeError, Registrations};
use crate::responder::test_support::{CALL, attempt, echoing};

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

fn steps() -> impl Strategy<Value = Vec<(usize, Step)>> {
    prop::collection::vec(
        (
            0_usize..3,
            prop_oneof![
                Just(Step::Grant),
                Just(Step::Invoke),
                Just(Step::Finish),
                Just(Step::Reconnect)
            ],
        ),
        0..200,
    )
}

const DESCRIPTOR_SETS: [&[u8]; 3] = [b"orders", b"billing", b"shipping"];

const ISSUE_OPS: [&str; 3] = [
    "acme.orders.v1.Orders/Create",
    "acme.billing.v1.Invoices/Issue",
    "acme.shipping.v1.Parcels/Send",
];

/// Up to three registrations of three contracts, each with a capacity of its own, held by one responder.
fn held_by(capacities: &[u32]) -> Registrations {
    let declared = capacities
        .iter()
        .enumerate()
        .map(|(index, capacity)| {
            let op = ISSUE_OPS[index];
            let hash = format!("sha256:{index:0>64}");
            (
                Draft {
                    group: Some(format!("group-{index}")),
                    capacity: Some(*capacity),
                    ..Draft::default()
                },
                Handlers::new(DESCRIPTOR_SETS[index], &hash, vec![echoing(op)])
                    .expect("the test's own handlers form a contract"),
            )
        })
        .collect();
    let mut registrations = Registrations::of(declared).expect("valid registrations");
    registrations.fresh_registers();
    for index in 0..capacities.len() {
        registrations
            .confirm(&reg_ref_of(index), reg_id_of(index))
            .expect("the registration was asked for");
    }
    registrations
}

fn reg_ref_of(index: usize) -> String {
    if index == 0 {
        "registration".to_owned()
    } else {
        format!("registration-{index}")
    }
}

fn reg_id_of(index: usize) -> RegId {
    format!("r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e7{index}")
        .parse()
        .expect("the test's own registration id")
}

proptest! {
    /// What a node holds plus what runs never exceeds the capacity of a registration, whatever order the
    /// responder grants, the node claims and the handlers finish in, and whichever registration of the
    /// session each step is about.
    #[test]
    fn credits_held_plus_attempts_in_flight_never_exceed_the_capacity(
        capacities in prop::collection::vec(1_u32..64, 1..=3),
        steps in steps(),
    ) {
        let mut registrations = held_by(&capacities);
        let mut node_holds = vec![0_u32; capacities.len()];
        let mut running: Vec<Vec<AttemptRef>> = vec![Vec::new(); capacities.len()];
        let mut attempts_made = 0_u32;
        for (picked, step) in steps {
            let index = picked % capacities.len();
            let op = ISSUE_OPS[index].parse::<OpId>().expect("the test's own op");
            match step {
                Step::Grant => {
                    let live: Vec<AttemptRef> = running.iter().flatten().cloned().collect();
                    for (granted_to, grant) in registrations.grants(&live) {
                        let granted = (0..capacities.len())
                            .find(|held| reg_id_of(*held) == granted_to)
                            .expect("a grant names a registration the session holds");
                        node_holds[granted] += grant.get();
                    }
                }
                Step::Invoke if node_holds[index] > 0 => {
                    attempts_made += 1;
                    let attempt = attempt(CALL, attempts_made);
                    prop_assert_eq!(
                        registrations.charge(Some(&op), Some(&attempt)),
                        Ok(index)
                    );
                    node_holds[index] -= 1;
                    running[index].push(attempt);
                }
                Step::Invoke => {
                    attempts_made += 1;
                    prop_assert_eq!(
                        registrations.charge(Some(&op), Some(&attempt(CALL, attempts_made))),
                        Err(ChargeError::Unrequested(CreditsError::Unrequested))
                    );
                }
                Step::Finish => {
                    if !running[index].is_empty() {
                        running[index].remove(0);
                    }
                }
                Step::Reconnect => {
                    registrations.new_session();
                    for held in 0..capacities.len() {
                        registrations.confirm(&reg_ref_of(held), reg_id_of(held));
                    }
                    node_holds = vec![0; capacities.len()];
                }
            }
            for held in 0..capacities.len() {
                let in_flight = u32::try_from(running[held].len()).expect("a handful of attempts");
                prop_assert!(node_holds[held] + in_flight <= capacities[held]);
            }
        }
    }
}
