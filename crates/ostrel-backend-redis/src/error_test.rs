use std::io;

use redis::{ErrorKind, ServerErrorKind};

use super::*;

/// What a [`BackendError`] says about execution, without its source.
#[derive(Debug, PartialEq)]
enum Execution {
    NotExecuted,
    Ambiguous,
    Internal,
}

fn io_failure(kind: io::ErrorKind) -> RedisError {
    RedisError::from(io::Error::from(kind))
}

fn server_failure(kind: ServerErrorKind) -> RedisError {
    RedisError::from((ErrorKind::Server(kind), "rejected by the server"))
}

/// The execution class and the source's full message.
fn classified(error: &BackendError) -> (Execution, String) {
    let (execution, source) = match error {
        BackendError::NotExecuted { source } => (Execution::NotExecuted, source),
        BackendError::Ambiguous { source } => (Execution::Ambiguous, source),
        BackendError::Internal { source } => (Execution::Internal, source),
        BackendError::Conflict { .. } | BackendError::Invalid { .. } => {
            panic!("expected an error with a source, got {error:?}")
        }
    };
    (execution, source.to_string())
}

fn redis_source(error: &BackendError) -> &RedisError {
    let (BackendError::NotExecuted { source }
    | BackendError::Ambiguous { source }
    | BackendError::Internal { source }) = error
    else {
        panic!("expected an error with a source, got {error:?}")
    };
    source.downcast_ref::<RedisError>().unwrap()
}

#[test]
fn a_refused_connection_proves_the_command_was_not_executed() {
    let failure = io_failure(io::ErrorKind::ConnectionRefused);

    assert_eq!(
        classified(&command_failed(failure.clone())),
        (Execution::NotExecuted, failure.to_string())
    );
}

#[test]
fn a_server_that_cannot_accept_writes_yet_did_not_execute_the_command() {
    for kind in [
        ServerErrorKind::ReadOnly,
        ServerErrorKind::BusyLoading,
        ServerErrorKind::MasterDown,
        ServerErrorKind::TryAgain,
    ] {
        let failure = server_failure(kind);

        assert_eq!(
            classified(&command_failed(failure.clone())),
            (Execution::NotExecuted, failure.to_string()),
            "{kind:?}"
        );
    }
}

#[test]
fn a_timeout_after_sending_leaves_the_outcome_unknown() {
    let failure = io_failure(io::ErrorKind::TimedOut);

    assert_eq!(
        classified(&command_failed(failure.clone())),
        (Execution::Ambiguous, failure.to_string())
    );
}

#[test]
fn a_connection_lost_after_sending_leaves_the_outcome_unknown() {
    for kind in [
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::UnexpectedEof,
    ] {
        let failure = io_failure(kind);

        assert_eq!(
            classified(&command_failed(failure.clone())),
            (Execution::Ambiguous, failure.to_string()),
            "{kind:?}"
        );
    }
}

#[test]
fn an_error_reply_is_an_internal_error() {
    for kind in [
        ServerErrorKind::ResponseError,
        ServerErrorKind::NoPerm,
        ServerErrorKind::NoScript,
        ServerErrorKind::ExecAbort,
    ] {
        let failure = server_failure(kind);

        assert_eq!(
            classified(&command_failed(failure.clone())),
            (Execution::Internal, failure.to_string()),
            "{kind:?}"
        );
    }
}

#[test]
fn an_unexpected_reply_is_an_internal_error() {
    for kind in [ErrorKind::UnexpectedReturnType, ErrorKind::Parse] {
        let failure = RedisError::from((kind, "unexpected reply"));

        assert_eq!(
            classified(&command_failed(failure.clone())),
            (Execution::Internal, failure.to_string()),
            "{kind:?}"
        );
    }
}

#[test]
fn the_redis_error_is_kept_as_the_source() {
    let error = command_failed(server_failure(ServerErrorKind::NoPerm));

    assert_eq!(
        redis_source(&error),
        &server_failure(ServerErrorKind::NoPerm)
    );
}

#[test]
fn failing_to_get_a_connection_proves_the_command_was_not_executed() {
    let failure = io_failure(io::ErrorKind::TimedOut);

    let error = connection_unavailable(failure.clone());

    assert_eq!(
        classified(&error),
        (Execution::NotExecuted, failure.to_string())
    );
    assert!(redis_source(&error).is_timeout());
}

#[test]
fn an_adapter_failure_is_an_internal_error_with_it_as_the_source() {
    let error = BackendError::from(RedisBackendError::NotImplemented { method: "admit" });

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::NotImplemented { method: "admit" })
    );
    assert!(!error.is_retryable());
}

#[test]
fn adapter_failures_say_what_went_wrong() {
    assert_eq!(
        RedisBackendError::NotImplemented { method: "admit" }.to_string(),
        "the Redis backend does not implement admit yet"
    );
    assert_eq!(
        RedisBackendError::LayoutUnreadable {
            stored: "x".to_owned()
        }
        .to_string(),
        "the stored backend layout \"x\" is not a layout version"
    );
    assert_eq!(
        RedisBackendError::NoMigrationPath { from: 1, to: 2 }.to_string(),
        "no migration leads from layout 1 to layout 2"
    );
    assert_eq!(
        RedisBackendError::TimeOutOfRange { unix_micros: -1 }.to_string(),
        "Redis time -1 µs is outside the backend time range"
    );
}

#[test]
fn connect_failures_say_what_went_wrong() {
    assert_eq!(
        ConnectError::Unreachable {
            source: io_failure(io::ErrorKind::ConnectionRefused)
        }
        .to_string(),
        "cannot connect to Redis"
    );
    assert_eq!(
        ConnectError::EvictionPolicy {
            policy: "allkeys-lru".to_owned()
        }
        .to_string(),
        "Redis evicts keys under maxmemory-policy `allkeys-lru`, which breaks Ostrel's state; set it to `noeviction`"
    );
    assert_eq!(
        ConnectError::EvictionPolicyUnreadable {
            source: server_failure(ServerErrorKind::ResponseError)
        }
        .to_string(),
        "cannot read Redis maxmemory-policy"
    );
    assert_eq!(
        ConnectError::Command(connection_unavailable(io_failure(
            io::ErrorKind::ConnectionRefused
        )))
        .to_string(),
        "a startup command failed"
    );
    assert_eq!(
        ConnectError::ScriptLoad {
            script: "now",
            source: server_failure(ServerErrorKind::ResponseError)
        }
        .to_string(),
        "cannot load the `now` script into Redis"
    );
}

#[test]
fn a_feature_beyond_the_core_loop_is_an_internal_error_naming_it() {
    let error = BackendError::from(RedisBackendError::Unsupported {
        feature: UnsupportedFeature::Dedup,
    });

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.to_string(),
        "the Redis backend does not support deduplication yet"
    );
}

#[test]
fn every_unsupported_feature_has_its_name() {
    let names = [
        (UnsupportedFeature::Dedup, "deduplication"),
        (UnsupportedFeature::ExactQuotas, "EXACT-mode quotas"),
        (UnsupportedFeature::GroupMaxInFlight, "group_max_in_flight"),
        (UnsupportedFeature::Broadcast, "Broadcast dispatch"),
        (UnsupportedFeature::UnassignedQueue, "the unassigned queue"),
        (UnsupportedFeature::AvoidSession, "avoid_session"),
        (UnsupportedFeature::Retries, "retries and redelivery"),
        (
            UnsupportedFeature::Waiting,
            "waiting for a live registration",
        ),
        (UnsupportedFeature::Streams, "streams"),
        (UnsupportedFeature::RevisionRetention, "revision retention"),
    ];

    for (feature, name) in names {
        assert_eq!(feature.to_string(), name);
    }
}
