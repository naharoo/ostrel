use std::sync::Arc;

use super::*;
use crate::ManualClock;
use crate::conformance::recording_backend::RecordingBackend;

const ASYNC_METHODS: [&str; 50] = [
    "now",
    "layout_version",
    "migrate",
    "put_revision",
    "delete_contract",
    "contracts",
    "revision",
    "revisions",
    "node_heartbeat",
    "node_leave",
    "nodes",
    "acquire_sampler",
    "release_sampler",
    "cluster_counts",
    "register",
    "renew",
    "deregister",
    "members",
    "registrations",
    "admit",
    "wait",
    "dispatch",
    "dispatch_and_claim",
    "claim_invocations",
    "complete",
    "resolve",
    "progress",
    "cancel",
    "call",
    "call_status",
    "calls",
    "result",
    "branch_results",
    "dedup_record",
    "grant",
    "stream_state",
    "append",
    "read",
    "streaming_calls_of",
    "claim_expired",
    "release_expired",
    "ack_expired",
    "sweep",
    "subscribe",
    "unsubscribe",
    "notify",
    "put_dek",
    "dek",
    "append_audit",
    "audit",
];

fn recording_backend() -> RecordingBackend {
    RecordingBackend::new(Arc::new(ManualClock::new(Ts::UNIX_EPOCH)))
}

#[tokio::test]
async fn calls_every_async_method_once_in_declaration_order() {
    let backend = recording_backend();

    call_every_method(&backend).await;

    assert_eq!(backend.calls(), ASYNC_METHODS);
}

#[tokio::test]
async fn names_each_call_after_the_method_it_called() {
    let backend = recording_backend();

    let called = call_every_method(&backend).await;

    let methods: Vec<&str> = called.iter().map(|call| call.method).collect();
    assert_eq!(methods, ASYNC_METHODS);
}

#[tokio::test]
async fn keeps_each_methods_success_or_error() {
    let backend = recording_backend();

    let called = call_every_method(&backend).await;

    let succeeded: Vec<&str> = called
        .iter()
        .filter(|call| call.result.is_ok())
        .map(|call| call.method)
        .collect();
    assert_eq!(
        succeeded,
        vec![
            "now",
            "claim_invocations",
            "claim_expired",
            "release_expired",
            "subscribe",
            "notify"
        ]
    );
    let nodes = called.iter().find(|call| call.method == "nodes").unwrap();
    assert!(matches!(
        &nodes.result,
        Err(BackendError::Invalid { detail }) if detail == "nodes is not scripted"
    ));
}
