use std::fmt::Write as _;

use bytes::Bytes;
use ostrel_backend::types::{RevisionNumber, Seq};

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn package(text: &str) -> ContractPackage {
    text.parse().unwrap()
}

fn seq(number: u64) -> Seq {
    Seq::from(number)
}

fn rev(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

/// Contents are short words, so each has its own well-formed content hash.
fn write(package_text: &str, content: &'static str) -> RevisionWrite {
    RevisionWrite {
        package: package(package_text),
        content_hash: format!("sha256:{:0<64}", hex_of(content)).parse().unwrap(),
        descriptor_set: Bytes::from_static(content.as_bytes()),
        pushed_by: "admin".to_owned(),
        forced: true,
        change_summary: "summary".to_owned(),
    }
}

#[test]
fn a_written_revision_keeps_every_field_of_the_write_and_the_push_time() {
    let mut contracts = ContractsState::default();
    let orders_1 = write("acme.orders.v1", "one");

    contracts
        .put_revision(orders_1.clone(), seq(0), ts(5))
        .unwrap();

    assert_eq!(
        contracts.revision(&orders_1.package, rev(1)),
        Some(Revision {
            meta: RevisionMeta {
                package: orders_1.package,
                revision: rev(1),
                content_hash: orders_1.content_hash,
                pushed_by: orders_1.pushed_by,
                pushed_at: ts(5),
                forced: true,
                change_summary: orders_1.change_summary,
            },
            descriptor_set: orders_1.descriptor_set,
        })
    );
}

#[test]
fn revision_numbers_count_per_contract_and_the_sequence_counts_globally() {
    let mut contracts = ContractsState::default();

    let results = [
        contracts
            .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
            .unwrap(),
        contracts
            .put_revision(write("acme.billing.v1", "one"), seq(1), ts(1))
            .unwrap(),
        contracts
            .put_revision(write("acme.orders.v1", "two"), seq(2), ts(1))
            .unwrap(),
    ];

    assert_eq!(
        results,
        [
            PutRevision::Written {
                seq: seq(1),
                revision: rev(1)
            },
            PutRevision::Written {
                seq: seq(2),
                revision: rev(1)
            },
            PutRevision::Written {
                seq: seq(3),
                revision: rev(2)
            },
        ]
    );
}

#[test]
fn the_latest_content_is_unchanged_whatever_the_expected_sequence() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();

    assert_eq!(
        contracts
            .put_revision(write("acme.orders.v1", "one"), seq(7), ts(2))
            .unwrap(),
        PutRevision::Unchanged { revision: rev(1) }
    );
    assert_eq!(contracts.changes(seq(0)).seq, seq(1));
}

#[test]
fn new_content_at_another_sequence_is_a_mismatch_naming_the_current_one() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();

    assert_eq!(
        contracts
            .put_revision(write("acme.orders.v1", "two"), seq(0), ts(2))
            .unwrap(),
        PutRevision::SeqMismatch { current: seq(1) }
    );
    assert_eq!(contracts.revisions(&package("acme.orders.v1")).len(), 1);
}

#[test]
fn deleting_an_unknown_contract_is_an_error_naming_it() {
    let mut contracts = ContractsState::default();
    let billing = package("acme.billing.v1");

    let error = contracts.delete(&billing, seq(0)).unwrap_err();

    assert_eq!(
        error,
        ContractsError::Unknown {
            package: billing.clone()
        }
    );
    assert_eq!(
        error.to_string(),
        "contract acme.billing.v1 has never had a revision"
    );
}

#[test]
fn an_unknown_contract_is_an_invalid_argument_naming_it() {
    let error = BackendError::from(ContractsError::Unknown {
        package: package("acme.billing.v1"),
    });

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "contract acme.billing.v1 has never had a revision"),
        "{error:?}"
    );
}

#[test]
fn a_write_past_the_largest_sequence_fails_and_changes_nothing() {
    let mut contracts = ContractsState {
        seq: Seq::from(u64::MAX),
        ..ContractsState::default()
    };

    let error = contracts
        .put_revision(write("acme.orders.v1", "one"), Seq::from(u64::MAX), ts(1))
        .unwrap_err();

    assert_eq!(error, ContractsError::SeqExhausted);
    assert_eq!(contracts.revisions(&package("acme.orders.v1")), Vec::new());
    assert_eq!(contracts.changes(seq(0)).seq, Seq::from(u64::MAX));
}

#[test]
fn a_deletion_past_the_largest_sequence_fails_and_keeps_the_revisions() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();
    contracts.seq = Seq::from(u64::MAX);

    let error = contracts
        .delete(&package("acme.orders.v1"), Seq::from(u64::MAX))
        .unwrap_err();

    assert_eq!(error, ContractsError::SeqExhausted);
    assert_eq!(contracts.revisions(&package("acme.orders.v1")).len(), 1);
}

#[test]
fn a_write_past_the_largest_revision_number_fails_naming_the_contract() {
    let mut contracts = ContractsState::default();
    let orders = package("acme.orders.v1");
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();
    let largest = rev(u32::MAX);
    contracts.contracts.get_mut(&orders).unwrap().last_revision = largest;

    let error = contracts
        .put_revision(write("acme.orders.v1", "two"), seq(1), ts(1))
        .unwrap_err();

    assert_eq!(
        error,
        ContractsError::RevisionsExhausted {
            package: orders.clone()
        }
    );
    assert_eq!(contracts.changes(seq(0)).seq, seq(1));
}

#[test]
fn exhaustion_is_an_internal_error_with_its_cause() {
    let errors = [
        ContractsError::SeqExhausted,
        ContractsError::RevisionsExhausted {
            package: package("acme.orders.v1"),
        },
    ];

    for error in errors {
        let mapped = BackendError::from(error.clone());
        let BackendError::Internal { source } = &mapped else {
            panic!("expected an internal error, got {mapped:?}");
        };
        assert_eq!(source.downcast_ref::<ContractsError>(), Some(&error));
    }
    assert_eq!(
        ContractsError::SeqExhausted.to_string(),
        "the contracts change sequence is exhausted"
    );
    assert_eq!(
        ContractsError::RevisionsExhausted {
            package: package("acme.orders.v1")
        }
        .to_string(),
        "the revision numbers of contract acme.orders.v1 are exhausted"
    );
}

#[test]
fn deleting_keeps_the_last_revision_number_for_the_next_push() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();
    contracts
        .put_revision(write("acme.orders.v1", "two"), seq(1), ts(1))
        .unwrap();

    let deleted = contracts
        .delete(&package("acme.orders.v1"), seq(2))
        .unwrap();
    let again = contracts
        .delete(&package("acme.orders.v1"), seq(0))
        .unwrap();
    let pushed = contracts
        .put_revision(write("acme.orders.v1", "two"), seq(3), ts(1))
        .unwrap();

    assert_eq!(
        deleted,
        PutRevision::Written {
            seq: seq(3),
            revision: rev(2)
        }
    );
    assert_eq!(again, PutRevision::Unchanged { revision: rev(2) });
    assert_eq!(
        pushed,
        PutRevision::Written {
            seq: seq(4),
            revision: rev(3)
        }
    );
}

#[test]
fn deleting_at_another_sequence_is_a_mismatch_and_keeps_the_revisions() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();

    assert_eq!(
        contracts.delete(&package("acme.orders.v1"), seq(0)),
        Ok(PutRevision::SeqMismatch { current: seq(1) })
    );
    assert!(
        contracts
            .revision(&package("acme.orders.v1"), rev(1))
            .is_some()
    );
}

#[test]
fn changes_list_contracts_in_the_order_of_their_last_change_with_deletions() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();
    contracts
        .put_revision(write("acme.billing.v1", "one"), seq(1), ts(1))
        .unwrap();
    contracts
        .delete(&package("acme.orders.v1"), seq(2))
        .unwrap();

    let changes = contracts.changes(seq(0));

    assert_eq!(changes.seq, seq(3));
    assert_eq!(
        changes.changes,
        vec![
            ContractChange::Latest(
                contracts
                    .revision(&package("acme.billing.v1"), rev(1))
                    .unwrap()
            ),
            ContractChange::Deleted(package("acme.orders.v1")),
        ]
    );
}

#[test]
fn changes_since_a_sequence_ahead_of_the_backend_list_everything() {
    let mut contracts = ContractsState::default();
    contracts
        .put_revision(write("acme.orders.v1", "one"), seq(0), ts(1))
        .unwrap();

    assert_eq!(contracts.changes(seq(9)), contracts.changes(seq(0)));
    assert_eq!(contracts.changes(seq(1)).changes, Vec::new());
}

#[test]
fn an_unknown_contract_has_no_revisions() {
    let contracts = ContractsState::default();

    assert_eq!(contracts.revisions(&package("acme.orders.v1")), Vec::new());
    assert_eq!(contracts.revision(&package("acme.orders.v1"), rev(1)), None);
}

fn hex_of(content: &str) -> String {
    content.bytes().fold(String::new(), |mut digits, byte| {
        write!(digits, "{byte:02x}").unwrap();
        digits
    })
}
