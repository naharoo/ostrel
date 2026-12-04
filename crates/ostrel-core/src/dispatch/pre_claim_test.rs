use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::*;

fn group(live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: "eu".parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
    }
}

#[test]
fn an_unclaimed_invocation_of_an_op_without_a_live_registration_has_no_responders() {
    let none: [GroupInfo; 0] = [];

    assert_eq!(
        PreClaimOutcome::unclaimed(&none),
        PreClaimOutcome::NoResponders
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&[group(0, 9)]),
        PreClaimOutcome::NoResponders
    );
}

#[test]
fn an_unclaimed_invocation_of_an_op_with_a_live_registration_is_overloaded() {
    assert_eq!(
        PreClaimOutcome::unclaimed(&[group(1, 0)]),
        PreClaimOutcome::Overloaded
    );
}

#[test]
fn a_pre_claim_outcome_carries_its_code_and_leaves_the_rest_to_the_backend() {
    assert_eq!(
        PreClaimOutcome::NoResponders.outcome(),
        Outcome {
            code: OutcomeCode::NoResponders.into(),
            ..Outcome::default()
        }
    );
    assert_eq!(
        PreClaimOutcome::Overloaded.outcome(),
        Outcome {
            code: OutcomeCode::Overloaded.into(),
            ..Outcome::default()
        }
    );
}
