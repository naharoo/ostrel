use super::*;

fn cause() -> BoxError {
    "no connection".into()
}

#[test]
fn a_failure_to_answer_is_traced_to_its_shard_in_either_kind() {
    for error in [
        BackendError::NotExecuted { source: cause() },
        BackendError::Ambiguous { source: cause() },
    ] {
        let traced = traced_to(ShardIndex::new(2), error);

        assert_eq!(ShardUnanswered::of(&traced), Some(ShardIndex::new(2)));
    }
}

#[test]
fn the_traced_cause_says_which_shard_and_keeps_the_cause_under_it() {
    let traced = traced_to(
        ShardIndex::new(1),
        BackendError::NotExecuted { source: cause() },
    );

    let BackendError::NotExecuted { source } = traced else {
        panic!("a failure to answer stays what it was");
    };
    assert_eq!(source.to_string(), "shard 1 did not answer");
    assert_eq!(
        source.source().map(ToString::to_string),
        Some("no connection".to_owned())
    );
}

#[test]
fn any_other_failure_is_not_traced() {
    for error in [
        BackendError::Internal { source: cause() },
        BackendError::Invalid {
            detail: "bad".to_owned(),
        },
        BackendError::Conflict {
            detail: "taken".to_owned(),
        },
    ] {
        let kept = traced_to(ShardIndex::new(1), error);

        assert_eq!(ShardUnanswered::of(&kept), None);
    }
}

#[test]
fn a_failure_no_sharded_backend_traced_names_no_shard() {
    let plain = BackendError::NotExecuted { source: cause() };

    assert_eq!(ShardUnanswered::of(&plain), None);
}
