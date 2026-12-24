use ostrel_backend::types::CallState;

use super::{call_state, dedup_ref, state_name};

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
