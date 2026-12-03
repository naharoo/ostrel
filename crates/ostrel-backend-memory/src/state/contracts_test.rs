use bytes::Bytes;

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn package(text: &str) -> ContractPackage {
    text.parse().unwrap()
}

fn write(package_text: &str, content: &'static str) -> RevisionWrite {
    RevisionWrite {
        package: package(package_text),
        content_hash: format!("sha256:{content}"),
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

    contracts.put_revision(orders_1.clone(), 0, ts(5));

    assert_eq!(
        contracts.revision(&orders_1.package, 1),
        Some(Revision {
            meta: RevisionMeta {
                package: orders_1.package,
                revision: 1,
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
        contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1)),
        contracts.put_revision(write("acme.billing.v1", "one"), 1, ts(1)),
        contracts.put_revision(write("acme.orders.v1", "two"), 2, ts(1)),
    ];

    assert_eq!(
        results,
        [
            PutRevision::Written {
                seq: 1,
                revision: 1
            },
            PutRevision::Written {
                seq: 2,
                revision: 1
            },
            PutRevision::Written {
                seq: 3,
                revision: 2
            },
        ]
    );
}

#[test]
fn the_latest_content_is_unchanged_whatever_the_expected_sequence() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));

    assert_eq!(
        contracts.put_revision(write("acme.orders.v1", "one"), 7, ts(2)),
        PutRevision::Unchanged { revision: 1 }
    );
    assert_eq!(contracts.changes(0).seq, 1);
}

#[test]
fn new_content_at_another_sequence_is_a_mismatch_naming_the_current_one() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));

    assert_eq!(
        contracts.put_revision(write("acme.orders.v1", "two"), 0, ts(2)),
        PutRevision::SeqMismatch { current: 1 }
    );
    assert_eq!(contracts.revisions(&package("acme.orders.v1")).len(), 1);
}

#[test]
fn deleting_an_unknown_contract_is_an_error_naming_it() {
    let mut contracts = ContractsState::default();
    let billing = package("acme.billing.v1");

    let error = contracts.delete(&billing, 0).unwrap_err();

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
fn an_unknown_contract_is_an_invalid_argument() {
    let error = BackendError::from(ContractsError::Unknown {
        package: package("acme.billing.v1"),
    });

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
}

#[test]
fn deleting_keeps_the_last_revision_number_for_the_next_push() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));
    contracts.put_revision(write("acme.orders.v1", "two"), 1, ts(1));

    let deleted = contracts.delete(&package("acme.orders.v1"), 2).unwrap();
    let again = contracts.delete(&package("acme.orders.v1"), 0).unwrap();
    let pushed = contracts.put_revision(write("acme.orders.v1", "two"), 3, ts(1));

    assert_eq!(
        deleted,
        PutRevision::Written {
            seq: 3,
            revision: 2
        }
    );
    assert_eq!(again, PutRevision::Unchanged { revision: 2 });
    assert_eq!(
        pushed,
        PutRevision::Written {
            seq: 4,
            revision: 3
        }
    );
}

#[test]
fn deleting_at_another_sequence_is_a_mismatch_and_keeps_the_revisions() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));

    assert_eq!(
        contracts.delete(&package("acme.orders.v1"), 0),
        Ok(PutRevision::SeqMismatch { current: 1 })
    );
    assert!(contracts.revision(&package("acme.orders.v1"), 1).is_some());
}

#[test]
fn changes_list_contracts_in_the_order_of_their_last_change_with_deletions() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));
    contracts.put_revision(write("acme.billing.v1", "one"), 1, ts(1));
    contracts.delete(&package("acme.orders.v1"), 2).unwrap();

    let changes = contracts.changes(0);

    assert_eq!(changes.seq, 3);
    assert_eq!(
        changes.changes,
        vec![
            ContractChange::Latest(contracts.revision(&package("acme.billing.v1"), 1).unwrap()),
            ContractChange::Deleted(package("acme.orders.v1")),
        ]
    );
}

#[test]
fn changes_since_a_sequence_ahead_of_the_backend_list_everything() {
    let mut contracts = ContractsState::default();
    contracts.put_revision(write("acme.orders.v1", "one"), 0, ts(1));

    assert_eq!(contracts.changes(9), contracts.changes(0));
    assert_eq!(contracts.changes(1).changes, Vec::new());
}

#[test]
fn an_unknown_contract_has_no_revisions() {
    let contracts = ContractsState::default();

    assert_eq!(contracts.revisions(&package("acme.orders.v1")), Vec::new());
    assert_eq!(contracts.revision(&package("acme.orders.v1"), 1), None);
}
