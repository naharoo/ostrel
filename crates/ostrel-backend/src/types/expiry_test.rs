use std::collections::BTreeSet;

use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_values::NodeId;

use super::*;

fn call_id() -> CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

fn node_id() -> NodeId {
    "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

fn expiry_id() -> ExpiryId {
    ExpiryId::try_from("entry-1").unwrap()
}

fn node_subject() -> ExpirySubject {
    ExpirySubject::Node(node_id())
}

fn call_subject() -> ExpirySubject {
    ExpirySubject::Call(call_id())
}

fn branch_subject() -> ExpirySubject {
    ExpirySubject::Branch {
        call_id: call_id(),
        branch: Branch::Unicast,
    }
}

fn attempt_subject() -> ExpirySubject {
    ExpirySubject::Attempt(AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    })
}

#[test]
fn expiry_kind_all_lists_eleven_distinct_kinds() {
    let distinct: BTreeSet<ExpiryKind> = ExpiryKind::ALL.into_iter().collect();

    assert_eq!(distinct.len(), 11);
}

#[test]
fn expiry_kind_names_match_the_expiry_index_key_names() {
    let names: Vec<&str> = ExpiryKind::ALL.into_iter().map(ExpiryKind::name).collect();

    assert_eq!(
        names,
        [
            "NodeLease",
            "Dispatch",
            "AttemptLease",
            "AttemptTimeout",
            "Progress",
            "StopGrace",
            "Queue",
            "Wait",
            "RetryDue",
            "CallDeadline",
            "StreamIdle",
        ]
    );
}

#[test]
fn expiry_kind_displays_its_name() {
    assert_eq!(ExpiryKind::CallDeadline.to_string(), "CallDeadline");
}

#[test]
fn node_lease_expires_a_node() {
    assert_eq!(
        ExpiryKind::NodeLease.subject_kind(),
        ExpirySubjectKind::Node
    );
}

#[test]
fn attempt_expiry_kinds_expire_an_attempt() {
    let kinds = [
        ExpiryKind::AttemptLease,
        ExpiryKind::AttemptTimeout,
        ExpiryKind::Progress,
        ExpiryKind::StopGrace,
        ExpiryKind::Queue,
    ];

    for kind in kinds {
        assert_eq!(kind.subject_kind(), ExpirySubjectKind::Attempt, "{kind}");
    }
}

#[test]
fn call_expiry_kinds_expire_a_call() {
    let kinds = [
        ExpiryKind::Dispatch,
        ExpiryKind::Wait,
        ExpiryKind::CallDeadline,
        ExpiryKind::StreamIdle,
    ];

    for kind in kinds {
        assert_eq!(kind.subject_kind(), ExpirySubjectKind::Call, "{kind}");
    }
}

#[test]
fn retry_due_expires_a_branch() {
    assert_eq!(
        ExpiryKind::RetryDue.subject_kind(),
        ExpirySubjectKind::Branch
    );
}

#[test]
fn expiry_subjects_report_their_kind() {
    assert_eq!(node_subject().kind(), ExpirySubjectKind::Node);
    assert_eq!(call_subject().kind(), ExpirySubjectKind::Call);
    assert_eq!(branch_subject().kind(), ExpirySubjectKind::Branch);
    assert_eq!(attempt_subject().kind(), ExpirySubjectKind::Attempt);
}

#[test]
fn expired_accepts_the_subject_of_every_kind() {
    for kind in ExpiryKind::ALL {
        let subject = match kind.subject_kind() {
            ExpirySubjectKind::Node => node_subject(),
            ExpirySubjectKind::Call => call_subject(),
            ExpirySubjectKind::Branch => branch_subject(),
            ExpirySubjectKind::Attempt => attempt_subject(),
        };

        let expired = Expired::new(expiry_id(), kind, subject.clone()).unwrap();

        assert_eq!(expired.id(), &expiry_id());
        assert_eq!(expired.kind(), kind);
        assert_eq!(expired.subject(), &subject);
    }
}

#[test]
fn expired_rejects_a_call_subject_for_a_queue_entry() {
    assert_eq!(
        Expired::new(expiry_id(), ExpiryKind::Queue, call_subject()),
        Err(ExpiredError::SubjectMismatch {
            kind: ExpiryKind::Queue,
            expected: ExpirySubjectKind::Attempt,
            found: ExpirySubjectKind::Call,
        })
    );
}

#[test]
fn expired_rejects_an_attempt_subject_for_a_node_lease() {
    assert_eq!(
        Expired::new(expiry_id(), ExpiryKind::NodeLease, attempt_subject()),
        Err(ExpiredError::SubjectMismatch {
            kind: ExpiryKind::NodeLease,
            expected: ExpirySubjectKind::Node,
            found: ExpirySubjectKind::Attempt,
        })
    );
}

#[test]
fn expired_rejects_a_call_subject_for_retry_due() {
    assert_eq!(
        Expired::new(expiry_id(), ExpiryKind::RetryDue, call_subject()),
        Err(ExpiredError::SubjectMismatch {
            kind: ExpiryKind::RetryDue,
            expected: ExpirySubjectKind::Branch,
            found: ExpirySubjectKind::Call,
        })
    );
}

#[test]
fn expired_rejects_a_branch_subject_for_a_call_deadline() {
    assert_eq!(
        Expired::new(expiry_id(), ExpiryKind::CallDeadline, branch_subject()),
        Err(ExpiredError::SubjectMismatch {
            kind: ExpiryKind::CallDeadline,
            expected: ExpirySubjectKind::Call,
            found: ExpirySubjectKind::Branch,
        })
    );
}

#[test]
fn expired_rejects_a_node_subject_for_an_attempt_lease() {
    assert_eq!(
        Expired::new(expiry_id(), ExpiryKind::AttemptLease, node_subject()),
        Err(ExpiredError::SubjectMismatch {
            kind: ExpiryKind::AttemptLease,
            expected: ExpirySubjectKind::Attempt,
            found: ExpirySubjectKind::Node,
        })
    );
}

#[test]
fn sweep_kind_all_lists_ten_distinct_kinds() {
    let distinct: BTreeSet<SweepKind> = SweepKind::ALL.into_iter().collect();

    assert_eq!(distinct.len(), 10);
}
