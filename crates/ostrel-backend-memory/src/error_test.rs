use super::*;

#[test]
fn a_method_not_implemented_yet_is_an_internal_backend_error() {
    let error = BackendError::from(MemoryBackendError::NotImplemented {
        method: "put_revision",
    });

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert!(matches!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(MemoryBackendError::NotImplemented {
            method: "put_revision"
        })
    ));
}

#[test]
fn a_method_not_implemented_yet_is_not_retried() {
    let error = BackendError::from(MemoryBackendError::NotImplemented { method: "admit" });

    assert!(!error.is_retryable());
    assert!(!error.proves_not_executed());
}

#[test]
fn a_poisoned_state_is_an_internal_backend_error() {
    let error = BackendError::from(MemoryBackendError::StatePoisoned);

    assert!(matches!(error, BackendError::Internal { .. }));
    assert!(!error.is_retryable());
}

#[test]
fn not_implemented_names_the_method() {
    assert_eq!(
        MemoryBackendError::NotImplemented { method: "admit" }.to_string(),
        "the memory backend does not implement admit yet"
    );
}

#[test]
fn state_poisoned_says_the_state_may_be_inconsistent() {
    assert_eq!(
        MemoryBackendError::StatePoisoned.to_string(),
        "the memory backend state may be inconsistent: a transition panicked while holding it"
    );
}
