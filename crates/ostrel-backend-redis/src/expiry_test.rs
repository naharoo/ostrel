use ostrel_proto::identifiers::NodeId;

use super::*;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn attempt(branch: Branch, number: u32) -> AttemptRef {
    AttemptRef {
        call_id: call_id(),
        branch,
        attempt: AttemptNumber::try_from(number).unwrap(),
    }
}

fn blue() -> Branch {
    "blue".parse().unwrap()
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn an_expiry_id_names_its_subject() {
    let node_id: NodeId = NODE.parse().unwrap();
    let cases = [
        (ExpirySubject::Node(node_id), NODE.to_owned()),
        (ExpirySubject::Call(call_id()), CALL.to_owned()),
        (
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: Branch::Unicast,
            },
            format!("{CALL}|"),
        ),
        (
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: blue(),
            },
            format!("{CALL}|blue"),
        ),
        (
            ExpirySubject::Attempt(attempt(Branch::Unicast, 2)),
            format!("{CALL}||2"),
        ),
        (
            ExpirySubject::Attempt(attempt(blue(), 3)),
            format!("{CALL}|blue|3"),
        ),
    ];

    for (subject, id) in cases {
        assert_eq!(expiry_id(&subject).as_str(), id);
    }
}

#[test]
fn an_entry_reads_its_subject_back_from_its_id() {
    let node_id: NodeId = NODE.parse().unwrap();
    let cases = [
        (ExpiryKind::NodeLease, ExpirySubject::Node(node_id)),
        (ExpiryKind::CallDeadline, ExpirySubject::Call(call_id())),
        (
            ExpiryKind::RetryDue,
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: Branch::Unicast,
            },
        ),
        (
            ExpiryKind::RetryDue,
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: blue(),
            },
        ),
        (
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(attempt(Branch::Unicast, 1)),
        ),
        (
            ExpiryKind::Queue,
            ExpirySubject::Attempt(attempt(blue(), 7)),
        ),
    ];

    for (kind, subject) in cases {
        let id = expiry_id(&subject);

        let entry = expired(kind, id.as_str()).unwrap();

        assert_eq!(entry, Expired::new(id, kind, subject).unwrap());
    }
}

#[test]
fn an_id_that_names_no_subject_of_its_kind_is_unreadable() {
    let cases = [
        (ExpiryKind::NodeLease, CALL.to_owned()),
        (ExpiryKind::NodeLease, format!("{NODE}|")),
        (ExpiryKind::CallDeadline, "c_not-a-uuid".to_owned()),
        (ExpiryKind::CallDeadline, format!("{CALL}|blue")),
        (ExpiryKind::RetryDue, CALL.to_owned()),
        (ExpiryKind::RetryDue, format!("{CALL}|Blue")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|0")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|two")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|1|1")),
        (ExpiryKind::Dispatch, String::new()),
    ];

    for (kind, id) in cases {
        assert_eq!(
            expired(kind, &id),
            Err(RedisBackendError::ExpiryIdUnreadable {
                kind,
                id: id.clone()
            }),
            "{kind} {id:?}"
        );
    }
}

#[test]
fn an_unreadable_id_is_reported_with_its_kind() {
    let error = RedisBackendError::ExpiryIdUnreadable {
        kind: ExpiryKind::NodeLease,
        id: "x".to_owned(),
    };

    assert_eq!(
        error.to_string(),
        "the NodeLease expiry entry \"x\" names no NodeLease subject"
    );
}

#[test]
fn a_claim_sends_the_kind_the_batch_the_claim_ttl_in_microseconds_and_the_claim_id() {
    let claim_id = ClaimId::try_from("reaper-1").unwrap();
    let claim = ExpiryClaim::new(
        ExpiryKind::NodeLease,
        10,
        Duration::from_secs(30),
        &claim_id,
    )
    .unwrap();

    assert_eq!(
        claim.args(),
        ScriptArgs::new()
            .text("NodeLease")
            .text("10")
            .text("30000000")
            .text("reaper-1")
    );
}

#[test]
fn a_release_sends_its_kind_and_claim_id() {
    let claim_id = ClaimId::try_from("reaper-1").unwrap();

    assert_eq!(
        ExpiryRelease::new(ExpiryKind::Wait, &claim_id).args(),
        ScriptArgs::new().text("Wait").text("reaper-1")
    );
}

#[test]
fn a_claim_of_no_entries_is_invalid() {
    let claim_id = ClaimId::generate();
    let error =
        ExpiryClaim::new(ExpiryKind::NodeLease, 0, Duration::from_secs(30), &claim_id).unwrap_err();

    assert_eq!(
        invalid_detail(error),
        "a claim of expired entries needs a batch of at least one"
    );
}

#[test]
fn a_claim_ttl_the_backend_cannot_represent_is_invalid() {
    let claim_id = ClaimId::generate();
    let error = ExpiryClaim::new(ExpiryKind::NodeLease, 1, Duration::ZERO, &claim_id).unwrap_err();

    assert_eq!(invalid_detail(error), "a ttl must be longer than zero");
}

#[test]
fn reads_the_claimed_entries_in_order() {
    let claim_id = ClaimId::generate();
    let claim = ExpiryClaim::new(
        ExpiryKind::CallDeadline,
        10,
        Duration::from_secs(30),
        &claim_id,
    )
    .unwrap();
    let other: CallId = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70".parse().unwrap();

    let claimed = claim
        .claimed(Value::Array(vec![
            text("claimed"),
            Value::Array(vec![text(&other.to_string()), text(CALL)]),
        ]))
        .unwrap();

    let subjects: Vec<_> = claimed
        .iter()
        .map(|entry| entry.subject().clone())
        .collect();
    assert_eq!(
        subjects,
        [ExpirySubject::Call(other), ExpirySubject::Call(call_id())]
    );
}

#[test]
fn a_claimed_entry_with_an_unreadable_id_fails_the_claim() {
    let claim_id = ClaimId::generate();
    let claim = ExpiryClaim::new(
        ExpiryKind::NodeLease,
        10,
        Duration::from_secs(30),
        &claim_id,
    )
    .unwrap();

    let error = claim
        .claimed(Value::Array(vec![
            text("claimed"),
            Value::Array(vec![text("not-a-node")]),
        ]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::ExpiryIdUnreadable {
            kind: ExpiryKind::NodeLease,
            id: "not-a-node".to_owned(),
        }
    );
}

#[test]
fn a_claim_ttl_ending_beyond_the_time_range_is_invalid() {
    let claim_id = ClaimId::generate();
    let claim = ExpiryClaim::new(
        ExpiryKind::NodeLease,
        10,
        Duration::from_secs(30),
        &claim_id,
    )
    .unwrap();

    let error = claim
        .claimed(Value::Array(vec![
            text("beyond_time_range"),
            Value::Int(77),
        ]))
        .unwrap_err();

    assert_eq!(
        invalid_detail(error),
        "a ttl of 30s from 77 ends beyond the backend time range"
    );
}

#[test]
fn an_unknown_claim_outcome_is_unexpected() {
    let claim_id = ClaimId::generate();
    let claim = ExpiryClaim::new(
        ExpiryKind::NodeLease,
        10,
        Duration::from_secs(30),
        &claim_id,
    )
    .unwrap();

    let error = claim
        .claimed(Value::Array(vec![text("nothing")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "claim_expired",
            expected: "a known reply tag",
            found: "bulk-string('\"nothing\"')".to_owned(),
        }
    );
}

fn expiry_ids(ids: &[&str]) -> Vec<ExpiryId> {
    ids.iter()
        .map(|id| ExpiryId::try_from(*id).unwrap())
        .collect()
}

#[test]
fn an_ack_is_sent_as_its_kind_its_claim_and_the_ids_it_removes() {
    let ids = expiry_ids(&[CALL, "c_other"]);
    let claim = ClaimId::try_from("reaper-1").unwrap();

    assert_eq!(
        ExpiryAck::new(ExpiryKind::CallDeadline, &claim, &ids).map(|ack| ack.args()),
        Some(
            ScriptArgs::new()
                .text("CallDeadline")
                .text("reaper-1")
                .text(2)
                .text(CALL)
                .text("c_other")
        )
    );
}

#[test]
fn an_ack_of_no_ids_has_nothing_to_send() {
    let claim = ClaimId::try_from("reaper-1").unwrap();
    assert_eq!(ExpiryAck::new(ExpiryKind::Queue, &claim, &[]), None);
}

#[test]
fn an_ack_replies_acked() {
    assert_eq!(acknowledged(Value::Array(vec![text("acked")])).unwrap(), ());
}

#[test]
fn an_unknown_ack_reply_is_unexpected() {
    let error = acknowledged(Value::Array(vec![text("nothing")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "ack_expired",
            expected: "a known reply tag",
            found: "bulk-string('\"nothing\"')".to_owned(),
        }
    );
}
