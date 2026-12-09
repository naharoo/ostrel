use std::time::Duration;

use ostrel_proto::identifiers::{NodeId, RegId};
use ostrel_proto::ostrel::gateway::v1::{AppError, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;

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
        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        queue_expires_at: later(),
    };

    assert!(next.ends_attempt());
}

#[test]
fn redeliver_advances_the_current_attempt() {
    let next = Next::Redeliver {
        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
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

const NON_TERMINAL: [CallState; 5] = [
    CallState::Admitted,
    CallState::Waiting,
    CallState::Queued,
    CallState::Running,
    CallState::Backoff,
];

#[test]
fn only_a_completed_call_is_terminal() {
    assert!(CallState::Completed.is_terminal());
    for state in NON_TERMINAL {
        assert!(!state.is_terminal(), "{state:?}");
    }
}

#[test]
fn a_state_filter_on_one_state_matches_only_that_state() {
    let running = StateFilter::Is(CallState::Running);

    assert!(running.matches(CallState::Running));
    assert!(!running.matches(CallState::Queued));
    assert!(!running.matches(CallState::Completed));
}

#[test]
fn the_non_terminal_state_filter_matches_every_state_but_completed() {
    for state in NON_TERMINAL {
        assert!(StateFilter::NonTerminal.matches(state), "{state:?}");
    }
    assert!(!StateFilter::NonTerminal.matches(CallState::Completed));
}

#[test]
fn a_call_filter_without_fields_matches_every_state() {
    assert_eq!(CallFilter::default().state, None::<StateFilter>);
}

#[test]
fn the_size_of_an_ok_is_the_length_of_its_response() {
    let result = AttemptResult::Ok {
        result: Bytes::from_static(b"12345"),
    };

    assert_eq!(result.size(), 5);
}

#[test]
fn the_size_of_a_declared_error_is_the_length_of_its_blob() {
    let result = AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from_static(b"1234567")),
        retryable: false,
    };

    assert_eq!(result.size(), 7);
}

#[test]
fn a_failure_and_a_cancel_acknowledgement_have_no_size() {
    let failed = AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: String::new(),
    };

    assert_eq!((failed.size(), AttemptResult::Cancelled.size()), (0, 0));
}

#[test]
fn a_continuation_names_its_time_and_refuses_one_beyond_the_range() {
    let at = |micros: i64| Ts::try_from(micros).unwrap();
    let limit = at(MAX_BACKEND_TIME_MICROS);
    let beyond = at(MAX_BACKEND_TIME_MICROS + 1);

    assert_eq!(Next::Final.time(), None);
    assert_eq!(Next::RetryAt(limit).time(), Some(limit));
    assert_eq!(Next::StopAndRetryAt(limit).time(), Some(limit));
    assert_eq!(
        Next::Redeliver {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: limit
        }
        .time(),
        Some(limit)
    );
    assert_eq!(Next::RetryAt(limit).check_range(), Ok(()));
    for next in [
        Next::RetryAt(beyond),
        Next::StopAndRetryAt(beyond),
        Next::Redeliver {
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: beyond,
        },
    ] {
        assert_eq!(
            next.check_range(),
            Err(NextError::BeyondTimeRange { at: beyond }),
            "{next:?}"
        );
    }
}

#[test]
fn a_time_is_in_the_range_up_to_its_end_and_not_after() {
    let at = |micros: i64| Ts::try_from(micros).unwrap();
    let beyond = at(MAX_BACKEND_TIME_MICROS + 1);

    assert_eq!(check_time_range(at(0)), Ok(()));
    assert_eq!(check_time_range(at(MAX_BACKEND_TIME_MICROS)), Ok(()));
    assert_eq!(
        check_time_range(beyond),
        Err(BeyondTimeRange { at: beyond })
    );
    assert_eq!(
        BeyondTimeRange { at: beyond }.to_string(),
        format!("the time {beyond} is beyond the backend time range")
    );
}

fn span(last_byte: u8) -> SpanId {
    SpanId::try_from([0, 0, 0, 0, 0, 0, 0, last_byte]).unwrap()
}

fn claiming(max: u32, attempt_span_ids: Vec<SpanId>) -> ClaimRequest {
    ClaimRequest {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
        reg_id: RegId::generate(),
        session_id: SessionId::try_from("session-1").unwrap(),
        node_id: NodeId::generate(),
        max,
        lease_ttl: Duration::from_secs(30),
        attempt_span_ids,
    }
}

#[test]
fn a_claim_with_one_span_id_per_invocation_it_may_take_is_accepted() {
    assert_eq!(
        claiming(3, vec![span(1), span(2), span(3)]).check_span_ids(),
        Ok(())
    );
}

#[test]
fn a_claim_with_fewer_span_ids_than_invocations_it_may_take_is_refused() {
    assert_eq!(
        claiming(3, vec![span(1), span(2)]).check_span_ids(),
        Err(ClaimSpanIdsError::Count { max: 3, given: 2 })
    );
}

#[test]
fn a_claim_with_more_span_ids_than_invocations_it_may_take_is_refused() {
    assert_eq!(
        claiming(1, vec![span(1), span(2)]).check_span_ids(),
        Err(ClaimSpanIdsError::Count { max: 1, given: 2 })
    );
}

#[test]
fn a_claim_that_gives_one_span_id_to_two_attempts_is_refused() {
    assert_eq!(
        claiming(3, vec![span(1), span(2), span(1)]).check_span_ids(),
        Err(ClaimSpanIdsError::Repeated { span_id: span(1) })
    );
}

#[test]
fn a_claim_sent_again_with_other_span_ids_is_the_same_claim() {
    let sent = claiming(2, vec![span(1), span(2)]);
    let again = ClaimRequest {
        attempt_span_ids: vec![span(3), span(4)],
        ..sent.clone()
    };

    assert!(sent.is_the_same_claim_as(&again));
}

#[test]
fn a_claim_that_differs_in_any_other_field_is_another_claim() {
    let sent = claiming(2, vec![span(1), span(2)]);
    let others = [
        ClaimRequest {
            claim_id: ClaimId::try_from("claim-2").unwrap(),
            ..sent.clone()
        },
        ClaimRequest {
            reg_id: RegId::generate(),
            ..sent.clone()
        },
        ClaimRequest {
            session_id: SessionId::try_from("session-2").unwrap(),
            ..sent.clone()
        },
        ClaimRequest {
            node_id: NodeId::generate(),
            ..sent.clone()
        },
        ClaimRequest {
            max: 3,
            ..sent.clone()
        },
        ClaimRequest {
            lease_ttl: Duration::from_secs(31),
            ..sent.clone()
        },
    ];

    for other in others {
        assert!(!sent.is_the_same_claim_as(&other), "{other:?}");
    }
}

#[test]
fn a_claim_span_id_error_becomes_an_invalid_backend_error() {
    let error = crate::BackendError::from(ClaimSpanIdsError::Count { max: 3, given: 2 });

    assert!(
        matches!(&error, crate::BackendError::Invalid { detail } if detail == "a claim of up to 3 invocations carries 2 span ids, one for each"),
        "{error:?}"
    );
}

fn admitted(call_id: CallId) -> NewCall {
    NewCall {
        call_id,
        op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            request: b"request".to_vec(),
            ..CallRecordInit::default()
        },
        deadline: later(),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: span(1),
    }
}

#[test]
fn an_admission_sent_again_with_another_span_id_is_the_same_call() {
    let sent = admitted(CallId::generate());
    let again = NewCall {
        span_id: span(2),
        ..sent.clone()
    };

    assert!(sent.is_the_same_call_as(&again));
}

#[test]
fn an_admission_that_differs_in_any_other_field_is_another_call() {
    let sent = admitted(CallId::generate());
    let others = [
        admitted(CallId::generate()),
        NewCall {
            op: "acme.orders.v1.Orders/Ship".parse().unwrap(),
            ..sent.clone()
        },
        NewCall {
            record: CallRecordInit {
                request: b"another".to_vec(),
                ..sent.record.clone()
            },
            ..sent.clone()
        },
        NewCall {
            deadline: Ts::try_from(3_000_000).unwrap(),
            ..sent.clone()
        },
        NewCall {
            dispatch_grace: Duration::from_secs(6),
            ..sent.clone()
        },
        NewCall {
            dedup: Some(DedupSpec::of("scope", "key", [1; 32])),
            ..sent.clone()
        },
        NewCall {
            quotas: vec![QuotaCheck::Concurrency {
                name: "q".to_owned(),
                key_hash: [2; 32],
                max_in_flight: 1,
            }],
            ..sent.clone()
        },
    ];

    for other in others {
        assert!(!sent.is_the_same_call_as(&other), "{other:?}");
    }
}
