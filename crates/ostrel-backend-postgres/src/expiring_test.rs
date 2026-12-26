use ostrel_backend::BackendError;
use ostrel_backend::types::{Expired, ExpiryId, ExpiryKind, ExpirySubject};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_values::NodeId;

use super::*;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn blue() -> Branch {
    "blue".parse().unwrap()
}

fn attempt(branch: Branch, number: u32) -> ExpirySubject {
    ExpirySubject::Attempt(AttemptRef {
        call_id: call_id(),
        branch,
        attempt: AttemptNumber::try_from(number).unwrap(),
    })
}

fn entry(kind: ExpiryKind, id: &str, subject: ExpirySubject) -> Expired {
    Expired::new(ExpiryId::try_from(id).unwrap(), kind, subject).unwrap()
}

#[test]
fn an_id_is_read_back_as_the_subject_its_kind_is_about() {
    let node_id: NodeId = NODE.parse().unwrap();
    let cases = [
        (
            ExpiryKind::NodeLease,
            NODE.to_owned(),
            ExpirySubject::Node(node_id),
        ),
        (
            ExpiryKind::Dispatch,
            CALL.to_owned(),
            ExpirySubject::Call(call_id()),
        ),
        (
            ExpiryKind::RetryDue,
            format!("{CALL}|"),
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: Branch::Unicast,
            },
        ),
        (
            ExpiryKind::RetryDue,
            format!("{CALL}|blue"),
            ExpirySubject::Branch {
                call_id: call_id(),
                branch: blue(),
            },
        ),
        (
            ExpiryKind::AttemptLease,
            format!("{CALL}||1"),
            attempt(Branch::Unicast, 1),
        ),
        (
            ExpiryKind::Queue,
            format!("{CALL}|blue|12"),
            attempt(blue(), 12),
        ),
    ];

    for (kind, id, subject) in cases {
        assert_eq!(
            expired(kind, &id).unwrap(),
            entry(kind, &id, subject),
            "{kind} {id}"
        );
    }
}

#[test]
fn an_id_that_is_not_the_text_of_a_subject_of_its_kind_is_unreadable() {
    let unreadable = [
        (ExpiryKind::NodeLease, String::new()),
        (ExpiryKind::NodeLease, CALL.to_owned()),
        (ExpiryKind::NodeLease, format!("{NODE}|")),
        (ExpiryKind::Dispatch, "not-a-call".to_owned()),
        (ExpiryKind::Dispatch, format!("{CALL}|")),
        (ExpiryKind::RetryDue, CALL.to_owned()),
        (ExpiryKind::RetryDue, format!("{CALL}|blue|1")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|0")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|one")),
        (ExpiryKind::AttemptLease, format!("{CALL}|blue|1|2")),
    ];

    for (kind, id) in unreadable {
        assert_eq!(
            expired(kind, &id).unwrap_err(),
            PostgresBackendError::ExpiryIdUnreadable {
                kind,
                id: id.clone()
            },
            "{kind} {id:?}"
        );
    }
}

#[test]
fn a_batch_of_none_is_invalid_and_any_other_batch_is_itself() {
    let detail = "a sweep needs a batch of at least one";

    assert!(matches!(
        positive_batch(0, "a sweep"),
        Err(BackendError::Invalid { detail: found }) if found == detail
    ));
    assert_eq!(positive_batch(1, "a sweep").unwrap(), 1);
    assert_eq!(
        positive_batch(u32::MAX, "a sweep").unwrap(),
        i64::from(u32::MAX)
    );
}
