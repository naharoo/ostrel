//! What a caller sees of a call: how it ends before, while and after a responder has it, and how it is joined.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::raw_client::call_header;
use ostrel_e2e::wait::{GRACE, bounded, read_within};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Detach, Executed as WireExecuted, InvokeClientFrame, OutcomeCode as WireCode,
    invoke_client_frame,
};
use ostrel_sdk::{
    Attachment, CallState, CancelReason, Completion, Executed, OutcomeCode, StatusRead,
};
use prost::Message as _;

use crate::support::{
    Test, accepted, accepted_call_id, cluster_serving_contracts, cluster_with, failed, invoice_of,
    issue_call, move_call, on_a_manual_clock, options, outcome_of, recorded, triple,
    until_call_watched,
};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn a_call_nobody_serves_ends_no_responders_with_executed_no() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let caller = cluster.client(0).await?;

    let completion = caller.call(issue_call("o-1", CALL_TIMEOUT)?).await;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::NoResponders, Executed::No, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_an_op_no_contract_declares_is_rejected_not_found_with_executed_no() -> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let caller = cluster.client(1).await?;

    let completion = caller
        .call(ostrel_sdk::Call::of(
            "acme.billing.v1.Invoices/Void".parse()?,
            Vec::new(),
        ))
        .await;

    let failure = failed(completion)?;
    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.reject_reason(),
            failure.detail_code()
        ),
        (
            OutcomeCode::Rejected,
            Executed::No,
            ostrel_sdk::RejectReason::NotFound,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_deadline_passes_while_it_is_queued_ends_deadline_exceeded_with_executed_no()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            claim_grace: ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES,
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let occupying = Behaviour::Hang.order_id("occupying");
    let _occupied = accepted(&caller, issue_call(&occupying, CALL_TIMEOUT)?).await?;
    responder
        .event("the credit taken", &format!("started {occupying}"), GRACE)
        .await?;

    let completion = bounded(
        "the call ending",
        GRACE,
        caller.call(issue_call("queued", Duration::from_secs(1))?),
    )
    .await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::No, "")
    );
    responder.exactly("started queued", 0).await?;
    Ok(())
}

/// How long the deadline of the call that outlives it is: the clock moves across it, so no real time passes.
const DEADLINE_ON_THE_MANUAL_CLOCK: Duration = Duration::from_mins(30);

/// How far short of the deadline the clock stops first. It is larger than any real time the scenario can take
/// (every wait of it is bounded by `GRACE`, ten seconds), so the call is still inside its deadline then.
const SHORT_OF_THE_DEADLINE: Duration = Duration::from_mins(5);

/// The first move of the clock: the deadline less `SHORT_OF_THE_DEADLINE`.
const FIRST_MOVE: Duration = Duration::from_mins(25);
const _: () = assert!(
    FIRST_MOVE.as_secs() + SHORT_OF_THE_DEADLINE.as_secs()
        == DEADLINE_ON_THE_MANUAL_CLOCK.as_secs()
);

/// An attempt lease and a registration lease longer than the clock moves in all, so that the deadline is the
/// only thing the moves cross and no heartbeat, which runs on real time, decides what ends the call.
const LEASE_OUTLASTING_THE_CLOCK: Duration = Duration::from_hours(3);

/// What the caller waiting on the call sees, and what the record says, when the clock passes the deadline. The
/// caller's own attachment ends the call here as well as the `CallDeadline` reaper does, so this does not pin the
/// reaper: `a_call_whose_caller_detached_is_ended_deadline_exceeded_by_the_reaper_once_the_clock_passes_its_deadline`
/// does, and so does `an_attached_caller_of_a_running_call_is_answered_deadline_exceeded_when_the_manual_clock_passes_its_deadline`
/// in the testkit for the attachment.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_waiting_on_a_call_whose_handler_outlives_the_deadline_is_answered_deadline_exceeded_with_executed_unknown_at_the_deadline()
-> Test {
    let manual = on_a_manual_clock(3);
    let timing = Timing {
        lease_ttl: LEASE_OUTLASTING_THE_CLOCK,
        ..manual.timing
    };
    let cluster = cluster_with(ClusterOptions { timing, ..manual }).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Hang.order_id("slow");
    let handle = accepted(&caller, issue_call(&order, DEADLINE_ON_THE_MANUAL_CLOCK)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;

    cluster.advance_clock(FIRST_MOVE).await?;
    cluster
        .until_reapers_passed(ExpiryKind::CallDeadline)
        .await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(SHORT_OF_THE_DEADLINE).await?;
    cluster
        .until_reapers_passed(ExpiryKind::CallDeadline)
        .await?;
    let after = recorded(&cluster, 0, call_id).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        before.outcome.as_ref().map(triple),
        None,
        "a call short of its deadline has no outcome after the reaper passed over it twice"
    );
    assert_eq!(
        triple(outcome_of(&after)?),
        (WireCode::DeadlineExceeded, WireExecuted::Unknown, ""),
        "the recorded outcome of the call at its deadline"
    );
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// No attachment waits on the call once its caller detached, so only the `CallDeadline` reaper can end it at
/// its deadline.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_caller_detached_is_ended_deadline_exceeded_by_the_reaper_once_the_clock_passes_its_deadline()
-> Test {
    let manual = on_a_manual_clock(3);
    let timing = Timing {
        lease_ttl: LEASE_OUTLASTING_THE_CLOCK,
        ..manual.timing
    };
    let cluster = cluster_with(ClusterOptions { timing, ..manual }).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Hang.order_id("left");
    let mut header = call_header(
        Invoices::ISSUE,
        billing_contract::pb::IssueRequest {
            order_id: order.clone(),
        }
        .encode_to_vec(),
    );
    header.timeout = prost_types::Duration::try_from(DEADLINE_ON_THE_MANUAL_CLOCK).ok();
    let mut stream = cluster.raw_client(0).await?.invoke();
    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let call_id = accepted_call_id(&mut stream).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Detach(Detach {})),
        })
        .await?;
    read_within::<_, Box<dyn std::error::Error>>("the stream ending", GRACE, async {
        while stream.next(GRACE).await?.is_some() {}
        Ok(())
    })
    .await?;
    cluster
        .advance_clock(DEADLINE_ON_THE_MANUAL_CLOCK + Duration::from_secs(1))
        .await?;
    cluster
        .until_reapers_passed(ExpiryKind::CallDeadline)
        .await?;
    let ended = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        triple(outcome_of(&ended)?),
        (WireCode::DeadlineExceeded, WireExecuted::Unknown, ""),
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_running_call_ends_cancelled_with_executed_unknown_and_its_handler_is_told_to_stop()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("answer".to_owned()).order_id("cancel-me");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    handle
        .cancel(CancelReason::try_from("no longer needed".to_owned())?)
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Cancelled, Executed::Unknown, "")
    );
    let heartbeat = cluster.timing().heartbeat_interval;
    responder
        .event(
            "the handler told to stop",
            &format!("cancelled {order}"),
            heartbeat + GRACE,
        )
        .await?;
    responder.release("answer").await?;
    responder
        .event("the handler ending", &format!("finished {order}"), GRACE)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_ended_ok_is_read_back_whole_by_get_call_and_a_cancel_changes_nothing() -> Test
{
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let handle = accepted(&caller, issue_call("done", CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    assert_eq!(invoice_of(handle.result().await)?, invoice_number("done"));

    let cancelled = caller
        .cancel(call_id, CancelReason::try_from("too late".to_owned())?)
        .await?;
    let read = cluster
        .client(2)
        .await?
        .call_status(call_id, StatusRead::WithResult)
        .await?;

    assert_eq!(cancelled.state(), CallState::Completed);
    assert_eq!(read.state(), CallState::Completed);
    let Some(Completion::Response(payload)) = read.completion() else {
        return Err(format!("the stored result is {:?}", read.completion()).into());
    };
    assert_eq!(
        billing_contract::pb::Invoice::decode(payload.as_slice())?.number,
        invoice_number("done")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_detached_finds_the_result_by_attaching_through_another_node() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("detached");
    let handle = accepted(&caller, issue_call(&order, CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    handle.detach().await;
    let elsewhere = cluster.client(2).await?;
    let Attachment::Running(joined) = elsewhere
        .attach(call_id, None)
        .await
        .map_err(|failure| format!("{failure:?}"))?
    else {
        return Err("the call that was still running had ended".into());
    };
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, joined.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attach_expecting_another_op_than_the_calls_is_refused_while_the_call_runs_and_after_it_ended()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let gate = Behaviour::Gate("held".to_owned());
    let handle = accepted(&caller, move_call(&gate, "mixed-up", CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event(
            "the handler starting",
            &format!("started {}", gate.order_id("mixed-up")),
            GRACE,
        )
        .await?;
    let other = cluster.client(1).await?;
    let cancel = Orders::CANCEL.parse()?;
    let wrong_op_detail = format!(
        "the call is of {}, not of the expected {}",
        Orders::MOVE,
        Orders::CANCEL
    );
    let refusal =
        |attached| -> Result<(OutcomeCode, Executed, String, String), Box<dyn std::error::Error>> {
            match attached {
                Ok(Attachment::Ended(Completion::Failed(failure))) => Ok((
                    failure.code(),
                    failure.executed(),
                    failure.detail_code().to_owned(),
                    failure.detail().to_owned(),
                )),
                other => Err(format!("the attach was not refused: {other:?}").into()),
            }
        };

    let while_running = refusal(other.attach_expecting(&cancel, call_id, None).await)?;
    let attaching_as_its_op = other
        .attach_expecting(&Orders::MOVE.parse()?, call_id, None)
        .await;

    assert_eq!(
        while_running,
        (
            OutcomeCode::IdempotencyConflict,
            Executed::No,
            "ATTACH_OP_MISMATCH".to_owned(),
            wrong_op_detail.clone()
        )
    );
    let Ok(Attachment::Running(joined)) = attaching_as_its_op else {
        return Err(format!("the call of that op is joined: {attaching_as_its_op:?}").into());
    };
    responder.release("held").await?;
    let joined_result = bounded("the joined result", GRACE, joined.result()).await?;
    let own_result = bounded("the result of the caller", GRACE, handle.result()).await?;
    let after_it_ended = refusal(other.attach_expecting(&cancel, call_id, None).await)?;

    assert!(
        matches!(joined_result, Completion::Response(_)),
        "{joined_result:?}"
    );
    assert!(
        matches!(own_result, Completion::Response(_)),
        "{own_result:?}"
    );
    assert_eq!(
        after_it_ended,
        (
            OutcomeCode::IdempotencyConflict,
            Executed::No,
            "ATTACH_OP_MISMATCH".to_owned(),
            wrong_op_detail
        ),
        "a call that ended answers no result of its own to an attach expecting another op"
    );
    responder
        .exactly(&format!("started {}", gate.order_id("mixed-up")), 1)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn one_responder_session_serves_two_contracts_and_each_call_reaches_the_handler_of_its_own_contract()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let gate = Behaviour::Gate("both".to_owned());
    let orders_order = gate.order_id("orders");
    let billing_order = gate.order_id("billing");

    let (orders, billing, started_together) = tokio::join!(
        caller.call(move_call(&gate, "orders", CALL_TIMEOUT)?),
        caller.call(issue_call(&billing_order, CALL_TIMEOUT)?),
        async {
            responder
                .event(
                    "the handler of the orders op starting",
                    &format!("started {orders_order}"),
                    GRACE,
                )
                .await?;
            responder
                .event(
                    "the handler of the billing op starting",
                    &format!("started {billing_order}"),
                    GRACE,
                )
                .await?;
            responder.release("both").await?;
            Ok::<(), Box<dyn std::error::Error>>(())
        },
    );

    started_together?;
    let Completion::Response(acknowledged) = orders else {
        return Err(format!("the Orders call did not answer: {orders:?}").into());
    };
    assert_eq!(
        acknowledged,
        example_contract::pb::Acknowledgement {}.encode_to_vec(),
        "the Orders handler answers an Acknowledgement, which the Invoices handler never does"
    );
    assert_eq!(invoice_of(billing)?, invoice_number(&billing_order));
    responder
        .exactly(&format!("started {orders_order}"), 1)
        .await?;
    responder
        .exactly(&format!("started {billing_order}"), 1)
        .await?;
    Ok(())
}
