use super::*;

fn call_id() -> CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap()
}

fn other_call_id() -> CallId {
    "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70".parse().unwrap()
}

fn group_branch(name: &str) -> Branch {
    Branch::Group(name.parse().unwrap())
}

fn attempt(number: u32) -> AttemptNumber {
    AttemptNumber::try_from(number).unwrap()
}

#[test]
fn attempt_number_rejects_zero() {
    assert_eq!(AttemptNumber::try_from(0), Err(AttemptNumberError::Zero));
}

#[test]
fn attempt_number_accepts_one() {
    assert_eq!(attempt(1).get(), 1);
}

#[test]
fn attempt_number_accepts_maximum() {
    assert_eq!(attempt(u32::MAX).get(), u32::MAX);
}

#[test]
fn first_attempt_number_is_one() {
    assert_eq!(AttemptNumber::FIRST, attempt(1));
}

#[test]
fn attempt_numbers_order_numerically() {
    assert!(attempt(2) < attempt(10));
}

#[test]
fn attempt_number_displays_as_decimal() {
    assert_eq!(attempt(42).to_string(), "42");
}

#[test]
fn attempt_ref_of_unicast_call_has_unicast_branch() {
    let attempt_ref = AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };

    assert_eq!(attempt_ref.branch.to_string(), "");
}

#[test]
fn attempt_refs_with_same_parts_are_equal() {
    let first = AttemptRef {
        call_id: call_id(),
        branch: group_branch("eu"),
        attempt: attempt(2),
    };
    let second = AttemptRef {
        call_id: call_id(),
        branch: group_branch("eu"),
        attempt: attempt(2),
    };

    assert_eq!(first, second);
}

#[test]
fn attempt_refs_differ_by_call() {
    let first = AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: attempt(1),
    };
    let second = AttemptRef {
        call_id: other_call_id(),
        branch: Branch::Unicast,
        attempt: attempt(1),
    };

    assert_ne!(first, second);
}

#[test]
fn attempt_refs_differ_by_branch() {
    let first = AttemptRef {
        call_id: call_id(),
        branch: group_branch("eu"),
        attempt: attempt(1),
    };
    let second = AttemptRef {
        call_id: call_id(),
        branch: group_branch("us"),
        attempt: attempt(1),
    };

    assert_ne!(first, second);
}

#[test]
fn attempt_refs_differ_by_attempt_number() {
    let first = AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: attempt(1),
    };
    let second = AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: attempt(2),
    };

    assert_ne!(first, second);
}
