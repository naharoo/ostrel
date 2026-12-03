use std::io;

use redis::{ErrorKind, ServerErrorKind};

use super::*;

fn io_failure(kind: io::ErrorKind) -> RedisError {
    RedisError::from(io::Error::from(kind))
}

fn server_failure(kind: ServerErrorKind) -> RedisError {
    RedisError::from((ErrorKind::Server(kind), "rejected by the server"))
}

fn redis_source(error: &BackendError) -> &RedisError {
    let source = match error {
        BackendError::NotExecuted { source }
        | BackendError::Ambiguous { source }
        | BackendError::Internal { source } => source,
        BackendError::Conflict { .. } | BackendError::Invalid { .. } => {
            panic!("expected an error with a source, got {error:?}")
        }
    };
    source.downcast_ref::<RedisError>().unwrap()
}

#[test]
fn a_refused_connection_proves_the_command_was_not_executed() {
    let error = command_failed(io_failure(io::ErrorKind::ConnectionRefused));

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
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
        let error = command_failed(server_failure(kind));

        assert!(
            matches!(error, BackendError::NotExecuted { .. }),
            "{kind:?}: {error:?}"
        );
    }
}

#[test]
fn a_timeout_after_sending_leaves_the_outcome_unknown() {
    let error = command_failed(io_failure(io::ErrorKind::TimedOut));

    assert!(matches!(error, BackendError::Ambiguous { .. }), "{error:?}");
}

#[test]
fn a_connection_lost_after_sending_leaves_the_outcome_unknown() {
    for kind in [
        io::ErrorKind::BrokenPipe,
        io::ErrorKind::ConnectionReset,
        io::ErrorKind::UnexpectedEof,
    ] {
        let error = command_failed(io_failure(kind));

        assert!(
            matches!(error, BackendError::Ambiguous { .. }),
            "{kind:?}: {error:?}"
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
        let error = command_failed(server_failure(kind));

        assert!(
            matches!(error, BackendError::Internal { .. }),
            "{kind:?}: {error:?}"
        );
    }
}

#[test]
fn an_unexpected_reply_is_an_internal_error() {
    for kind in [ErrorKind::UnexpectedReturnType, ErrorKind::Parse] {
        let error = command_failed(RedisError::from((kind, "unexpected reply")));

        assert!(
            matches!(error, BackendError::Internal { .. }),
            "{kind:?}: {error:?}"
        );
    }
}

#[test]
fn the_redis_error_is_kept_as_the_source() {
    let error = command_failed(server_failure(ServerErrorKind::NoPerm));

    assert_eq!(
        redis_source(&error).kind(),
        ErrorKind::Server(ServerErrorKind::NoPerm)
    );
}

#[test]
fn failing_to_get_a_connection_proves_the_command_was_not_executed() {
    let error = connection_unavailable(io_failure(io::ErrorKind::TimedOut));

    assert!(
        matches!(error, BackendError::NotExecuted { .. }),
        "{error:?}"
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
        ConnectError::ScriptLoad {
            script: "now",
            source: server_failure(ServerErrorKind::ResponseError)
        }
        .to_string(),
        "cannot load the `now` script into Redis"
    );
}
