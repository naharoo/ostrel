use ostrel_backend::BackendError;
use ostrel_backend::types::{ClaimId, NotClaimed};
use ostrel_gateway_proto::identifiers::CallId;

use super::{DispatchClaimError, not_claimed};

#[test]
fn every_reason_a_step_did_not_claim_is_read_back_from_the_word_the_function_answers() {
    let words = [
        ("call_not_admitted", NotClaimed::CallNotAdmitted),
        ("registration_not_live", NotClaimed::RegistrationNotLive),
        ("no_credits", NotClaimed::NoCredits),
        ("group_at_limit", NotClaimed::GroupAtLimit),
        ("queue_expired", NotClaimed::QueueExpired),
        (
            "kept_from_the_registration",
            NotClaimed::KeptFromTheRegistration,
        ),
        ("older_invocation_waits", NotClaimed::OlderInvocationWaits),
    ];

    for (word, reason) in words {
        assert_eq!(not_claimed(word).unwrap(), reason, "{word}");
    }
}

#[test]
fn a_word_that_is_no_reason_is_refused() {
    let error = not_claimed("older_invocation").unwrap_err();

    assert!(
        matches!(&error, BackendError::Internal { source }
            if source.to_string() == "Postgres answered dispatch_and_claim with something other than a known reason"),
        "{error:?}"
    );
}

#[test]
fn a_step_to_anything_but_the_queue_of_one_group_is_invalid_and_a_reused_claim_id_is_a_conflict() {
    let call_id = CallId::generate();

    let invalid = BackendError::from(DispatchClaimError::NotAUnicastGroup { call_id });
    let reused = BackendError::from(DispatchClaimError::Reused {
        claim_id: ClaimId::try_from("claim-9").unwrap(),
    });

    assert!(
        matches!(&invalid, BackendError::Invalid { detail }
            if *detail == format!("a dispatch-and-claim of call {call_id} is to the queue of one group of a unicast call: the target is not")),
        "{invalid:?}"
    );
    assert!(
        matches!(&reused, BackendError::Conflict { detail }
            if detail == "claim claim-9 was made as another claim"),
        "{reused:?}"
    );
}
