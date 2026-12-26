use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::ClaimId;
use ostrel_gateway_proto::identifiers::RegId;
use ostrel_values::Ts;

use super::{ClaimError, claimed_at};

#[test]
fn a_claim_was_made_one_lease_ttl_before_its_lease_ends() {
    let ends = Ts::try_from(1_000_000_000).unwrap();

    assert_eq!(
        claimed_at(ends, Duration::from_secs(30)),
        Some(Ts::try_from(970_000_000).unwrap())
    );
    assert_eq!(
        claimed_at(ends, Duration::ZERO),
        Some(ends),
        "a lease of no time ends where the claim was made"
    );
}

#[test]
fn a_lease_longer_than_the_time_before_it_ends_has_no_claim_time() {
    let ends = Ts::try_from(1_000_000).unwrap();

    assert_eq!(claimed_at(ends, Duration::from_secs(2)), None);
    assert_eq!(claimed_at(ends, Duration::MAX), None);
}

#[test]
fn a_claim_of_no_invocations_and_a_continuation_of_another_registration_are_invalid_and_a_reused_id_is_a_conflict()
 {
    let reg_id = RegId::generate();
    let claim_id = ClaimId::try_from("claim-1").unwrap();

    let none = BackendError::from(ClaimError::NoInvocations);
    let foreign = BackendError::from(ClaimError::NotThisRegistrations {
        text: "garbled".to_owned(),
        reg_id,
    });
    let reused = BackendError::from(ClaimError::Reused { claim_id });

    assert!(
        matches!(&none, BackendError::Invalid { detail }
            if detail == "a claim needs a max of at least one invocation"),
        "{none:?}"
    );
    assert!(
        matches!(&foreign, BackendError::Invalid { detail }
            if *detail == format!("\"garbled\" is not a continuation handed out by a claim of registration {reg_id}")),
        "{foreign:?}"
    );
    assert!(
        matches!(&reused, BackendError::Conflict { detail }
            if detail == "claim claim-1 was made as another claim"),
        "{reused:?}"
    );
}
