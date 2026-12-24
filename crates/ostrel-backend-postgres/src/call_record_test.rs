use std::num::NonZeroU32;

use ostrel_backend::types::{CallState, CollectRule};

use super::{call_state, collect_rule, collect_text, dedup_ref, state_name};

#[test]
fn every_call_state_is_read_back_from_the_name_it_is_stored_under() {
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
        CallState::Completed,
    ] {
        assert_eq!(call_state(state_name(state), "test").unwrap(), state);
    }
}

#[test]
fn a_state_name_that_is_not_a_call_state_is_refused() {
    let error = call_state("DONE", "call_record").unwrap_err();
    assert!(
        matches!(&error, ostrel_backend::BackendError::Internal { source }
            if source.to_string() == "Postgres answered call_record with something other than a call state"),
        "{error:?}"
    );
}

#[test]
fn a_dedup_record_name_gives_back_the_scope_and_key_hashes_it_was_built_from() {
    let name = format!(
        "acme.orders.v1.Orders/Create:{}:{}",
        "ab".repeat(32),
        "01".repeat(32)
    );

    let reference = dedup_ref(&name).unwrap();

    assert_eq!(reference.scope_hash, [0xab; 32]);
    assert_eq!(reference.key_hash, [0x01; 32]);
}

#[test]
fn a_dedup_record_name_whose_hash_is_not_64_hex_digits_is_refused() {
    let short = format!("op:{}:{}", "ab".repeat(31), "01".repeat(32));
    let upper_case_g = format!("op:{}:{}", "ab".repeat(32), "g1".repeat(32));

    assert!(dedup_ref(&short).is_err());
    assert!(dedup_ref(&upper_case_g).is_err());
    assert!(dedup_ref("nothing-to-split").is_err());
}

#[test]
fn every_collect_policy_is_read_back_from_the_text_it_is_stored_as() {
    for rule in [
        CollectRule::All,
        CollectRule::FirstOk,
        CollectRule::Quorum(NonZeroU32::new(3).unwrap()),
    ] {
        assert_eq!(collect_rule(&collect_text(rule)).unwrap(), rule);
    }
}

#[test]
fn a_stored_collect_policy_has_the_text_the_functions_compare_against() {
    assert_eq!(
        [
            collect_text(CollectRule::All),
            collect_text(CollectRule::FirstOk),
            collect_text(CollectRule::Quorum(NonZeroU32::new(2).unwrap())),
        ],
        ["ALL", "FIRST_OK", "QUORUM:2"]
    );
}

#[test]
fn a_stored_collect_policy_that_names_no_policy_or_a_quorum_of_nothing_is_refused() {
    for stored in ["SOME", "QUORUM", "QUORUM:0", "QUORUM:x", "QUORUM:-1", ""] {
        let error = collect_rule(stored).unwrap_err();
        assert!(
            matches!(&error, ostrel_backend::BackendError::Internal { source }
                if source.to_string() == "Postgres answered call_record with something other than a Collect Policy"),
            "{stored:?}: {error:?}"
        );
    }
}
