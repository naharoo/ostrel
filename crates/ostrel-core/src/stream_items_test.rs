use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, RejectReason};
use ostrel_registry::schema_validation::PayloadSchema;

use super::*;
use crate::test_support::orders_revision;

const CONTRACT: &str = r#"
import "buf/validate/validate.proto";
message Named { string id = 1 [(buf.validate.field).string.min_len = 3]; }
service Named1 { rpc Create(Named) returns (Named); }
"#;

fn schema() -> PayloadSchema {
    let revision = orders_revision(CONTRACT, 1);
    let pool = prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref())
        .expect("the descriptor set decodes");
    PayloadSchema::new(
        pool.get_message_by_name("acme.orders.v1.Named")
            .expect("Named is declared"),
    )
    .expect("the schema is built")
}

fn rules(max_item_bytes: u64, max_items: Option<u64>, validate: bool) -> ItemRules {
    ItemRules {
        max_item_bytes,
        max_items,
        validate,
        schema: schema(),
    }
}

/// An encoded `Named` whose id is `id`.
fn named(id: &str) -> Vec<u8> {
    let mut encoded = vec![0x0a, u8::try_from(id.len()).expect("a short id")];
    encoded.extend_from_slice(id.as_bytes());
    encoded
}

fn judge(rules: ItemRules, sender: Sender) -> ItemJudge {
    ItemJudge::new(rules, sender, 0)
}

#[test]
fn an_item_at_the_size_limit_passes_and_one_byte_over_is_too_large() {
    let mut judge = judge(rules(7, None, true), Sender::Caller);

    assert_eq!(judge.judge(&named("abcde")), Ok(()), "7 bytes");
    assert_eq!(
        judge.judge(&named("abcdef")),
        Err(Violation::TooLarge { size: 8, limit: 7 })
    );
}

#[test]
fn the_count_limit_lets_that_many_items_through_and_refuses_the_next() {
    let mut judge = judge(rules(100, Some(2), true), Sender::Caller);

    assert_eq!(judge.judge(&named("abc")), Ok(()));
    assert_eq!(judge.judge(&named("abc")), Ok(()));
    assert_eq!(
        judge.judge(&named("abc")),
        Err(Violation::TooMany { limit: 2 })
    );
}

#[test]
fn items_counted_before_the_judge_count_against_the_limit() {
    let mut judge = ItemJudge::new(rules(100, Some(2), true), Sender::Caller, 1);

    assert_eq!(judge.judge(&named("abc")), Ok(()));
    assert_eq!(
        judge.judge(&named("abc")),
        Err(Violation::TooMany { limit: 2 })
    );
}

#[test]
fn no_count_limit_means_any_number_of_items() {
    let mut judge = judge(rules(100, None, true), Sender::Responder);

    for _ in 0..1000 {
        assert_eq!(judge.judge(&named("abc")), Ok(()));
    }
}

#[test]
fn an_item_that_was_refused_is_not_counted() {
    let mut judge = judge(rules(100, Some(1), true), Sender::Caller);

    assert!(judge.judge(&named("a")).is_err(), "breaks min_len");
    assert!(judge.judge(&[0xff, 0xff, 0xff]).is_err(), "does not decode");
    assert_eq!(judge.judge(&named("abc")), Ok(()), "the first item taken");
}

#[test]
fn the_size_is_judged_before_the_count_and_the_count_before_the_message() {
    let mut judge = judge(rules(5, Some(1), true), Sender::Caller);
    assert_eq!(judge.judge(&named("abc")), Ok(()));

    assert_eq!(
        judge.judge(&[0xff; 9]),
        Err(Violation::TooLarge { size: 9, limit: 5 }),
        "too large and too many and undecodable: the size"
    );
    assert_eq!(
        judge.judge(&[0xff; 3]),
        Err(Violation::TooMany { limit: 1 }),
        "too many and undecodable: the count"
    );
}

#[test]
fn an_item_that_does_not_decode_is_invalid_whether_or_not_the_op_validates() {
    for validate in [true, false] {
        let mut judge = judge(rules(100, None, validate), Sender::Caller);

        assert_eq!(
            judge.judge(&[0xff, 0xff, 0xff]),
            Err(Violation::Invalid {
                detail:
                    "payload does not decode: failed to decode Protobuf message: invalid varint"
                        .to_owned()
            }),
            "validate {validate}"
        );
    }
}

#[test]
fn an_item_that_breaks_a_rule_is_invalid_only_where_the_op_validates() {
    let breaking = named("a");

    assert_eq!(
        judge(rules(100, None, true), Sender::Caller).judge(&breaking),
        Err(Violation::Invalid {
            detail: "payload breaks its validation rules: id: value length must be at least 3 characters (string.min_len)"
                .to_owned()
        })
    );
    assert_eq!(
        judge(rules(100, None, false), Sender::Caller).judge(&breaking),
        Ok(())
    );
}

fn outcome(
    code: OutcomeCode,
    reject_reason: RejectReason,
    detail: &str,
    detail_code: &str,
) -> Outcome {
    Outcome {
        code: code.into(),
        reject_reason: reject_reason.into(),
        detail: detail.to_owned(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

#[test]
fn a_caller_that_breaks_the_policy_ends_its_stream_rejected() {
    let judge = judge(rules(7, Some(2), true), Sender::Caller);

    assert_eq!(
        judge.outcome(&Violation::TooLarge { size: 8, limit: 7 }),
        outcome(
            OutcomeCode::Rejected,
            RejectReason::PayloadTooLarge,
            "an item of 8 bytes is over the limit of 7 bytes",
            ""
        )
    );
    assert_eq!(
        judge.outcome(&Violation::TooMany { limit: 2 }),
        outcome(
            OutcomeCode::Rejected,
            RejectReason::PayloadTooLarge,
            "the caller sent more than the 2 items the op allows",
            "MAX_ITEMS"
        )
    );
    assert_eq!(
        judge.outcome(&Violation::Invalid {
            detail: "bad".to_owned()
        }),
        outcome(
            OutcomeCode::Rejected,
            RejectReason::InvalidArgument,
            "bad",
            ""
        )
    );
}

#[test]
fn a_responder_that_breaks_the_policy_ends_its_stream_responder_failed() {
    let judge = judge(rules(7, Some(2), true), Sender::Responder);

    assert_eq!(
        judge.outcome(&Violation::TooLarge { size: 8, limit: 7 }),
        outcome(
            OutcomeCode::ResponderFailed,
            RejectReason::Unspecified,
            "an item of 8 bytes is over the limit of 7 bytes",
            "PAYLOAD_TOO_LARGE"
        )
    );
    assert_eq!(
        judge.outcome(&Violation::TooMany { limit: 2 }),
        outcome(
            OutcomeCode::ResponderFailed,
            RejectReason::Unspecified,
            "the responder sent more than the 2 items the op allows",
            "MAX_ITEMS"
        )
    );
    assert_eq!(
        judge.outcome(&Violation::Invalid {
            detail: "bad".to_owned()
        }),
        outcome(
            OutcomeCode::ResponderFailed,
            RejectReason::Unspecified,
            "bad",
            "INVALID_RESPONSE"
        )
    );
}
