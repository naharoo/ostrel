use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlob, AttemptResult, CallState, StatusPolicy};
use ostrel_gateway_proto::detail_code::INVALID_RESPONSE;

use super::*;
use crate::test_seal::seal_rig;

fn home(encrypt_payloads: bool) -> ResultHome {
    home_due(
        encrypt_payloads,
        Ts::try_from(1_800_000_000_000_000).expect("a time"),
    )
}

fn home_due(encrypt_payloads: bool, deadline: Ts) -> ResultHome {
    ResultHome {
        op_id: "acme.orders.v1.Orders/Create".to_owned(),
        tenant: "acme".to_owned(),
        encrypt_payloads,
        deadline,
    }
}

#[tokio::test]
async fn a_declared_error_the_blob_cannot_decode_to_is_a_failure_and_never_recorded_in_the_clear() {
    let rig = seal_rig();

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from_static(b"\xff\xff not an AppError")),
            retryable: false,
        },
    )
    .await;

    assert_eq!(
        sealed,
        Ok(AttemptResult::Failed {
            detail: "the declared error cannot be read".to_owned(),
            detail_code: INVALID_RESPONSE.to_owned(),
        })
    );
    assert_eq!(rig.provider.asked(), 0);
}

#[tokio::test]
async fn an_empty_response_of_a_call_that_encrypts_is_sealed_and_opens_empty() {
    let rig = seal_rig();

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::Ok {
            result: Bytes::new(),
        },
    )
    .await
    .expect("the empty response seals");
    let AttemptResult::Ok { result } = sealed else {
        panic!("a response stays a response: {sealed:?}");
    };

    assert_ne!(result, Bytes::new(), "an envelope is never empty");
    assert_eq!(
        open_response(&Opening::once(&rig.seal), &home(true), "call-1", result).await,
        Ok(Bytes::new())
    );
}

#[tokio::test]
async fn a_response_a_call_kept_empty_is_no_envelope_and_opens_as_none() {
    let rig = seal_rig();

    assert_eq!(
        open_response(
            &Opening::once(&rig.seal),
            &home(true),
            "call-1",
            Bytes::new()
        )
        .await,
        Ok(Bytes::new())
    );
    assert_eq!(rig.provider.asked(), 0);
}

#[tokio::test]
async fn a_declared_error_with_an_empty_payload_is_sealed_and_opens_empty() {
    let rig = seal_rig();
    let error = AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: Vec::new(),
        retryable: false,
        message: "none left".to_owned(),
    };

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from(error.encode_to_vec())),
            retryable: false,
        },
    )
    .await
    .expect("the declared error seals");
    let AttemptResult::AppError { err, .. } = sealed else {
        panic!("a declared error stays one: {sealed:?}");
    };
    let stored = err.app_error(false).expect("the blob is an AppError");

    assert_ne!(
        stored.payload,
        Vec::<u8>::new(),
        "an envelope is never empty"
    );
    let opened = open_outcome(
        &Opening::once(&rig.seal),
        &home(true),
        "call-1",
        Outcome {
            app_error: Some(stored),
            ..Outcome::default()
        },
    )
    .await
    .expect("the stored payload opens");
    assert_eq!(opened.app_error, Some(error));
}

mod a_key_that_comes_late {
    use std::sync::Arc;
    use std::time::Duration;

    use ostrel_crypto::ProviderError;
    use ostrel_gateway_proto::ostrel::gateway::v1::AppError;

    use super::*;
    use crate::test_backend::FakeBackend;
    use crate::test_seal::{SealRig, reading_rig};
    use crate::test_support::{auto_local_clock, backend_clock};

    const KEY_UNAVAILABLE: &str = "KEY_UNAVAILABLE";
    const RESPONSE: &[u8] = b"the response marker";
    const ERROR_PAYLOAD: &[u8] = b"the error payload marker";

    fn unavailable() -> ProviderError {
        ProviderError::Unavailable {
            reason: "no route".to_owned(),
        }
    }

    async fn node_clock() -> (NodeClock, Ts) {
        let backend = FakeBackend::new(backend_clock());
        let clock = NodeClock::sync(
            auto_local_clock() as Arc<dyn ostrel_backend::Clock>,
            &backend,
        )
        .await
        .expect("the fake Backend answers its time");
        let now = clock.backend_now().expect("a time");
        (clock, now)
    }

    fn due(now: Ts, by: Duration) -> ResultHome {
        home_due(
            true,
            Ts::try_from(now.unix_micros() + i64::try_from(by.as_micros()).expect("a duration"))
                .expect("an instant"),
        )
    }

    async fn stored_response(rig: &SealRig) -> Bytes {
        let sealed = seal_result(
            &rig.seal,
            &home(true),
            "call-1",
            AttemptResult::Ok {
                result: Bytes::from_static(RESPONSE),
            },
        )
        .await
        .expect("the response seals");
        let AttemptResult::Ok { result } = sealed else {
            panic!("a response stays a response: {sealed:?}");
        };
        result
    }

    async fn stored_error(rig: &SealRig) -> Outcome {
        let sealed = seal_result(
            &rig.seal,
            &home(true),
            "call-1",
            AttemptResult::AppError {
                err: AppErrorBlob(Bytes::from(
                    AppError {
                        r#type: "acme.orders.v1.OutOfStock".to_owned(),
                        payload: ERROR_PAYLOAD.to_vec(),
                        retryable: false,
                        message: "no stock left".to_owned(),
                    }
                    .encode_to_vec(),
                )),
                retryable: false,
            },
        )
        .await
        .expect("the declared error seals");
        let AttemptResult::AppError { err, .. } = sealed else {
            panic!("a declared error stays one: {sealed:?}");
        };
        Outcome {
            app_error: Some(err.app_error(false).expect("the blob is an AppError")),
            ..Outcome::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn is_asked_again_and_the_response_opens() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let stored = stored_response(&sealing).await;
        reading
            .provider
            .fail_next_unwraps([unavailable(), unavailable()]);
        let (clock, now) = node_clock().await;

        let opened = open_response(
            &Opening::waiting(&reading.seal, &clock),
            &due(now, Duration::from_secs(30)),
            "call-1",
            stored,
        )
        .await;

        assert_eq!(
            opened.expect("the response opens"),
            Bytes::from_static(RESPONSE)
        );
        assert_eq!(reading.provider.unwrapped(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn is_asked_again_and_the_declared_error_opens() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let stored = stored_error(&sealing).await;
        reading.provider.fail_next_unwraps([unavailable()]);
        let (clock, now) = node_clock().await;

        let opened = open_outcome(
            &Opening::waiting(&reading.seal, &clock),
            &due(now, Duration::from_secs(30)),
            "call-1",
            stored,
        )
        .await
        .expect("the declared error opens");

        assert_eq!(
            opened.app_error.map(|error| error.payload),
            Some(ERROR_PAYLOAD.to_vec())
        );
        assert_eq!(reading.provider.unwrapped(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn is_asked_again_and_the_branch_opens() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let payload = stored_response(&sealing).await;
        reading.provider.fail_next_unwraps([unavailable()]);
        let (clock, now) = node_clock().await;

        let opened = open_branch(
            &Opening::waiting(&reading.seal, &clock),
            &due(now, Duration::from_secs(30)),
            "call-1",
            BranchResult {
                group: "eu".to_owned(),
                outcome: Some(Outcome::default()),
                payload: payload.to_vec(),
            },
        )
        .await;

        assert_eq!(opened.payload, RESPONSE.to_vec());
        assert_eq!(
            opened.outcome.map(|outcome| outcome.detail_code),
            Some(String::new())
        );
        assert_eq!(reading.provider.unwrapped(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn is_asked_for_until_a_wait_would_leave_under_a_try_floor_of_the_calls_deadline() {
        for (due_ms, unwraps) in [(1000, 19), (999, 18)] {
            let sealing = seal_rig();
            let reading = reading_rig(&sealing);
            let stored = stored_response(&sealing).await;
            reading.provider.fail_next_unwraps(vec![unavailable(); 100]);
            let (clock, now) = node_clock().await;

            let failed = open_response(
                &Opening::waiting(&reading.seal, &clock),
                &due(now, Duration::from_millis(due_ms)),
                "call-1",
                stored,
            )
            .await
            .expect_err("the key never comes");

            assert!(failed.is_transient(), "{due_ms} ms");
            assert_eq!(reading.provider.unwrapped(), unwraps, "{due_ms} ms");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_branch_whose_key_never_comes_is_told_key_unavailable_with_no_payload() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let payload = stored_response(&sealing).await;
        reading.provider.fail_next_unwraps(vec![unavailable(); 100]);
        let (clock, now) = node_clock().await;

        let opened = open_branch(
            &Opening::waiting(&reading.seal, &clock),
            &due(now, Duration::from_secs(1)),
            "call-1",
            BranchResult {
                group: "eu".to_owned(),
                outcome: Some(Outcome::default()),
                payload: payload.to_vec(),
            },
        )
        .await;

        assert_eq!(opened.payload, Vec::<u8>::new());
        assert_eq!(
            opened.outcome.map(|outcome| outcome.detail_code),
            Some(KEY_UNAVAILABLE.to_owned())
        );
        assert_eq!(reading.provider.unwrapped(), 19);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_key_is_not_asked_for_again() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let stored = stored_response(&sealing).await;
        reading.provider.fail_next_unwraps([ProviderError::Refused {
            reason: "key disabled".to_owned(),
        }]);
        let (clock, now) = node_clock().await;

        let failed = open_response(
            &Opening::waiting(&reading.seal, &clock),
            &due(now, Duration::from_secs(30)),
            "call-1",
            stored,
        )
        .await
        .expect_err("the key is refused");

        assert!(!failed.is_transient());
        assert_eq!(reading.provider.unwrapped(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn is_not_waited_for_where_the_reader_reads_once() {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        let stored = stored_response(&sealing).await;
        reading.provider.fail_next_unwraps([unavailable()]);

        let failed = open_response(&Opening::once(&reading.seal), &home(true), "call-1", stored)
            .await
            .expect_err("the key is not there at the one try");

        assert!(failed.is_transient());
        assert_eq!(reading.provider.unwrapped(), 1);
    }
}

#[test]
fn the_home_of_a_status_is_the_op_tenant_encryption_and_deadline_it_names() {
    for encrypt_payloads in [true, false] {
        let deadline = Ts::try_from(1_800_000_000_000_001).expect("a time");
        let status = CallStatus {
            op_id: "acme.orders.v1.Orders/Create".to_owned(),
            tenant: "acme".to_owned(),
            policy: Some(StatusPolicy {
                dispatch: 1,
                timeout_ms: 1_000,
                encrypt_payloads,
            }),
            state: CallState::Running,
            deadline,
            cancel_requested: false,
            progress: None,
            outcome: None,
            unicast: None,
            decided_outcome: None,
            attempts: 0,
        };

        assert_eq!(
            ResultHome::of_status(&status),
            home_due(encrypt_payloads, deadline)
        );
    }
}

#[test]
fn the_home_of_a_status_without_a_policy_encrypts_nothing() {
    let status = CallStatus {
        op_id: "acme.orders.v1.Orders/Create".to_owned(),
        tenant: "acme".to_owned(),
        policy: None,
        state: CallState::Running,
        deadline: Ts::try_from(1).expect("a time"),
        cancel_requested: false,
        progress: None,
        outcome: None,
        unicast: None,
        decided_outcome: None,
        attempts: 0,
    };

    assert!(!ResultHome::of_status(&status).encrypt_payloads());
}
