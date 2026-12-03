use std::error::Error as _;

use super::*;

fn cause() -> BoxError {
    "connection refused".into()
}

fn not_executed() -> BackendError {
    BackendError::NotExecuted { source: cause() }
}

fn ambiguous() -> BackendError {
    BackendError::Ambiguous { source: cause() }
}

fn conflict() -> BackendError {
    BackendError::Conflict {
        detail: "layout version 2 expected, found 1".to_owned(),
    }
}

fn invalid() -> BackendError {
    BackendError::Invalid {
        detail: "value of 9000000 bytes exceeds max_value_bytes".to_owned(),
    }
}

fn internal() -> BackendError {
    BackendError::Internal { source: cause() }
}

#[test]
fn not_executed_is_retryable() {
    assert!(not_executed().is_retryable());
}

#[test]
fn ambiguous_is_retryable() {
    assert!(ambiguous().is_retryable());
}

#[test]
fn conflict_is_not_retryable() {
    assert!(!conflict().is_retryable());
}

#[test]
fn invalid_is_not_retryable() {
    assert!(!invalid().is_retryable());
}

#[test]
fn internal_is_not_retryable() {
    assert!(!internal().is_retryable());
}

#[test]
fn not_executed_proves_not_executed() {
    assert!(not_executed().proves_not_executed());
}

#[test]
fn ambiguous_does_not_prove_not_executed() {
    assert!(!ambiguous().proves_not_executed());
}

#[test]
fn conflict_does_not_prove_not_executed() {
    assert!(!conflict().proves_not_executed());
}

#[test]
fn invalid_does_not_prove_not_executed() {
    assert!(!invalid().proves_not_executed());
}

#[test]
fn internal_does_not_prove_not_executed() {
    assert!(!internal().proves_not_executed());
}

#[test]
fn not_executed_keeps_its_source() {
    assert_eq!(
        not_executed().source().map(ToString::to_string),
        Some("connection refused".to_owned())
    );
}

#[test]
fn ambiguous_keeps_its_source() {
    assert_eq!(
        ambiguous().source().map(ToString::to_string),
        Some("connection refused".to_owned())
    );
}

#[test]
fn internal_keeps_its_source() {
    assert_eq!(
        internal().source().map(ToString::to_string),
        Some("connection refused".to_owned())
    );
}

#[test]
fn conflict_displays_its_detail() {
    assert_eq!(
        conflict().to_string(),
        "backend conflict: layout version 2 expected, found 1"
    );
}

#[test]
fn invalid_displays_its_detail() {
    assert_eq!(
        invalid().to_string(),
        "backend rejected the request as invalid: value of 9000000 bytes exceeds max_value_bytes"
    );
}
