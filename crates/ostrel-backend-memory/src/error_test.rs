use super::*;

#[test]
fn a_method_not_implemented_yet_is_an_internal_backend_error() {
    let error = BackendError::from(MemoryBackendError::NotImplemented {
        method: "put_revision",
    });

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(&MemoryBackendError::NotImplemented {
            method: "put_revision"
        })
    );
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

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(&MemoryBackendError::StatePoisoned)
    );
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

#[test]
fn an_unsupported_feature_is_an_internal_backend_error_that_is_not_retried() {
    let error = BackendError::from(MemoryBackendError::Unsupported {
        feature: UnsupportedFeature::Broadcast,
    });

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<MemoryBackendError>(),
        Some(&MemoryBackendError::Unsupported {
            feature: UnsupportedFeature::Broadcast
        })
    );
    assert!(!error.is_retryable());
}

#[test]
fn unsupported_names_the_feature() {
    let named = [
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

    for (feature, name) in named {
        assert_eq!(
            MemoryBackendError::Unsupported { feature }.to_string(),
            format!("the memory backend does not support {name} yet")
        );
    }
}
