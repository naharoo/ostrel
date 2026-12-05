//! A key an op names makes a second call with it the same call: duplicates attach to the call in flight or
//! read its cached result, another request under the key is refused, and a record is released when nothing
//! the call did can be repeated. Executions are counted by what the handler recorded.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::raw_client::{RawStream, call_header};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode,
    invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::{Attachment, Call, CallTimeout, Completion, Executed, OutcomeCode};
use ostrel_testkit::example_contract::{Orders, pb};
use prost::Message as _;

use crate::support::{
    LONG_CALL, Test, accepted, accepted_call_id, cancel_frame, cluster_with, failed, final_of,
    options, written,
};

const OTHER_CLIENT: &str = "e2e-other";
const HOUR: Duration = Duration::from_hours(1);

fn create_request(order_id: &str, sku: &str) -> Vec<u8> {
    pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: sku.to_owned(),
        quantity: 1,
    }
    .encode_to_vec()
}

fn create_call(order_id: &str, sku: &str) -> Result<Call, Box<dyn std::error::Error>> {
    Ok(
        Call::of(Orders::CREATE.parse()?, create_request(order_id, sku))
            .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
            .timeout(CallTimeout::try_from(LONG_CALL)?),
    )
}

fn create_header_frame(order_id: &str, sku: &str) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Orders::CREATE,
            create_request(order_id, sku),
        ))),
    }
}

fn order_of(completion: Completion) -> Result<String, Box<dyn std::error::Error>> {
    match completion {
        Completion::Response(payload) => {
            Ok(pb::CreateOrderResponse::decode(payload.as_slice())?.order_id)
        }
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call was expected to answer, and ended {other:?}").into())
        }
    }
}

/// The `Accepted` frame the node writes next, skipping the keepalives before it.
async fn accepted_frame<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<ostrel_proto::ostrel::gateway::v1::Accepted, Box<dyn std::error::Error>> {
    loop {
        match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Accepted(accepted)) => return Ok(accepted),
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            other => return Err(format!("the stream answered {other:?} before Accepted").into()),
        }
    }
}

fn manual_clock(nodes: usize, extra: ConfigOptions) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..extra
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_identical_calls_from_two_nodes_run_once_and_both_get_the_result() -> Test {
    let cluster = cluster_with(options(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let first_caller = cluster.client(0).await?;
    let second_caller = cluster.client(2).await?;
    cluster.until_serving(&first_caller).await?;
    let order = Behaviour::Gate("both".to_owned()).order_id("twice");

    let first = accepted(&first_caller, create_call(&order, "A-1")?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let second = accepted(&second_caller, create_call(&order, "A-1")?).await?;
    let (first_id, second_id) = (first.call_id(), second.call_id());
    responder.release("both").await?;
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let second_result = bounded("the second call ending", GRACE, second.result()).await?;

    assert_eq!(second_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_is_accepted_as_an_attachment_to_the_first_call_and_a_fresh_call_is_not() -> Test
{
    let cluster = cluster_with(options(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(0).await?;
    let order = Behaviour::Gate("attach".to_owned()).order_id("frames");
    let mut first = raw.invoke();
    let mut second = raw.invoke();

    first.send(create_header_frame(&order, "A-1")).await?;
    let fresh = accepted_frame(&mut first).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    second.send(create_header_frame(&order, "A-1")).await?;
    let duplicate = accepted_frame(&mut second).await?;
    responder.release("attach").await?;
    let first_final = final_of(&mut first).await?;
    let second_final = final_of(&mut second).await?;

    assert!(!fresh.attached);
    assert!(duplicate.attached);
    assert_eq!(duplicate.call_id, fresh.call_id);
    for done in [&first_final, &second_final] {
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        assert_eq!(
            (outcome.code(), outcome.call_id.as_str()),
            (WireCode::Ok, fresh.call_id.as_str())
        );
        assert_eq!(
            pb::CreateOrderResponse::decode(done.payload.as_slice())?.order_id,
            order
        );
    }
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn another_request_under_the_same_key_ends_idempotency_conflict_naming_the_original_call()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(1).await?;
    let order = Behaviour::Gate("conflict".to_owned()).order_id("held");
    let first = accepted(&sdk, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let before = written(&cluster).await?.call_keys;
    let mut other = raw.invoke();

    other.send(create_header_frame(&order, "B-2")).await?;
    let done = final_of(&mut other).await?;
    responder.release("conflict").await?;
    let result = bounded("the first call ending", GRACE, first.result()).await?;

    let outcome = done
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        (outcome.code(), outcome.executed(), outcome.call_id.as_str()),
        (
            WireCode::IdempotencyConflict,
            WireExecuted::No,
            first_id.to_string().as_str()
        )
    );
    assert_eq!(
        outcome.detail,
        "the idempotency key is held by another request"
    );
    assert_eq!(
        written(&cluster).await?.call_keys,
        before,
        "no call was written for the refused request"
    );
    assert_eq!(order_of(result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_after_completion_gets_the_cached_result_and_runs_nothing() -> Test {
    let cluster = cluster_with(options(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Answer.order_id("cached");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;

    let duplicate = accepted(&caller, create_call(&order, "A-1")?).await?;
    let duplicate_id = duplicate.call_id();
    let second_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_result_over_the_cache_limit_ends_result_expired_with_the_code_the_call_ended_with()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                max_cached_result_bytes: Some(1),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Answer.order_id("large");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;

    let duplicate = caller.start(create_call(&order, "A-1")?).await;

    assert_eq!(order_of(first_result)?, order);
    let Ok(Attachment::Ended(ended)) = duplicate else {
        return Err(format!("the duplicate was expected to end at once: {duplicate:?}").into());
    };
    let failure = failed(ended)?;
    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.detail_code(),
            failure.attempts()
        ),
        (OutcomeCode::ResultExpired, Executed::Yes, "OK", 1)
    );
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_after_the_dedup_window_runs_anew() -> Test {
    let cluster = cluster_with(manual_clock(2, ConfigOptions::default())).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Answer.order_id("window");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;

    cluster.advance_clock(HOUR + Duration::from_secs(1)).await?;
    let again = accepted(&caller, create_call(&order, "A-1")?).await?;
    let again_id = again.call_id();
    let second_result = bounded("the second call ending", GRACE, again.result()).await?;

    assert_ne!(again_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_failed_releases_its_key_so_the_same_key_runs_again() -> Test {
    let cluster = cluster_with(options(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Panic("released".to_owned()).order_id("failing");

    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = failed(bounded("the first call ending", GRACE, first.result()).await?)?;
    let second = accepted(&caller, create_call(&order, "A-1")?).await?;
    let second_id = second.call_id();
    let second_result = failed(bounded("the second call ending", GRACE, second.result()).await?)?;

    assert_eq!(
        (first_result.code(), second_result.code()),
        (OutcomeCode::ResponderFailed, OutcomeCode::ResponderFailed)
    );
    assert_ne!(second_id, first_id);
    assert_eq!(
        responder.count(&format!("started {order}")),
        2,
        "the second call was a new call, which an OK would have kept the first from allowing"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_nothing_executed_releases_its_key_so_the_same_key_runs_once_a_responder_serves()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Answer.order_id("nobody");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = failed(bounded("the first call ending", GRACE, first.result()).await?)?;

    let responder = cluster.responder(1, "warehouse", 2)?;
    cluster.until_serving(&caller).await?;
    let second = accepted(&caller, create_call(&order, "A-1")?).await?;
    let second_id = second.call_id();
    let second_result = bounded("the second call ending", GRACE, second.result()).await?;

    assert_eq!(
        (first_result.code(), first_result.executed()),
        (OutcomeCode::NoResponders, Executed::No)
    );
    assert_ne!(second_id, first_id);
    assert_eq!(order_of(second_result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_call_that_is_stopping_attaches_and_starts_no_second_execution() -> Test {
    let cluster = cluster_with(options(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(2).await?;
    let order = Behaviour::AfterCancelled("stopped".to_owned()).order_id("stopping");
    let mut first = raw.invoke();
    first.send(create_header_frame(&order, "A-1")).await?;
    let first_id: CallId = accepted_call_id(&mut first).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    first.send(cancel_frame("changed my mind")).await?;
    responder
        .event("the handler stopping", &format!("cancelled {order}"), GRACE)
        .await?;
    let mut second = raw.invoke();

    second.send(create_header_frame(&order, "A-1")).await?;
    let duplicate = accepted_frame(&mut second).await?;
    responder.release("stopped").await?;
    let second_final = final_of(&mut second).await?;
    let first_final = final_of(&mut first).await?;

    assert!(duplicate.attached);
    assert_eq!(duplicate.call_id, first_id.to_string());
    for done in [&first_final, &second_final] {
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        assert_eq!(
            (outcome.code(), outcome.call_id.as_str()),
            (WireCode::Cancelled, duplicate.call_id.as_str())
        );
    }
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clients_that_send_the_same_key_hold_it_apart_and_both_run() -> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                authz: Authz {
                    call: Authz::clients_only(&[CLIENT_ID, OTHER_CLIENT]),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let mine = cluster.client(0).await?;
    let theirs = cluster.client_as(1, OTHER_CLIENT).await?;
    cluster.until_serving(&mine).await?;
    let order = Behaviour::Answer.order_id("scoped");

    let first = accepted(&mine, create_call(&order, "A-1")?).await?;
    let second = accepted(&theirs, create_call(&order, "A-1")?).await?;
    let (first_id, second_id) = (first.call_id(), second.call_id());
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let second_result = bounded("the second call ending", GRACE, second.result()).await?;

    assert_ne!(second_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    assert_eq!(responder.count(&format!("started {order}")), 2);
    Ok(())
}
