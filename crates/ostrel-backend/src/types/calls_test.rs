use ostrel_proto::ostrel::gateway::v1::{AppError, Outcome, OutcomeCode};
use prost::Message as _;

use super::*;

fn later() -> Ts {
    Ts::try_from(2_000_000).unwrap()
}

fn cancelled() -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        ..Outcome::default()
    }
}

#[test]
fn final_ends_the_attempt() {
    assert!(Next::Final.ends_attempt());
}

#[test]
fn final_keeps_the_current_attempt() {
    assert!(!Next::Final.advances_current_attempt());
}

#[test]
fn retry_at_ends_the_attempt() {
    assert!(Next::RetryAt(later()).ends_attempt());
}

#[test]
fn retry_at_advances_the_current_attempt() {
    assert!(Next::RetryAt(later()).advances_current_attempt());
}

#[test]
fn redeliver_ends_the_attempt() {
    let next = Next::Redeliver {
        queue_expires_at: later(),
    };

    assert!(next.ends_attempt());
}

#[test]
fn redeliver_advances_the_current_attempt() {
    let next = Next::Redeliver {
        queue_expires_at: later(),
    };

    assert!(next.advances_current_attempt());
}

#[test]
fn stop_keeps_the_attempt_live() {
    let next = Next::Stop {
        pending_outcome: cancelled(),
    };

    assert!(!next.ends_attempt());
}

#[test]
fn stop_keeps_the_current_attempt() {
    let next = Next::Stop {
        pending_outcome: cancelled(),
    };

    assert!(!next.advances_current_attempt());
}

#[test]
fn stop_and_retry_at_keeps_the_attempt_live() {
    assert!(!Next::StopAndRetryAt(later()).ends_attempt());
}

#[test]
fn stop_and_retry_at_advances_the_current_attempt() {
    assert!(Next::StopAndRetryAt(later()).advances_current_attempt());
}

fn out_of_stock(retryable: bool) -> AppError {
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: b"enveloped details".to_vec(),
        retryable,
        message: "out of stock".to_owned(),
    }
}

fn blob(error: &AppError) -> AppErrorBlob {
    AppErrorBlob(Bytes::from(error.encode_to_vec()))
}

#[test]
fn an_app_error_blob_reads_as_its_app_error_with_the_payload_as_stored() {
    for retryable in [false, true] {
        assert_eq!(
            blob(&out_of_stock(retryable)).app_error(retryable),
            Ok(out_of_stock(retryable))
        );
    }
}

#[test]
fn an_app_error_blob_that_is_no_encoded_app_error_is_refused() {
    let truncated = AppErrorBlob(Bytes::from_static(&[0x0a, 0x05, b'a']));

    assert_eq!(
        truncated.app_error(false),
        Err(AppErrorBlobError::Undecodable)
    );
}

#[test]
fn an_app_error_blob_without_an_error_type_is_refused() {
    let untyped = AppError {
        r#type: String::new(),
        ..out_of_stock(false)
    };

    assert_eq!(
        blob(&untyped).app_error(false),
        Err(AppErrorBlobError::NoType)
    );
    assert_eq!(
        AppErrorBlob(Bytes::new()).app_error(false),
        Err(AppErrorBlobError::NoType),
        "empty bytes decode as an AppError without a type"
    );
}

#[test]
fn an_app_error_blob_must_agree_with_its_result_on_retryable() {
    assert_eq!(
        blob(&out_of_stock(true)).app_error(false),
        Err(AppErrorBlobError::RetryableMismatch {
            blob: true,
            result: false,
        })
    );
}

#[test]
fn app_error_blob_errors_say_what_is_wrong() {
    assert_eq!(
        AppErrorBlobError::Undecodable.to_string(),
        "an app error blob is not an encoded AppError"
    );
    assert_eq!(
        AppErrorBlobError::NoType.to_string(),
        "an app error blob names no error type"
    );
    assert_eq!(
        AppErrorBlobError::RetryableMismatch {
            blob: true,
            result: false,
        }
        .to_string(),
        "an app error blob says retryable is true but its result says false"
    );
}
