use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;

use super::*;

fn group(name: &str, live_registrations: u32, advertised_credits: u64) -> GroupInfo {
    GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations,
        advertised_credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    }
}

fn pinned(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

#[test]
fn an_unclaimed_invocation_of_an_op_without_a_live_registration_has_no_responders() {
    let none: [GroupInfo; 0] = [];

    assert_eq!(
        PreClaimOutcome::unclaimed(&none, None),
        PreClaimOutcome::NoResponders
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&[group("eu", 0, 9)], None),
        PreClaimOutcome::NoResponders
    );
}

#[test]
fn an_unclaimed_invocation_of_an_op_with_a_live_registration_is_overloaded() {
    assert_eq!(
        PreClaimOutcome::unclaimed(&[group("eu", 1, 0)], None),
        PreClaimOutcome::Overloaded
    );
}

#[test]
fn an_unclaimed_invocation_of_a_pinned_call_looks_at_its_group_alone() {
    let members = [group("eu", 1, 4), group("tenant-acme", 0, 0)];

    assert_eq!(
        PreClaimOutcome::unclaimed(&members, Some(&[pinned("tenant-acme")])),
        PreClaimOutcome::NoResponders,
        "another group's registrations do not make the pinned group overloaded"
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&members, Some(&[pinned("eu")])),
        PreClaimOutcome::Overloaded
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&members, Some(&[pinned("us")])),
        PreClaimOutcome::NoResponders,
        "a group that is not in the membership has no live registration"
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
    assert_eq!(
        PreClaimOutcome::Incomplete.outcome(),
        Outcome {
            code: OutcomeCode::Incomplete.into(),
            ..Outcome::default()
        }
    );
}

#[test]
fn an_invocation_limited_to_several_groups_counts_the_registrations_of_those_groups_only() {
    let members = [group("eu", 0, 0), group("us", 2, 0), group("ap", 4, 9)];
    let eu_and_us = [pinned("eu"), pinned("us")];

    assert_eq!(
        PreClaimOutcome::unclaimed(&members, Some(&eu_and_us)),
        PreClaimOutcome::Overloaded
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&members[..1], Some(&eu_and_us)),
        PreClaimOutcome::NoResponders
    );
    assert_eq!(
        PreClaimOutcome::unclaimed(&[members[0].clone(), members[2].clone()], Some(&eu_and_us)),
        PreClaimOutcome::NoResponders,
        "a group outside the list does not count"
    );
}
