use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::error::RedisBackendError;
use crate::keys::KeyPrefix;

const RETENTION: Retention = Retention {
    audit: Duration::from_secs(3_600),
    revisions: NonZeroU32::MIN.saturating_add(4),
    revision_age: Duration::from_secs(90),
};

fn keys() -> Keys {
    Keys::new(KeyPrefix::new("test:").unwrap())
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

fn sweeping(kind: SweepKind, batch: u32) -> Sweeping {
    Sweeping::new(kind, batch, &keys(), &RETENTION)
        .unwrap()
        .unwrap()
}

#[test]
fn calls_results_and_nodes_are_swept_by_their_scripts_in_batches() {
    let cases = [
        (SweepKind::Calls, ScriptName::SweepCalls),
        (SweepKind::Results, ScriptName::SweepResults),
        (SweepKind::Nodes, ScriptName::SweepNodes),
        (SweepKind::Dedup, ScriptName::SweepDedup),
        (SweepKind::Quotas, ScriptName::SweepQuotas),
    ];

    for (kind, script) in cases {
        let sweeping = sweeping(kind, 25);

        assert_eq!(
            (sweeping.script(), sweeping.args()),
            (script, &ScriptArgs::new().text(25)),
            "{kind:?}"
        );
    }
}

#[test]
fn registrations_are_swept_with_the_channel_their_membership_changes_are_published_on() {
    let sweeping = sweeping(SweepKind::Registrations, 1);

    assert_eq!(
        (sweeping.script(), sweeping.args()),
        (
            ScriptName::SweepRegistrations,
            &ScriptArgs::new().text(1).text("test:membership")
        )
    );
}

#[test]
fn deks_the_backend_never_stores_have_nothing_to_sweep() {
    assert_eq!(
        Sweeping::new(SweepKind::Deks, 10, &keys(), &RETENTION),
        Ok(None)
    );
}

#[test]
fn audit_events_are_swept_by_their_own_script_with_the_retention_in_microseconds() {
    let sweeping = Sweeping::new(SweepKind::Audit, 7, &keys(), &RETENTION)
        .unwrap()
        .unwrap();

    assert_eq!(
        (sweeping.script(), sweeping.args()),
        (
            ScriptName::SweepAudit,
            &ScriptArgs::new().text(7).text(3_600_000_000_u64)
        )
    );
}

#[test]
fn streams_are_swept_by_their_own_script() {
    let sweeping = Sweeping::new(SweepKind::Streams, 7, &keys(), &RETENTION)
        .unwrap()
        .unwrap();

    assert_eq!(
        (sweeping.script(), sweeping.args()),
        (ScriptName::SweepStreams, &ScriptArgs::new().text(7))
    );
}

#[test]
fn revisions_are_swept_by_their_script_given_the_count_and_the_age_in_microseconds() {
    let sweeping = sweeping(SweepKind::Revisions, 7);

    assert_eq!(
        (sweeping.script(), sweeping.args()),
        (
            ScriptName::SweepRevisions,
            &ScriptArgs::new().text(7).text(5).text(90_000_000)
        )
    );
}

#[test]
fn a_sweep_of_no_records_is_invalid_whatever_its_kind() {
    for kind in [
        SweepKind::Calls,
        SweepKind::Results,
        SweepKind::Registrations,
        SweepKind::Nodes,
        SweepKind::Revisions,
        SweepKind::Dedup,
        SweepKind::Streams,
        SweepKind::Quotas,
        SweepKind::Deks,
        SweepKind::Audit,
    ] {
        let error = Sweeping::new(kind, 0, &keys(), &RETENTION).unwrap_err();

        assert_eq!(error, SweepError::NoBatch, "{kind:?}");
        assert_eq!(
            invalid_detail(BackendError::from(error)),
            "a sweep needs a batch of at least one"
        );
    }
}

#[test]
fn a_sweep_replies_how_many_records_it_deleted() {
    let sweeping = sweeping(SweepKind::Calls, 10);

    assert_eq!(
        sweeping
            .swept(Value::Array(vec![text("swept"), Value::Int(7)]))
            .unwrap(),
        7
    );
}

#[test]
fn an_unknown_or_negative_sweep_reply_is_unexpected() {
    let sweeping = sweeping(SweepKind::Nodes, 10);
    let cases = [
        (
            Value::Array(vec![text("nothing")]),
            "a known reply tag",
            "\"nothing\"",
        ),
        (
            Value::Array(vec![text("swept"), Value::Int(-1)]),
            "u64",
            "int(-1)",
        ),
        (
            Value::Array(vec![text("swept"), Value::Int(1), Value::Int(2)]),
            "no more fields",
            "int(2)",
        ),
    ];

    for (reply, expected, found) in cases {
        let error = sweeping.swept(reply).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "sweep_nodes",
                expected,
                found: found.to_owned(),
            }
        );
    }
}
