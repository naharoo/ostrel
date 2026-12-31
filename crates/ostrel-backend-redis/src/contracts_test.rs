use bytes::Bytes;
use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_values::Ts;

use super::*;

const HASH: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn reply(values: Vec<Value>) -> Value {
    Value::Array(values)
}

fn orders() -> ContractPackage {
    "acme.orders.v1".parse().unwrap()
}

fn rev(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

fn write(forced: bool) -> RevisionWrite {
    RevisionWrite {
        package: orders(),
        content_hash: HASH.parse().unwrap(),
        descriptor_set: Bytes::from_static(&[0, 1, 255]),
        pushed_by: "admin".to_owned(),
        forced,
        change_summary: "added Cancel".to_owned(),
    }
}

/// A revision row as the scripts reply it: meta, then the descriptor set if `with_descriptor_set`.
fn revision_row(revision: i64, forced: &str, descriptor_set: Option<&[u8]>) -> Value {
    let mut row = vec![
        Value::Int(revision),
        text(HASH),
        text("admin"),
        Value::Int(1_000),
        text(forced),
        text("added Cancel"),
    ];
    if let Some(bytes) = descriptor_set {
        row.push(Value::BulkString(bytes.to_vec()));
    }
    Value::Array(row)
}

fn meta(revision: u32, forced: bool) -> RevisionMeta {
    RevisionMeta {
        package: orders(),
        revision: rev(revision),
        content_hash: ContentHash::try_from(HASH).unwrap(),
        pushed_by: "admin".to_owned(),
        pushed_at: Ts::try_from(1_000).unwrap(),
        forced,
        change_summary: "added Cancel".to_owned(),
    }
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn put_revision_sends_the_revision_the_expected_seq_and_the_channel() {
    let args = put_revision_args(&write(false), Seq::from(7), "ostrel:contracts");

    assert_eq!(
        args,
        ScriptArgs::new()
            .text("acme.orders.v1")
            .text(HASH)
            .bytes(&[0, 1, 255])
            .text("admin")
            .text("0")
            .text("added Cancel")
            .text("7")
            .text("ostrel:contracts")
    );
}

#[test]
fn a_forced_push_is_sent_as_1() {
    let args = put_revision_args(&write(true), Seq::ZERO, "c");

    assert_eq!(
        args,
        ScriptArgs::new()
            .text("acme.orders.v1")
            .text(HASH)
            .bytes(&[0, 1, 255])
            .text("admin")
            .text("1")
            .text("added Cancel")
            .text("0")
            .text("c")
    );
}

fn op_of(text: &str) -> OpId {
    text.parse().unwrap()
}

#[test]
fn delete_contract_sends_the_package_the_expected_seq_the_channel_and_the_ops_in_order() {
    assert_eq!(
        delete_contract_args(
            &orders(),
            Seq::from(3),
            "ostrel:contracts",
            None,
            &BTreeSet::from([
                op_of("acme.orders.v1.Orders/Ship"),
                op_of("acme.orders.v1.Orders/Create")
            ])
        ),
        ScriptArgs::new()
            .text("acme.orders.v1")
            .text("3")
            .text("ostrel:contracts")
            .text("")
            .text("acme.orders.v1.Orders/Create")
            .text("acme.orders.v1.Orders/Ship")
    );
}

#[test]
fn a_deletion_that_is_decided_is_read_as_a_write_is() {
    assert_eq!(
        deletion_outcome(
            &orders(),
            reply(vec![text("written"), Value::Int(4), Value::Int(2)])
        )
        .unwrap(),
        ContractDeletion::Decided(PutRevision::Written {
            seq: Seq::from(4),
            revision: rev(2)
        })
    );
    assert_eq!(
        deletion_outcome(&orders(), reply(vec![text("unchanged"), Value::Int(2)])).unwrap(),
        ContractDeletion::Decided(PutRevision::Unchanged { revision: rev(2) })
    );
}

#[test]
fn a_deletion_the_ops_in_use_refuse_names_them() {
    assert_eq!(
        deletion_outcome(
            &orders(),
            reply(vec![
                text("in_use"),
                text("acme.orders.v1.Orders/Create"),
                text("acme.orders.v1.Orders/Ship")
            ])
        )
        .unwrap(),
        ContractDeletion::InUse {
            ops: BTreeSet::from([
                op_of("acme.orders.v1.Orders/Create"),
                op_of("acme.orders.v1.Orders/Ship")
            ])
        }
    );
}

#[test]
fn a_deletion_reply_with_a_tag_the_script_does_not_have_is_an_error() {
    let refused = deletion_outcome(&orders(), reply(vec![text("refused")])).unwrap_err();

    assert!(
        matches!(refused, BackendError::Internal { .. }),
        "{refused:?}"
    );
}

#[test]
fn reads_each_outcome_of_a_write() {
    let cases = [
        (
            reply(vec![text("written"), Value::Int(4), Value::Int(2)]),
            PutRevision::Written {
                seq: Seq::from(4),
                revision: rev(2),
            },
        ),
        (
            reply(vec![text("unchanged"), Value::Int(1)]),
            PutRevision::Unchanged { revision: rev(1) },
        ),
        (
            reply(vec![text("seq_mismatch"), Value::Int(9)]),
            PutRevision::SeqMismatch {
                current: Seq::from(9),
            },
        ),
    ];

    for (script_reply, outcome) in cases {
        assert_eq!(
            put_outcome(ScriptName::PutRevision, &orders(), script_reply).unwrap(),
            outcome
        );
    }
}

#[test]
fn deleting_a_contract_that_never_had_a_revision_is_invalid() {
    let error = put_outcome(
        ScriptName::DeleteContract,
        &orders(),
        reply(vec![text("unknown")]),
    )
    .unwrap_err();

    let BackendError::Invalid { detail } = &error else {
        panic!("expected an invalid request, got {error:?}");
    };
    assert_eq!(detail, "contract acme.orders.v1 has never had a revision");
}

#[test]
fn an_exhausted_sequence_is_an_internal_error() {
    let error = put_outcome(
        ScriptName::PutRevision,
        &orders(),
        reply(vec![text("seq_exhausted")]),
    )
    .unwrap_err();

    assert_eq!(internal(&error), &RedisBackendError::SeqExhausted);
    assert_eq!(
        internal(&error).to_string(),
        "the contracts change sequence is exhausted"
    );
}

#[test]
fn exhausted_revision_numbers_are_an_internal_error_naming_the_contract() {
    let error = put_outcome(
        ScriptName::PutRevision,
        &orders(),
        reply(vec![text("revisions_exhausted")]),
    )
    .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::RevisionsExhausted { package: orders() }
    );
    assert_eq!(
        internal(&error).to_string(),
        "the revision numbers of contract acme.orders.v1 are exhausted"
    );
}

#[test]
fn an_unknown_write_outcome_is_unexpected() {
    let error = put_outcome(
        ScriptName::PutRevision,
        &orders(),
        reply(vec![text("maybe")]),
    )
    .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "put_revision",
            expected: "a known reply tag",
            found: "\"maybe\"".to_owned(),
        }
    );
}

#[test]
fn a_written_revision_0_is_unexpected() {
    let error = put_outcome(
        ScriptName::PutRevision,
        &orders(),
        reply(vec![text("written"), Value::Int(1), Value::Int(0)]),
    )
    .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "put_revision",
            expected: "a revision number",
            found: "int(0)".to_owned(),
        }
    );
}

#[test]
fn a_write_outcome_with_extra_fields_is_unexpected() {
    let error = put_outcome(
        ScriptName::PutRevision,
        &orders(),
        reply(vec![text("unchanged"), Value::Int(1), Value::Int(2)]),
    )
    .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "put_revision",
            expected: "no more fields",
            found: "int(2)".to_owned(),
        }
    );
}

#[test]
fn reads_the_changes_after_a_sequence_in_order() {
    let billing: ContractPackage = "acme.billing.v1".parse().unwrap();
    let script_reply = reply(vec![
        Value::Int(5),
        reply(vec![
            reply(vec![text("acme.billing.v1"), text("deleted")]),
            reply(vec![
                text("acme.orders.v1"),
                text("latest"),
                revision_row(2, "0", Some(b"set")),
            ]),
        ]),
    ]);

    assert_eq!(
        contract_changes(script_reply).unwrap(),
        ContractChanges {
            seq: Seq::from(5),
            changes: vec![
                ContractChange::Deleted(billing),
                ContractChange::Latest(Revision {
                    meta: meta(2, false),
                    descriptor_set: Bytes::from_static(b"set"),
                }),
            ],
        }
    );
}

#[test]
fn no_changes_is_an_empty_list() {
    assert_eq!(
        contract_changes(reply(vec![Value::Int(0), reply(Vec::new())])).unwrap(),
        ContractChanges {
            seq: Seq::ZERO,
            changes: Vec::new(),
        }
    );
}

#[test]
fn an_unknown_contract_state_is_unexpected() {
    let script_reply = reply(vec![
        Value::Int(1),
        reply(vec![reply(vec![text("acme.orders.v1"), text("archived")])]),
    ]);

    let error = contract_changes(script_reply).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "contracts",
            expected: "a known reply tag",
            found: "\"archived\"".to_owned(),
        }
    );
}

#[test]
fn reads_a_stored_revision_with_its_descriptor_set() {
    let revision = stored_revision(&orders(), revision_row(1, "1", Some(&[9, 8]))).unwrap();

    assert_eq!(
        revision,
        Some(Revision {
            meta: meta(1, true),
            descriptor_set: Bytes::from_static(&[9, 8]),
        })
    );
}

#[test]
fn a_revision_the_contract_does_not_store_is_none() {
    assert_eq!(stored_revision(&orders(), Value::Nil).unwrap(), None);
}

#[test]
fn a_forced_flag_other_than_0_or_1_is_unexpected() {
    let error = stored_revision(&orders(), revision_row(1, "yes", Some(&[]))).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "revision",
            expected: "a forced flag",
            found: "\"yes\"".to_owned(),
        }
    );
}

#[test]
fn reads_the_revision_history_oldest_first_as_listed() {
    let script_reply = reply(vec![revision_row(1, "0", None), revision_row(3, "1", None)]);

    assert_eq!(
        revision_history(&orders(), script_reply).unwrap(),
        vec![meta(1, false), meta(3, true)]
    );
}

#[test]
fn a_history_row_with_a_descriptor_set_is_unexpected() {
    let error =
        revision_history(&orders(), reply(vec![revision_row(1, "0", Some(b"x"))])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "revisions",
            expected: "no more fields",
            found: "bulk-string(<1 bytes>)".to_owned(),
        }
    );
}

#[test]
fn a_change_list_that_is_not_a_list_of_rows_is_unexpected() {
    let error = contract_changes(reply(vec![
        Value::Int(1),
        reply(vec![text("acme.orders.v1")]),
    ]))
    .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "contracts",
            expected: "an array",
            found: "bulk-string(<14 bytes>)".to_owned(),
        }
    );
}

#[test]
fn a_history_that_is_not_a_list_of_rows_is_unexpected() {
    let error = revision_history(&orders(), reply(vec![Value::Int(1)])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "revisions",
            expected: "an array",
            found: "int(1)".to_owned(),
        }
    );
}
