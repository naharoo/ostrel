//! What the generated handler trait lets a handler say: an error that is retryable or carries a message, its
//! cancellation, and what it reads of its attempt; and an integer key of 0 that is a key. A scenario scripts the
//! handler through the order id, and counts what ran by what the responder recorded.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, CARRIER, REFUSAL_MESSAGE, RETRY_MESSAGE};
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, CancelRequest, Executed as WireExecuted, OutcomeCode as WireCode,
    cancel_request,
};
use ostrel_sdk::{CallError, CallTimeout, Completion, Executed, OutcomeCode, RejectReason};
use ostrel_testkit::example_contract::{LedgerClient, Orders, OrdersClient, OrdersCreateError, pb};
use ostrel_testkit::shipping_contract::{ShipmentsClient, pb as shipping};
use prost::Message as _;

use crate::support::{
    FIRST_BACKOFF, LONG_CALL, LONGEST_CALL, Test, accepted, cluster_serving_contracts,
    cluster_serving_shipping, cluster_with, create_call, options, order_call, outcome_of, recorded,
    retry_policy, retrying, summed, triple, until_backing_off, watching_reapers,
};

/// How far the first advance goes: under the least the first retry waits.
const UNDER_THE_LOWER_BOUND: Duration = Duration::from_secs(270);
/// How far the second advance goes, which leaves the clock at the backoff and so at the upper bound.
const TO_THE_UPPER_BOUND: Duration = Duration::from_secs(330);
/// A lease no scenario of this file outlasts on the wall clock.
const LEASE_OUT_OF_REACH: Duration = Duration::from_mins(10);
const DECLARED_BY_CREATE: &str =
    "acme.orders.v1.InsufficientStock,acme.orders.v1.OrderAlreadyExists";

#[tokio::test(flavor = "multi_thread")]
async fn a_retryable_declared_error_is_retried_and_the_call_ends_with_the_later_attempts_result()
-> Test {
    let cluster = cluster_with(watching_reapers(retrying(3, retry_policy()))).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::RetryableOnFirstAttempt.order_id("retry");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the first attempt", &format!("started {order}"), GRACE)
        .await?;

    until_backing_off(&cluster, call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        completion,
        Completion::Response(
            pb::CreateOrderResponse {
                order_id: order.clone()
            }
            .encode_to_vec()
        )
    );
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&format!("started {order}"), 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_error_that_is_not_retryable_is_final_at_once_and_its_message_reaches_the_caller()
-> Test {
    let cluster = cluster_with(watching_reapers(retrying(3, retry_policy()))).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Refuse.order_id("refused");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();

    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Declared(error) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(error.type_name(), "acme.orders.v1.InsufficientStock");
    assert!(!error.is_retryable());
    assert_eq!(error.message(), REFUSAL_MESSAGE);
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::AppError, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_reads_a_final_declared_errors_message_flag_and_execution() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Refuse.order_id("generated-final");

    let result = OrdersClient::new(&caller)
        .create(pb::CreateOrderRequest {
            order_id: order,
            sku: "A-1".to_owned(),
            quantity: 1,
        })
        .timeout(CallTimeout::try_from(LONG_CALL)?)
        .await;

    let Err(error) = result else {
        return Err(format!("the call answered {result:?}").into());
    };
    assert_eq!(error.executed(), Executed::Yes);
    let CallError::App(declared) = error else {
        return Err(format!("the call ended {error:?}").into());
    };
    assert_eq!(declared.executed(), Executed::Yes);
    assert!(!declared.is_retryable());
    assert_eq!(declared.message(), REFUSAL_MESSAGE);
    let OrdersCreateError::InsufficientStock(stock) = declared.error() else {
        return Err(format!("the op declared {declared:?}").into());
    };
    assert_eq!(
        stock,
        &pb::InsufficientStock {
            sku: "A-1".to_owned(),
            available: 0
        }
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_reads_a_retryable_declared_error_that_became_final_as_not_executed()
-> Test {
    let cluster = cluster_serving_shipping(3).await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let parcel = Behaviour::RetryableDeclaredError.order_id("generated-retryable");

    let result = ShipmentsClient::new(&caller)
        .dispatch(shipping::Parcel {
            parcel_id: parcel.clone(),
        })
        .timeout(CallTimeout::try_from(LONG_CALL)?)
        .await;

    let Err(error) = result else {
        return Err(format!("the call answered {result:?}").into());
    };
    assert_eq!(error.executed(), Executed::No);
    let CallError::App(declared) = error else {
        return Err(format!("the call ended {error:?}").into());
    };
    assert_eq!(declared.executed(), Executed::No);
    assert!(declared.is_retryable());
    assert_eq!(declared.message(), RETRY_MESSAGE);
    let ostrel_testkit::shipping_contract::ShipmentsDispatchError::CarrierUnavailable(carrier) =
        declared.error();
    assert_eq!(carrier.carrier, CARRIER);
    responder.exactly(&format!("started {parcel}"), 1).await?;
    Ok(())
}

/// Options under which no lease and no reaper can end an attempt a scenario holds, so that only a result the
/// responder sends can complete its call.
fn only_a_result_completes_a_call() -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            lease_ttl: LEASE_OUT_OF_REACH,
            reaper_interval: Duration::from_hours(1),
            ..Timing::default()
        },
        ..options(3)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_returns_its_cancellation_after_a_cancel_ends_the_call_cancelled_by_the_ack()
-> Test {
    let cluster = cluster_with(only_a_result_completes_a_call()).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::ReturnCancelled.order_id("cancelled");
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler running", &format!("started {order}"), GRACE)
        .await?;

    cluster
        .raw_client(2)
        .await?
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
            reason: "no longer wanted".to_owned(),
            on_behalf_of: String::new(),
        })
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = until("the call completed", GRACE, || async {
        let status = recorded(&cluster, 2, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;

    let Completion::Failed(failure) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    responder
        .exactly(&format!("returned cancelled {order}"), 1)
        .await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancellation_a_handler_returns_though_nothing_cancelled_the_call_is_a_failed_attempt_the_node_does_not_take_for_a_cancel()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::CancelsUnasked.order_id("unasked");
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();

    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Failed(failure) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::ResponderFailed);
    responder.exactly(&format!("started {order}"), 1).await?;
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "UNREQUESTED_CANCEL"
        )
    );
    assert_eq!(ended.attempts, 1);
    Ok(())
}

/// A cluster on the wall clock whose attempts time out after a second and whose reapers run every second, with
/// no lease that could end an attempt within a scenario.
fn timing_out_after_a_second() -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            lease_ttl: LEASE_OUT_OF_REACH,
            reaper_interval: Duration::from_secs(1),
            ..Timing::default()
        },
        extra: Extra {
            options: ConfigOptions {
                attempt_timeout: Some(Duration::from_secs(1)),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancellation_returned_after_the_sdks_own_deadline_stop_is_held_until_the_node_stops_the_attempt_and_frees_the_slot()
-> Test {
    let cluster = cluster_with(timing_out_after_a_second()).await?;
    let responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::ReturnCancelled.order_id("deadline-stop");
    let started = format!("started {order}");
    let handle = accepted(&caller, order_call(Orders::AMEND, &order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event(
            "the cancellation returned",
            &format!("returned cancelled {order}"),
            GRACE,
        )
        .await?;

    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = until("the call completed", GRACE, || async {
        let status = recorded(&cluster, 2, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    cluster.until_credits_advertised(Orders::AMEND, 1).await?;
    let later = accepted(
        &caller,
        order_call(
            Orders::AMEND,
            &Behaviour::Answer.order_id("after-deadline-stop"),
            LONG_CALL,
        )?,
    )
    .await?;
    let served = bounded("the later call ending", GRACE, later.result()).await?;

    let Completion::Failed(failure) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::DeadlineExceeded,
            WireExecuted::Unknown,
            "ATTEMPT_TIMEOUT"
        )
    );
    assert_eq!(ended.attempts, 1);
    assert!(
        matches!(served, Completion::Response(_)),
        "the one slot of the responder is free again: {served:?}"
    );
    responder.exactly(&started, 1).await?;
    Ok(())
}

/// How long an attempt of the manual-clock cluster below may run.
const SIX_MINUTES: Duration = Duration::from_mins(6);
/// How far the clock moves to leave an attempt a second past its timeout.
const PAST_THE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(361);

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_acknowledged_after_an_attempt_timeout_ends_the_call_with_the_attempt_timeout_and_is_not_retried()
-> Test {
    let mut timing_out = retrying(1, retry_policy());
    timing_out.extra.options.attempt_timeout = Some(SIX_MINUTES);
    let cluster = cluster_with(watching_reapers(timing_out)).await?;
    let responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::ReturnCancelled.order_id("timed-out");
    let started = format!("started {order}");
    let handle = accepted(&caller, order_call(Orders::AMEND, &order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &started, GRACE)
        .await?;

    cluster
        .advance_clock_renewing(PAST_THE_ATTEMPT_TIMEOUT, Orders::AMEND, 1)
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    responder
        .event(
            "the cancellation returned",
            &format!("returned cancelled {order}"),
            GRACE,
        )
        .await?;
    let status = until("the call completed", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    cluster
        .advance_clock_renewing(FIRST_BACKOFF, Orders::AMEND, 1)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;

    let Completion::Failed(failure) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::DeadlineExceeded,
            WireExecuted::Unknown,
            "ATTEMPT_TIMEOUT"
        )
    );
    assert_eq!(ended.attempts, 1);
    responder.exactly(&started, 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retryable_declared_error_of_an_op_that_retries_on_nothing_else_is_retried() -> Test {
    let cluster = cluster_with(watching_reapers(retrying(3, retry_policy()))).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::RetryableOnFirstAttempt.order_id("restock");
    let handle = accepted(&caller, order_call(Orders::RESTOCK, &order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the first attempt", &format!("started {order}"), GRACE)
        .await?;

    until_backing_off(&cluster, call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        completion,
        Completion::Response(
            pb::CreateOrderResponse {
                order_id: order.clone()
            }
            .encode_to_vec()
        )
    );
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    responder.exactly(&format!("started {order}"), 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retryable_declared_error_of_an_op_that_does_not_retry_on_it_is_final_and_releases_its_key()
-> Test {
    let cluster = cluster_with(watching_reapers(retrying(3, retry_policy()))).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::RetryableOnFirstAttempt.order_id("amend");
    let first = accepted(&caller, order_call(Orders::AMEND, &order, LONGEST_CALL)?).await?;
    let first_id = first.call_id();

    let completion = bounded("the first call ending", GRACE, first.result()).await?;

    let Completion::Declared(error) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert!(error.is_retryable());
    assert_eq!(error.message(), RETRY_MESSAGE);
    let status = recorded(&cluster, 2, first_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::AppError, WireExecuted::No, ""));
    assert_eq!(ended.attempts, 1);
    let second = accepted(&caller, order_call(Orders::AMEND, &order, LONGEST_CALL)?).await?;
    let second_id = second.call_id();
    let second_completion = bounded("the second call ending", GRACE, second.result()).await?;
    assert_ne!(second_id, first_id);
    assert_eq!(second_completion, completion);
    responder.exactly(&format!("started {order}"), 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancellation_nobody_asked_for_is_a_failed_attempt_that_a_policy_retrying_failures_retries()
-> Test {
    let two_attempts = RetrySpec {
        max_attempts: 2,
        ..retry_policy()
    };
    let cluster = cluster_with(watching_reapers(retrying(3, two_attempts))).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::CancelsUnasked.order_id("unasked-amend");
    let started = format!("started {order}");
    let handle = accepted(&caller, order_call(Orders::AMEND, &order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the first attempt", &started, GRACE)
        .await?;
    until_backing_off(&cluster, call_id).await?;

    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Failed(failure) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::ResponderFailed);
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "UNREQUESTED_CANCEL"
        )
    );
    assert_eq!(ended.attempts, 2);
    assert_eq!(
        summed(
            &cluster,
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_FAILED")]
        )
        .await?,
        2.0,
        "both attempts ended as failures, not as cancels"
    );
    assert!(
        summed(
            &cluster,
            "ostrel_reaper_claims_total",
            &[("kind", "retry_due")]
        )
        .await?
            >= 1.0,
        "the second attempt was a retry after a backoff"
    );
    assert_eq!(
        summed(
            &cluster,
            "ostrel_reaper_claims_total",
            &[("kind", "attempt_lease")]
        )
        .await?,
        0.0,
        "no attempt was redelivered"
    );
    responder.exactly(&started, 2).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_reads_its_attempt_deadline_and_the_errors_its_op_declares() -> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                attempt_timeout: Some(Duration::from_secs(20)),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::ReadContext.order_id("context");
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;

    bounded("the call ending", GRACE, handle.result()).await?;

    responder.exactly(&format!(
            "context {order}: errors={DECLARED_BY_CREATE} attempt_deadline=set is_the_deadline=true"
        ), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_of_an_op_with_no_attempt_timeout_reads_no_attempt_deadline() -> Test {
    let cluster = cluster_with(options(3)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::ReadContext.order_id("untimed");
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;

    bounded("the call ending", GRACE, handle.result()).await?;

    responder.exactly(&format!(
            "context {order}: errors={DECLARED_BY_CREATE} attempt_deadline=none is_the_deadline=false"
        ), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_op_keyed_by_an_integer_field_accepts_key_zero_and_deduplicates_two_calls_with_it()
-> Result<(), Box<dyn Error>> {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let orders = OrdersClient::new(&caller);

    let first = orders.track(pb::TrackRequest { sequence: 0 }).await;
    let second = orders.track(pb::TrackRequest { sequence: 0 }).await;

    assert!(first.is_ok(), "{first:?}");
    assert!(second.is_ok(), "{second:?}");
    responder
        .event("the one execution", "started sequence:0", GRACE)
        .await?;
    responder.exactly("started sequence:0", 1).await?;
    Ok(())
}

/// How a call of a generated client ended when it was no response: the code, the reason it was rejected for
/// and whether its handler ran.
fn ended_as<R, E: std::fmt::Debug>(
    result: Result<R, CallError<E>>,
) -> Result<(OutcomeCode, RejectReason, Executed), Box<dyn Error>> {
    match result {
        Err(CallError::Ostrel(failure)) => {
            Ok((failure.code(), failure.reject_reason(), failure.executed()))
        }
        Err(CallError::App(declared)) => Err(format!("the op declared {declared:?}").into()),
        Ok(_response) => Err("the call answered".into()),
    }
}

const REFUSED_LOCALLY: (OutcomeCode, RejectReason, Executed) = (
    OutcomeCode::Rejected,
    RejectReason::InvalidArgument,
    Executed::No,
);
/// No responder serves the ledger, so a call that was sent ends there.
const SENT_AND_UNSERVED: (OutcomeCode, RejectReason, Executed) = (
    OutcomeCode::NoResponders,
    RejectReason::Unspecified,
    Executed::No,
);

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_refuses_an_absent_key_of_every_shape_and_sends_a_present_one() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let ledger = LedgerClient::new(&caller);
    let timeout = CallTimeout::try_from(LONG_CALL)?;

    let optional_absent = ledger
        .count(pb::Tally { sequence: None })
        .timeout(timeout)
        .await;
    let optional_zero = ledger
        .count(pb::Tally { sequence: Some(0) })
        .timeout(timeout)
        .await;
    let behind_a_message_absent = ledger
        .settle(pb::Receipt { step: None })
        .timeout(timeout)
        .await;
    let behind_a_message_zero = ledger
        .settle(pb::Receipt {
            step: Some(pb::Step { sequence: 0 }),
        })
        .timeout(timeout)
        .await;
    let two_levels_no_entry = ledger
        .close(pb::Batch { entry: None })
        .timeout(timeout)
        .await;
    let two_levels_no_counter = ledger
        .close(pb::Batch {
            entry: Some(pb::Entry { counter: None }),
        })
        .timeout(timeout)
        .await;
    let two_levels_no_sequence = ledger
        .close(pb::Batch {
            entry: Some(pb::Entry {
                counter: Some(pb::Counter { sequence: None }),
            }),
        })
        .timeout(timeout)
        .await;
    let two_levels_zero = ledger
        .close(pb::Batch {
            entry: Some(pb::Entry {
                counter: Some(pb::Counter { sequence: Some(0) }),
            }),
        })
        .timeout(timeout)
        .await;
    let header_key = ledger
        .post(pb::Total { value: 1 })
        .idempotency_key("post-1".to_owned())
        .timeout(timeout)
        .await;

    assert_eq!(ended_as(optional_absent)?, REFUSED_LOCALLY);
    assert_eq!(ended_as(optional_zero)?, SENT_AND_UNSERVED);
    assert_eq!(ended_as(behind_a_message_absent)?, REFUSED_LOCALLY);
    assert_eq!(ended_as(behind_a_message_zero)?, SENT_AND_UNSERVED);
    assert_eq!(ended_as(two_levels_no_entry)?, REFUSED_LOCALLY);
    assert_eq!(ended_as(two_levels_no_counter)?, REFUSED_LOCALLY);
    assert_eq!(ended_as(two_levels_no_sequence)?, REFUSED_LOCALLY);
    assert_eq!(ended_as(two_levels_zero)?, SENT_AND_UNSERVED);
    assert_eq!(ended_as(header_key)?, SENT_AND_UNSERVED);
    Ok(())
}
