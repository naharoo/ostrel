use std::time::Duration;

use std::num::NonZeroU64;

use ostrel_backend::types::{ReportId, ReportedProgress, SessionId};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, NodeId};
use ostrel_proto::ostrel::gateway::v1::Progress;
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::ttl::TtlError;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn entry(lease_ttl: Duration) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: AttemptRef {
            call_id: CALL.parse::<CallId>().unwrap(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2).unwrap(),
        },
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NODE.parse::<NodeId>().unwrap(),
        lease_ttl,
        progress: None,
    }
}

fn report() -> Progress {
    Progress {
        percent: Some(40),
        message: "40% done".to_owned(),
        at: None,
    }
}

fn reported(id: u64, progress: Progress) -> ReportedProgress {
    ReportedProgress {
        id: ReportId::from_nonzero(NonZeroU64::new(id).unwrap()),
        progress,
    }
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn states(rows: Vec<Value>) -> Value {
    Value::Array(vec![text("renewed"), Value::Array(rows)])
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn every_entry_is_sent_with_its_attempt_new_home_lease_ttl_report_and_report_id() {
    let entries = [
        entry(Duration::from_secs(30)),
        AttemptProgress {
            progress: Some(reported(5, report())),
            ..entry(Duration::from_millis(1_500))
        },
        AttemptProgress {
            progress: Some(reported(18_446_744_073_709_551_615, Progress::default())),
            ..entry(Duration::from_secs(1))
        },
    ];

    let renewing = Renewing::new(&entries).unwrap();

    let attempt = |args: ScriptArgs| args.text(CALL).text("").text(2).text("s1").text(NODE);
    assert_eq!(
        renewing.args(),
        attempt(
            attempt(
                attempt(ScriptArgs::new().text(3))
                    .text(30_000_000)
                    .text("0")
                    .bytes(&[])
                    .text("0")
            )
            .text(1_500_000)
            .text("1")
            .bytes(&report().encode_to_vec())
            .text("5")
        )
        .text(1_000_000)
        .text("1")
        .bytes(&[])
        .text("18446744073709551615")
    );
}

#[test]
fn an_unusable_lease_ttl_in_any_entry_refuses_the_whole_heartbeat() {
    let cases = [
        (Duration::ZERO, TtlError::Zero),
        (
            Duration::from_nanos(1),
            TtlError::NotWholeMicroseconds {
                ttl: Duration::from_nanos(1),
            },
        ),
    ];

    for (lease_ttl, error) in cases {
        let entries = [entry(Duration::from_secs(30)), entry(lease_ttl)];

        assert_eq!(Renewing::new(&entries).unwrap_err(), error);
    }
}

#[test]
fn no_entries_renew_nothing() {
    let renewing = Renewing::new(&[]).unwrap();

    assert_eq!(renewing.args(), ScriptArgs::new().text(0));
    assert_eq!(renewing.states(states(Vec::new())).unwrap(), Vec::new());
}

#[test]
fn every_entry_has_its_state_in_order() {
    let entries = [
        entry(Duration::from_secs(30)),
        entry(Duration::from_secs(30)),
        entry(Duration::from_secs(30)),
    ];
    let renewing = Renewing::new(&entries).unwrap();

    let read = renewing
        .states(states(vec![
            Value::Array(vec![text("running")]),
            Value::Array(vec![text("cancel_requested"), text("caller gave up")]),
            Value::Array(vec![text("gone")]),
        ]))
        .unwrap();

    assert_eq!(
        read,
        vec![
            AttemptState::Running,
            AttemptState::CancelRequested {
                reason: "caller gave up".to_owned()
            },
            AttemptState::Gone,
        ]
    );
}

#[test]
fn a_lease_ending_beyond_the_time_range_refuses_the_heartbeat_naming_its_ttl() {
    let entries = [
        entry(Duration::from_secs(30)),
        entry(Duration::from_secs(60)),
    ];
    let renewing = Renewing::new(&entries).unwrap();

    let error = renewing
        .states(Value::Array(vec![
            text("beyond_time_range"),
            Value::Int(2),
            Value::Int(1_000),
        ]))
        .unwrap_err();

    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    assert_eq!(
        detail,
        "a ttl of 60s from 1000 ends beyond the backend time range"
    );
}

#[test]
fn a_reply_that_does_not_name_an_entry_or_has_another_count_of_states_is_unexpected() {
    let entries = [entry(Duration::from_secs(30))];
    let renewing = Renewing::new(&entries).unwrap();
    let cases = [
        (
            Value::Array(vec![
                text("beyond_time_range"),
                Value::Int(2),
                Value::Int(1_000),
            ]),
            "the number of a heartbeat entry",
            "int(2)",
        ),
        (
            states(Vec::new()),
            "one state per heartbeat entry",
            "int(0)",
        ),
        (
            states(vec![Value::Array(vec![text("paused")])]),
            "a known reply tag",
            "bulk-string('\"paused\"')",
        ),
        (
            Value::Array(vec![text("refused")]),
            "a known reply tag",
            "bulk-string('\"refused\"')",
        ),
    ];

    for (reply, expected, found) in cases {
        let error = renewing.states(reply).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "progress",
                expected,
                found: found.to_owned(),
            }
        );
    }
}

#[test]
fn a_report_is_sent_without_the_time_the_entry_carried() {
    let carried = Progress {
        at: Some(prost_types::Timestamp {
            seconds: 9,
            nanos: 0,
        }),
        ..report()
    };
    let entries = [AttemptProgress {
        progress: Some(reported(5, carried)),
        ..entry(Duration::from_secs(30))
    }];

    let args = Renewing::new(&entries).unwrap().args();

    let expected = AttemptProgress {
        progress: Some(reported(5, report())),
        ..entry(Duration::from_secs(30))
    };
    assert_eq!(args, Renewing::new(&[expected]).unwrap().args());
}
