use ostrel_backend::BackendError;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::error::RedisBackendError;

const FIRST: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const SECOND: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e70";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn node(id: &str, version: &str, started_at: i64) -> NodeInfo {
    NodeInfo {
        node_id: id.parse().unwrap(),
        version: version.to_owned(),
        started_at: Ts::try_from(started_at).unwrap(),
        counts: None,
        lease_ends_at: None,
    }
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

#[test]
fn a_heartbeat_sends_the_node_its_ttl_and_its_node_lease_entry() {
    let info = node(FIRST, "1.0.0", 5);

    let heartbeat = Heartbeat::new(&info, Duration::from_secs(15)).unwrap();

    assert_eq!(
        heartbeat.args(),
        ScriptArgs::new()
            .text(FIRST)
            .text("1.0.0")
            .text("5")
            .text("15000000")
            .text("NodeLease")
            .text(FIRST)
            .text("")
            .text("")
            .text("")
    );
}

#[test]
fn a_heartbeat_sends_the_counts_of_its_node_and_an_empty_pair_for_none() {
    let counted = NodeInfo {
        counts: Some(NodeCounts {
            connections: 3,
            sessions: 0,
            draining: true,
        }),
        ..node(FIRST, "1.0.0", 5)
    };

    let args = Heartbeat::new(&counted, Duration::from_secs(15))
        .unwrap()
        .args();

    assert_eq!(
        args,
        ScriptArgs::new()
            .text(FIRST)
            .text("1.0.0")
            .text("5")
            .text("15000000")
            .text("NodeLease")
            .text(FIRST)
            .text("3")
            .text("0")
            .text("1")
    );
}

#[test]
fn a_heartbeat_with_a_ttl_the_backend_cannot_represent_is_invalid() {
    let info = node(FIRST, "1.0.0", 5);

    let error = Heartbeat::new(&info, Duration::from_nanos(1_500)).unwrap_err();

    assert_eq!(
        invalid_detail(error),
        "a ttl of 1.5µs is not a whole number of microseconds"
    );
}

#[test]
fn a_stored_heartbeat_is_ok() {
    let info = node(FIRST, "1.0.0", 5);
    let heartbeat = Heartbeat::new(&info, Duration::from_secs(15)).unwrap();

    heartbeat.outcome(Value::Array(vec![text("ok")])).unwrap();
}

#[test]
fn a_heartbeat_ending_beyond_the_time_range_is_invalid() {
    let info = node(FIRST, "1.0.0", 5);
    let heartbeat = Heartbeat::new(&info, Duration::from_secs(15)).unwrap();

    let error = heartbeat
        .outcome(Value::Array(vec![text("beyond_time_range"), Value::Int(9)]))
        .unwrap_err();

    assert_eq!(
        invalid_detail(error),
        "a ttl of 15s from 9 ends beyond the backend time range"
    );
}

#[test]
fn an_unknown_heartbeat_outcome_is_unexpected() {
    let info = node(FIRST, "1.0.0", 5);
    let heartbeat = Heartbeat::new(&info, Duration::from_secs(15)).unwrap();

    let error = heartbeat
        .outcome(Value::Array(vec![text("maybe")]))
        .unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::UnexpectedReply {
            script: "node_heartbeat",
            expected: "a known reply tag",
            found: "\"maybe\"".to_owned(),
        })
    );
}

#[test]
fn a_node_leaving_sends_its_id_and_its_node_lease_entry() {
    assert_eq!(
        node_leave_args(FIRST.parse().unwrap()),
        ScriptArgs::new().text(FIRST).text("NodeLease").text(FIRST)
    );
}

#[test]
fn lists_live_nodes_by_node_id() {
    let reply = Value::Array(vec![
        Value::Array(vec![
            text(SECOND),
            text("1.1.0"),
            Value::Int(7),
            Value::Int(900),
            text("4"),
            text("0"),
            text("1"),
        ]),
        Value::Array(vec![
            text(FIRST),
            text("1.0.0"),
            Value::Int(5),
            Value::Int(800),
            text(""),
            text(""),
            text(""),
        ]),
    ]);

    assert_eq!(
        live_nodes(reply).unwrap(),
        vec![
            NodeInfo {
                lease_ends_at: Some(Ts::try_from(800).unwrap()),
                ..node(FIRST, "1.0.0", 5)
            },
            NodeInfo {
                lease_ends_at: Some(Ts::try_from(900).unwrap()),
                counts: Some(NodeCounts {
                    connections: 4,
                    sessions: 0,
                    draining: true,
                }),
                ..node(SECOND, "1.1.0", 7)
            }
        ]
    );
}

#[test]
fn a_node_row_with_extra_fields_is_unexpected() {
    let reply = Value::Array(vec![Value::Array(vec![
        text(FIRST),
        text("1.0.0"),
        Value::Int(5),
        Value::Int(800),
        text(""),
        text(""),
        text(""),
        text("extra"),
    ])]);

    let error = live_nodes(reply).unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::UnexpectedReply {
            script: "nodes",
            expected: "no more fields",
            found: "bulk-string(<5 bytes>)".to_owned(),
        })
    );
}

#[test]
fn a_node_whose_count_is_not_a_number_is_unexpected() {
    let reply = Value::Array(vec![Value::Array(vec![
        text(FIRST),
        text("1.0.0"),
        Value::Int(5),
        Value::Int(800),
        text("many"),
        text("0"),
        text("0"),
    ])]);

    let error = live_nodes(reply).unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::UnexpectedReply {
            script: "nodes",
            expected: "a count of connections or Sessions",
            found: "nil".to_owned(),
        })
    );
}

fn row_with_counts_and_flag(flag: Option<&str>) -> Value {
    let mut fields = vec![
        text(FIRST),
        text("1.0.0"),
        Value::Int(5),
        Value::Int(800),
        text("1"),
        text("0"),
    ];
    fields.extend(flag.map(text));
    Value::Array(vec![Value::Array(fields)])
}

fn unexpected_reply(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source
        .downcast_ref::<RedisBackendError>()
        .expect("a Redis adapter error")
}

#[test]
fn a_node_whose_draining_flag_is_not_zero_or_one_is_unexpected_and_the_flag_is_shown() {
    for (flag, shown) in [("yes", "\"yes\""), ("2", "\"2\""), ("", "\"\"")] {
        let error = live_nodes(row_with_counts_and_flag(Some(flag))).unwrap_err();

        assert_eq!(
            unexpected_reply(&error),
            &RedisBackendError::UnexpectedReply {
                script: "nodes",
                expected: "a draining flag of 0 or 1",
                found: shown.to_owned(),
            },
            "the flag {flag:?}"
        );
    }
}

#[test]
fn a_node_with_counts_and_no_draining_flag_is_unexpected() {
    let error = live_nodes(row_with_counts_and_flag(None)).unwrap_err();

    assert_eq!(
        unexpected_reply(&error),
        &RedisBackendError::UnexpectedReply {
            script: "nodes",
            expected: "a string",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn a_node_whose_draining_flag_is_zero_or_one_is_listed_with_it() {
    for (flag, draining) in [("0", false), ("1", true)] {
        let listed = live_nodes(row_with_counts_and_flag(Some(flag))).unwrap();

        assert_eq!(
            listed[0].counts,
            Some(NodeCounts {
                connections: 1,
                sessions: 0,
                draining,
            }),
            "the flag {flag:?}"
        );
    }
}

#[test]
fn a_node_list_that_is_not_a_list_of_rows_is_unexpected() {
    let error = live_nodes(Value::Array(vec![text(FIRST)])).unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::UnexpectedReply {
            script: "nodes",
            expected: "an array",
            found: format!("bulk-string(<{} bytes>)", FIRST.len()),
        })
    );
}
