//! A key an op names makes a second call with it the same call: duplicates attach to the call in flight or
//! read its cached result, another request under the key is refused, and a record is released when nothing
//! the call did can be repeated. Executions are counted by what the handler recorded.

use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{self, Orders, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::raw_client::call_header;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, CallState as WireState, CallStatus, Executed as WireExecuted, GetCallRequest,
    InvokeClientFrame, Outcome, OutcomeCode as WireCode, invoke_client_frame,
};
use ostrel_sdk::{Attachment, Call, CallTimeout, Completion, Executed, OutcomeCode};
use prost::Message as _;

use crate::support::{
    LONG_CALL, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test,
    accepted, accepted_call_id, accepted_frame, cancel_frame, cluster_with, failed, final_of,
    options, outcome_of, recorded, retry_policy, retrying, triple, until_call_watched_by,
    until_the_retry_timers_sleep, written,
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
    create_call_within(order_id, sku, LONG_CALL)
}

pub(crate) fn create_call_within(
    order_id: &str,
    sku: &str,
    timeout: Duration,
) -> Result<Call, Box<dyn std::error::Error>> {
    Ok(
        Call::of(Orders::CREATE.parse()?, create_request(order_id, sku))
            .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
            .timeout(CallTimeout::try_from(timeout)?),
    )
}

/// What `GetCall` answers for `call_id` to `client`, read through node 0.
async fn recorded_as(
    cluster: &Cluster,
    client: &str,
    call_id: CallId,
) -> Result<CallStatus, Box<dyn std::error::Error>> {
    Ok(cluster
        .raw_client_as(0, client)
        .await?
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await?)
}

/// What the call ended with, as a status read on node 0 keeps it.
async fn ended_with(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<Outcome, Box<dyn std::error::Error>> {
    let status = recorded(cluster, 0, call_id).await?;
    Ok(outcome_of(&status)?.clone())
}

fn create_header_frame(order_id: &str, sku: &str) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Orders::CREATE,
            create_request(order_id, sku),
        ))),
    }
}

pub(crate) fn order_of(completion: Completion) -> Result<String, Box<dyn std::error::Error>> {
    match completion {
        Completion::Response(payload) => {
            Ok(pb::CreateOrderResponse::decode(payload.as_slice())?.order_id)
        }
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call was expected to answer, and ended {other:?}").into())
        }
    }
}

fn manual_clock(nodes: usize, extra: ConfigOptions) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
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
    responder.until_ready(GRACE).await?;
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
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_is_accepted_as_an_attachment_to_the_first_call_and_a_fresh_call_is_not() -> Test
{
    let cluster = cluster_with(options(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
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
    for frame in [&fresh, &duplicate] {
        assert_eq!(
            frame.keepalive_interval,
            Some(prost_types::Duration {
                seconds: 2,
                nanos: 0
            }),
            "the interval the admitting node was configured with"
        );
    }
    for done in [&first_final, &second_final] {
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        assert_eq!(
            (
                outcome.code(),
                outcome.executed(),
                outcome.detail_code.as_str(),
                outcome.attempts,
                outcome.call_id.as_str()
            ),
            (
                WireCode::Ok,
                WireExecuted::Yes,
                "",
                1,
                fresh.call_id.as_str()
            )
        );
        assert_eq!(
            pb::CreateOrderResponse::decode(done.payload.as_slice())?.order_id,
            order
        );
    }
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn another_request_under_the_same_key_ends_idempotency_conflict_naming_the_original_call()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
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
    let after = written(&cluster).await?.call_keys;
    responder.release("conflict").await?;
    let result = bounded("the first call ending", GRACE, first.result()).await?;

    let outcome = done
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        (triple(outcome), outcome.attempts, outcome.call_id.as_str()),
        (
            (WireCode::IdempotencyConflict, WireExecuted::No, ""),
            0,
            first_id.to_string().as_str()
        )
    );
    assert_eq!(
        outcome.detail,
        "the idempotency key is held by another request"
    );
    assert_eq!(after, before, "no call was written for the refused request");
    assert_eq!(order_of(result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_after_completion_gets_the_cached_result_and_runs_nothing() -> Test {
    let cluster = cluster_with(options(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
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
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1, "the duplicate added no attempt");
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
    responder.until_ready(GRACE).await?;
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
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// How far a duplicate comes after the first call: a minute before the end of the dedup window.
const A_MINUTE_BEFORE_THE_WINDOW_ENDS: Duration = Duration::from_mins(59);

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_a_minute_before_the_end_of_the_dedup_window_still_gets_the_cached_result_and_runs_nothing()
-> Test {
    let cluster = cluster_with(manual_clock(2, ConfigOptions::default())).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Answer.order_id("inside-window");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;

    cluster
        .advance_clock(A_MINUTE_BEFORE_THE_WINDOW_ENDS)
        .await?;
    let duplicate = accepted(&caller, create_call(&order, "A-1")?).await?;
    let duplicate_id = duplicate.call_id();
    let second_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_after_the_dedup_window_runs_anew() -> Test {
    let cluster = cluster_with(manual_clock(2, ConfigOptions::default())).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Answer.order_id("window");
    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let first_ended = ended_with(&cluster, first_id).await?;

    cluster.advance_clock(HOUR + Duration::from_secs(1)).await?;
    let again = accepted(&caller, create_call(&order, "A-1")?).await?;
    let again_id = again.call_id();
    let second_result = bounded("the second call ending", GRACE, again.result()).await?;

    assert_ne!(again_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    responder.exactly(&format!("started {order}"), 2).await?;
    let again_ended = ended_with(&cluster, again_id).await?;
    for ended in [first_ended, again_ended] {
        assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
        assert_eq!(ended.attempts, 1);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_failed_releases_its_key_so_the_same_key_runs_again() -> Test {
    let cluster = cluster_with(options(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Panic("released".to_owned()).order_id("failing");

    let first = accepted(&caller, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    let first_result = failed(bounded("the first call ending", GRACE, first.result()).await?)?;
    let second = accepted(&caller, create_call(&order, "A-1")?).await?;
    let second_id = second.call_id();
    let second_result = failed(bounded("the second call ending", GRACE, second.result()).await?)?;

    for failure in [&first_result, &second_result] {
        assert_eq!(
            (
                failure.code(),
                failure.executed(),
                failure.detail_code(),
                failure.attempts()
            ),
            (OutcomeCode::ResponderFailed, Executed::Unknown, "", 1)
        );
    }
    assert_ne!(second_id, first_id);
    responder.exactly(&format!("started {order}"), 2).await?;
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
    responder.until_ready(GRACE).await?;
    let second = accepted(&caller, create_call(&order, "A-1")?).await?;
    let second_id = second.call_id();
    let second_result = bounded("the second call ending", GRACE, second.result()).await?;

    assert_eq!(
        (
            first_result.code(),
            first_result.executed(),
            first_result.detail_code(),
            first_result.attempts()
        ),
        (OutcomeCode::NoResponders, Executed::No, "", 0)
    );
    assert_ne!(second_id, first_id);
    assert_eq!(order_of(second_result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, second_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_call_that_is_stopping_attaches_and_starts_no_second_execution() -> Test {
    let cluster = cluster_with(options(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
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
    let second_final = final_of(&mut second).await?;
    let first_final = final_of(&mut first).await?;
    let started_while_stopping = responder.settled_count(&format!("started {order}")).await?;
    responder.release("stopped").await?;
    let ended = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, first_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;

    assert!(duplicate.attached);
    assert_eq!(duplicate.call_id, first_id.to_string());
    for done in [&first_final, &second_final] {
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        assert_eq!(
            (triple(outcome), outcome.attempts, outcome.call_id.as_str()),
            (
                (WireCode::Cancelled, WireExecuted::Unknown, ""),
                1,
                duplicate.call_id.as_str()
            ),
            "answered while the handler was still held"
        );
    }
    assert_eq!(started_while_stopping, 1);
    responder.exactly(&format!("started {order}"), 1).await?;
    let kept = outcome_of(&ended)?;
    assert_eq!(
        triple(kept),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "the answer of the handler that outlived the cancel is the outcome the call keeps"
    );
    assert_eq!(kept.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_ignores_a_cancel_and_answers_ok_is_what_every_later_reader_gets_and_the_first_caller_keeps_cancelled()
-> Test {
    let cluster = cluster_with(options(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(2).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("ignored-cancel");
    let mut first = raw.invoke();
    first.send(create_header_frame(&order, "A-1")).await?;
    let call_id: CallId = accepted_call_id(&mut first).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    first.send(cancel_frame("changed my mind")).await?;
    let first_final = final_of(&mut first).await?;

    responder.release("held").await?;
    responder
        .event("the handler ending", &format!("finished {order}"), GRACE)
        .await?;
    let ended = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;
    let attached = sdk
        .attach(call_id, None)
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    let duplicate = accepted(&sdk, create_call(&order, "A-1")?).await?;
    let duplicate_id = duplicate.call_id();
    let duplicate_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    let told = first_final
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        triple(told),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "the caller that cancelled keeps the answer it was given"
    );
    assert_eq!(
        triple(outcome_of(&ended)?),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "GetCall reads the answer of the handler that ignored the cancel"
    );
    let Attachment::Ended(attached_result) = attached else {
        return Err("a re-attach to the ended call found it running".into());
    };
    assert_eq!(order_of(attached_result)?, order);
    assert_eq!(duplicate_id, call_id);
    assert_eq!(order_of(duplicate_result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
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
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Answer.order_id("scoped");

    let first = accepted(&mine, create_call(&order, "A-1")?).await?;
    let second = accepted(&theirs, create_call(&order, "A-1")?).await?;
    let (first_id, second_id) = (first.call_id(), second.call_id());
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let second_result = bounded("the second call ending", GRACE, second.result()).await?;

    assert_ne!(second_id, first_id);
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(second_result)?, order);
    responder.exactly(&format!("started {order}"), 2).await?;
    for (client, call_id) in [(CLIENT_ID, first_id), (OTHER_CLIENT, second_id)] {
        let status = recorded_as(&cluster, client, call_id).await?;
        let ended = outcome_of(&status)?;
        assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
        assert_eq!(ended.attempts, 1);
    }
    Ok(())
}

fn two_clients_of_one_scope() -> Result<ClusterOptions, Box<dyn std::error::Error>> {
    Ok(ClusterOptions {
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
                idempotency_scope: Some("\"shared\"".to_owned()),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clients_that_share_a_dedup_scope_attach_to_one_call_conflict_on_it_and_read_its_result()
-> Test {
    let cluster = cluster_with(two_clients_of_one_scope()?).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let mine = cluster.client(0).await?;
    let theirs = cluster.client_as(1, OTHER_CLIENT).await?;
    responder.until_ready(GRACE).await?;
    let their_raw = cluster.raw_client_as(1, OTHER_CLIENT).await?;
    let order = Behaviour::Gate("shared".to_owned()).order_id("scope");
    let first = accepted(&mine, create_call(&order, "A-1")?).await?;
    let first_id = first.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let calls_before = written(&cluster).await?.call_keys;

    let attached = accepted(&theirs, create_call(&order, "A-1")?).await?;
    let mut conflicting = their_raw.invoke();
    conflicting.send(create_header_frame(&order, "B-2")).await?;
    let refused = final_of(&mut conflicting).await?;
    let calls_after = written(&cluster).await?.call_keys;
    responder.release("shared").await?;
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let attached_id = attached.call_id();
    let attached_result = bounded("the attachment ending", GRACE, attached.result()).await?;
    let later = accepted(&theirs, create_call(&order, "A-1")?).await?;
    let later_id = later.call_id();
    let later_result = bounded("the later duplicate ending", GRACE, later.result()).await?;

    assert_eq!(attached_id, first_id);
    assert_eq!(later_id, first_id);
    let refusal = refused
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        (triple(refusal), refusal.attempts, refusal.call_id.as_str()),
        (
            (WireCode::IdempotencyConflict, WireExecuted::No, ""),
            0,
            first_id.to_string().as_str()
        )
    );
    assert_eq!(calls_after, calls_before, "no call was written for either");
    for result in [first_result, attached_result, later_result] {
        assert_eq!(order_of(result)?, order);
    }
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

const TEN_MINUTES: Duration = Duration::from_mins(10);

fn long_calls_on_a_manual_clock(nodes: usize) -> ClusterOptions {
    manual_clock(
        nodes,
        ConfigOptions {
            op_timeout: Some(HOUR),
            ..ConfigOptions::default()
        },
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attached_duplicate_whose_own_deadline_passes_ends_deadline_exceeded_and_the_first_call_runs_on()
-> Test {
    let cluster = cluster_with(long_calls_on_a_manual_clock(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("running-on".to_owned()).order_id("deadline");
    let first = accepted(&caller, create_call_within(&order, "A-1", HOUR)?).await?;
    let first_id = first.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let duplicate = accepted(&caller, create_call_within(&order, "A-1", TEN_MINUTES)?).await?;
    let duplicate_id = duplicate.call_id();

    until_call_watched_by(&cluster, 0, first_id, 2).await?;
    cluster
        .advance_clock(TEN_MINUTES + Duration::from_secs(1))
        .await?;
    let ended = bounded("the duplicate ending", GRACE, duplicate.result()).await?;
    let still_running = recorded(&cluster, 0, first_id).await?;
    responder.release("running-on").await?;
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;

    assert_eq!(duplicate_id, first_id);
    let failure = failed(ended)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    assert_eq!(
        failure.attempts(),
        1,
        "the duplicate reports the attempt the call it attached to made"
    );
    assert_eq!(still_running.state(), WireState::Running);
    assert_eq!(still_running.outcome, None);
    assert_eq!(order_of(first_result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    let kept = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&kept), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(kept.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_call_waiting_in_backoff_attaches_and_the_call_is_retried_once() -> Test {
    let cluster = cluster_with(retrying(2, retry_policy())).await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Answer.order_id("backing-off");
    let first = accepted(&caller, create_call_within(&order, "A-1", LONGEST_CALL)?).await?;
    let first_id = first.call_id();
    until("the call backing off", GRACE, || async {
        let status = recorded(&cluster, 0, first_id).await.ok()?;
        (status.state() == WireState::Backoff).then_some(())
    })
    .await?;
    let calls_before = written(&cluster).await?.call_keys;

    let duplicate = accepted(&caller, create_call_within(&order, "A-1", LONGEST_CALL)?).await?;
    let duplicate_id = duplicate.call_id();
    let calls_after = written(&cluster).await?.call_keys;
    let responder = cluster.responder(1, "warehouse", 1)?;
    responder.until_ready(GRACE).await?;
    until_call_watched_by(&cluster, 0, first_id, 2).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    let first_result = bounded("the first call ending", GRACE, first.result()).await?;
    let duplicate_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, first_id);
    assert_eq!(calls_after, calls_before, "the duplicate wrote no call");
    assert_eq!(order_of(first_result)?, order);
    assert_eq!(order_of(duplicate_result)?, order);
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = ended_with(&cluster, first_id).await?;
    assert_eq!(triple(&ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    Ok(())
}

/// How many pairs of duplicates are sent at the same moment from two nodes.
const CONCURRENT_PAIRS: usize = 6;

#[tokio::test(flavor = "multi_thread")]
async fn duplicates_sent_at_the_same_moment_from_two_nodes_run_once_and_share_one_call() -> Test {
    let cluster = cluster_with(options(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 8)?;
    let from_first = cluster.client(0).await?;
    let from_second = cluster.client(2).await?;
    responder.until_ready(GRACE).await?;
    let orders: Vec<String> = (0..CONCURRENT_PAIRS)
        .map(|pair| Behaviour::Gate("pairs".to_owned()).order_id(&format!("pair-{pair}")))
        .collect();

    let mut handles = Vec::new();
    for order in &orders {
        let (first, second) = tokio::join!(
            accepted(&from_first, create_call(order, "A-1")?),
            accepted(&from_second, create_call(order, "A-1")?)
        );
        handles.push((first?, second?));
    }
    for order in &orders {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
    }
    let ids: Vec<(CallId, CallId)> = handles
        .iter()
        .map(|(first, second)| (first.call_id(), second.call_id()))
        .collect();
    responder.release("pairs").await?;
    let mut ends = Vec::new();
    for (first, second) in handles {
        ends.push((
            bounded("a first duplicate ending", GRACE, first.result()).await?,
            bounded("a second duplicate ending", GRACE, second.result()).await?,
        ));
    }

    for (order, ((first_id, second_id), (first, second))) in orders.iter().zip(ids.iter().zip(ends))
    {
        assert_eq!(second_id, first_id, "{order}");
        assert_eq!(order_of(first)?, *order);
        assert_eq!(order_of(second)?, *order);
        responder.exactly(&format!("started {order}"), 1).await?;
        let ended = ended_with(&cluster, *first_id).await?;
        assert_eq!(
            triple(&ended),
            (WireCode::Ok, WireExecuted::Yes, ""),
            "{order}"
        );
        assert_eq!(ended.attempts, 1, "{order}");
    }
    Ok(())
}

fn shorter_timeout_and_wait(options: &mut ostrel_gateway_proto::ostrel::OpOptions) {
    options.timeout = Some("10s".to_owned());
    options.wait_for_responder = Some("7s".to_owned());
}

fn effective_policy(
    frame: &Accepted,
) -> (
    u32,
    Option<prost_types::Duration>,
    Option<prost_types::Duration>,
) {
    (
        frame.revision,
        frame.effective_timeout,
        frame.effective_wait_for_responder,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_call_is_told_the_revision_and_policy_the_call_was_admitted_under_after_a_push_changed_them()
-> Test {
    let cluster = cluster_with(manual_clock(2, ConfigOptions::default())).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(0).await?;
    let held = Behaviour::Gate("revised".to_owned()).order_id("held");
    let fresh_order = Behaviour::Answer.order_id("fresh");
    let mut first = raw.invoke();
    first.send(create_header_frame(&held, "A-1")).await?;
    let original = accepted_frame(&mut first).await?;
    responder
        .event("the handler starting", &format!("started {held}"), GRACE)
        .await?;

    let revised = Contract::of(example_contract::DESCRIPTOR_SET)?.with_op_options(
        "Orders",
        "Create",
        shorter_timeout_and_wait,
    )?;
    let token = cluster.admin_token()?;
    let pushed = cluster
        .push_with(
            0,
            Some(&token),
            example_contract::PACKAGE,
            &revised.descriptor_set,
            true,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    for node in 0..2 {
        let read = cluster
            .check(node, example_contract::PACKAGE, &revised.descriptor_set)
            .await?;
        assert_eq!(read.status, 200, "node {node}: {:?}", read.body);
    }
    let mut second = raw.invoke();
    second.send(create_header_frame(&held, "A-1")).await?;
    let duplicate = accepted_frame(&mut second).await?;
    let mut third = raw.invoke();
    third.send(create_header_frame(&fresh_order, "A-1")).await?;
    let fresh = accepted_frame(&mut third).await?;
    responder.release("revised").await?;
    let first_final = final_of(&mut first).await?;
    let second_final = final_of(&mut second).await?;
    let fresh_final = final_of(&mut third).await?;

    assert!(duplicate.attached);
    assert_eq!(duplicate.call_id, original.call_id);
    assert_eq!(effective_policy(&duplicate), effective_policy(&original));
    assert_eq!(
        duplicate.effective_max_attempts,
        original.effective_max_attempts
    );
    assert!(
        fresh.revision > original.revision,
        "the push made a revision the next call is admitted under"
    );
    assert_eq!(
        (fresh.effective_timeout, fresh.effective_wait_for_responder),
        (
            Some(prost_types::Duration {
                seconds: 10,
                nanos: 0
            }),
            Some(prost_types::Duration {
                seconds: 7,
                nanos: 0
            })
        ),
        "a call that joins nothing is told the policy of the revision it is admitted under"
    );
    assert_ne!(effective_policy(&fresh), effective_policy(&original));
    let instant = |frame: &Accepted| {
        frame
            .deadline
            .map(|deadline| (deadline.seconds, deadline.nanos))
    };
    assert!(
        instant(&duplicate) < instant(&original),
        "the duplicate waits only as long as its own timeout under the current policy: {:?} against {:?}",
        duplicate.deadline,
        original.deadline
    );
    assert_eq!(second_final, first_final);
    assert_eq!(
        fresh_final.outcome.as_ref().map(Outcome::code),
        Some(WireCode::Ok)
    );
    Ok(())
}
