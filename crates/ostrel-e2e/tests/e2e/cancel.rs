//! Cancelling a call by its id: what it does to a call that already ended, who may do it, the ways to ask for
//! it, and a cancel written before the node has said it accepted the call.

use std::time::Duration;

use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::raw_client::RawError;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, CallStatus, CancelRequest, Executed as WireExecuted, GetCallRequest,
    KeySelector, OutcomeCode as WireCode, cancel_request,
};
use ostrel_sdk::{
    CallState, CancelReason, Completion, Executed, OutcomeCode, RpcCode, RpcFailed, StatusRead,
};
use ostrel_testkit::billing_contract::pb as billing;
use ostrel_testkit::example_contract::Orders;
use prost::Message as _;
use tonic::Code;

use crate::support::{
    LONG_CALL, Test, accepted, accepted_call_id, accepted_frame, busy_responder_cluster,
    cancel_frame, cluster_serving_contracts, cluster_with,
    cluster_with_a_listener_that_hides_every_op, create_call, create_header_frame, failed,
    final_of, invoice_of, issue_call, issue_header_frame, options, outcome_of, recorded, triple,
    written,
};

const OTHER_CLIENT: &str = "e2e-other";
const OPERATOR_CLIENT: &str = "e2e-operator";

fn cancel_by_key_of(op: &str, key: &str, reason: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::Key(KeySelector {
            op: op.to_owned(),
            idempotency_key: key.to_owned(),
        })),
        reason: reason.to_owned(),
        on_behalf_of: String::new(),
    }
}

fn cancel_of(call_id: CallId, reason: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
        reason: reason.to_owned(),
        on_behalf_of: String::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_call_that_ended_ok_reports_its_outcome_and_its_result_and_changes_nothing()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let handle = accepted(&caller, issue_call("finished", LONG_CALL)?).await?;
    let call_id = handle.call_id();
    assert_eq!(
        invoice_of(handle.result().await)?,
        invoice_number("finished")
    );
    let raw = cluster.raw_client(2).await?;
    let before = recorded(&cluster, 2, call_id).await?;

    let answer = raw.cancel(cancel_of(call_id, "too late")).await?;

    let status = answer.status.ok_or("the cancel answered no status")?;
    assert_eq!(status, before);
    assert!(!status.cancel_requested);
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    assert_eq!(
        billing::Invoice::decode(status.payload.as_slice())?.number,
        invoice_number("finished")
    );
    assert_eq!(recorded(&cluster, 2, call_id).await?, before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_cancelled_before_any_claim_stays_cancelled_with_executed_no_when_it_is_cancelled_again()
-> Test {
    let busy = busy_responder_cluster().await?;
    let raw = busy.cluster.raw_client(2).await?;
    let queued = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("queued"), LONG_CALL)?,
    )
    .await?;
    let call_id = queued.call_id();

    let first = raw.cancel(cancel_of(call_id, "first")).await?;
    let second = raw.cancel(cancel_of(call_id, "second")).await?;
    let read = recorded(&busy.cluster, 1, call_id).await?;

    let status = first.status.ok_or("the cancel answered no status")?;
    assert_eq!(status.state(), WireState::Completed);
    assert!(status.cancel_requested);
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Cancelled, WireExecuted::No, ""));
    assert_eq!(
        outcome.attempts, 1,
        "the call was dispatched, so its first attempt began, and no responder ever claimed it"
    );
    assert_eq!(second.status, Some(status.clone()));
    assert_eq!(read, status);
    busy.responder.exactly("started answer:queued", 0).await?;
    Ok(())
}

/// What a party the attach rule refuses is told by the cancel it was allowed to make: the call it cancelled and
/// that the cancel was requested, nothing of the call itself.
fn assert_state_alone(answered: &CallStatus, call_id: CallId) {
    assert_eq!(
        (
            &answered.call_id,
            answered.cancel_requested,
            &answered.op,
            answered.deadline.is_none(),
            answered.progress.is_none(),
            answered.outcome.is_none(),
            answered.payload.is_empty(),
            answered.branches.is_empty(),
        ),
        (
            &call_id.to_string(),
            true,
            &String::new(),
            true,
            true,
            true,
            true,
            true
        ),
        "the operator the cancel rule names is answered with the state of the call it stopped and nothing \
         else, because the attach rule would not show it the call"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_the_cancel_rule_does_not_name_is_told_the_call_is_unknown_and_the_call_runs_on_while_a_client_it_names_stops_it_and_is_told_where_it_stands()
-> Test {
    let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                    ClientSpec::with_secret(OPERATOR_CLIENT, "operator-secret")?,
                ],
                authz: Authz {
                    cancel: Some(format!(
                        "(caller.client.id != \"\" && caller.client.id == call.client_id) || caller.client.id == \"{OPERATOR_CLIENT}\""
                    )),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    cluster.until_serving(&owner).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("foreign");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let stranger = cluster.raw_client_as(2, OTHER_CLIENT).await?;

    let refused = stranger.cancel(cancel_of(call_id, "not mine")).await;
    let unknown = stranger
        .cancel(cancel_of(CallId::generate(), "not mine"))
        .await;

    let (Err(RawError::Status(refused)), Err(RawError::Status(unknown))) = (refused, unknown)
    else {
        return Err("a client the rule refuses was answered a status".into());
    };
    assert_eq!(refused.code(), Code::NotFound);
    assert_eq!(
        (refused.code(), refused.message()),
        (unknown.code(), unknown.message()),
        "a refusal is the answer to a call that does not exist"
    );
    let status = recorded(&cluster, 2, call_id).await?;
    assert_eq!(status.state(), WireState::Running);
    assert!(!status.cancel_requested);
    assert_eq!(status.outcome, None);

    let operator = cluster.raw_client_as(2, OPERATOR_CLIENT).await?;
    let stopped = operator.cancel(cancel_of(call_id, "operator")).await;
    let Ok(answer) = stopped else {
        return Err(format!("the operator's cancel answered {stopped:?}").into());
    };
    let answered = answer
        .status
        .ok_or("the operator's cancel answered no status")?;
    assert_state_alone(&answered, call_id);
    let read = operator
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: false,
            on_behalf_of: String::new(),
        })
        .await;
    let Err(RawError::Status(read)) = read else {
        return Err(format!("the operator's status read answered {read:?}").into());
    };
    assert_eq!(
        (read.code(), read.message()),
        (Code::NotFound, "unknown call"),
        "a status read keeps the attach rule"
    );
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Cancelled, Executed::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_the_default_rule_by_another_client_is_refused_and_the_owner_may_cancel() -> Test
{
    let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    cluster.until_serving(&owner).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("default-rule");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let refused = cluster
        .raw_client_as(1, OTHER_CLIENT)
        .await?
        .cancel(cancel_of(call_id, "not mine"))
        .await;
    let still = recorded(&cluster, 1, call_id).await?;
    let owner_raw = cluster.raw_client_as(1, CLIENT_ID).await?;
    let stopped = owner_raw.cancel(cancel_of(call_id, "mine")).await?;

    let Err(RawError::Status(refused)) = refused else {
        return Err(format!("the stranger's cancel answered {refused:?}").into());
    };
    assert_eq!(refused.code(), Code::NotFound);
    assert!(!still.cancel_requested);
    assert_eq!(still.state(), WireState::Running);
    let stopped = stopped.status.ok_or("the cancel answered no status")?;
    assert!(stopped.cancel_requested);
    let failure = failed(bounded("the call ending", GRACE, handle.result()).await?)?;
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reason_longer_than_two_hundred_fifty_six_characters_is_refused_invalid_argument_and_the_call_runs_on()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("reason-limit");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let raw = cluster.raw_client(1).await?;

    let too_long = raw.cancel(cancel_of(call_id, &"r".repeat(257))).await;
    let still = recorded(&cluster, 1, call_id).await?;
    let allowed = raw.cancel(cancel_of(call_id, &"r".repeat(256))).await?;

    let Err(RawError::Status(status)) = too_long else {
        return Err(format!("the cancel answered {too_long:?}").into());
    };
    assert_eq!(status.code(), Code::InvalidArgument);
    assert!(!still.cancel_requested);
    assert!(
        allowed
            .status
            .ok_or("the cancel answered no status")?
            .cancel_requested
    );
    drop(handle);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_on_the_callers_stream_and_a_cancel_rpc_end_the_call_alike() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 3)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(2).await?;
    let in_stream = Behaviour::AfterCancelled("never".to_owned()).order_id("in-stream");
    let standalone = Behaviour::AfterCancelled("never".to_owned()).order_id("standalone");
    let mut first = raw.invoke();
    first.send(issue_header_frame(&in_stream)).await?;
    let first_id = accepted_call_id(&mut first).await?;
    let mut second = raw.invoke();
    second.send(issue_header_frame(&standalone)).await?;
    let second_id = accepted_call_id(&mut second).await?;
    for order in [&in_stream, &standalone] {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
    }

    first.send(cancel_frame("done with it")).await?;
    raw.cancel(cancel_of(second_id, "done with it")).await?;
    let first_final = final_of(&mut first).await?;
    let second_final = final_of(&mut second).await?;
    let first_read = recorded(&cluster, 0, first_id).await?;
    let second_read = recorded(&cluster, 0, second_id).await?;

    for done in [&first_final, &second_final] {
        let outcome = done
            .outcome
            .as_ref()
            .ok_or("the final frame has no outcome")?;
        assert_eq!(
            triple(outcome),
            (WireCode::Cancelled, WireExecuted::Unknown, "")
        );
        assert_eq!(outcome.attempts, 1);
        assert_eq!(done.payload, [] as [u8; 0]);
    }
    for read in [&first_read, &second_read] {
        assert_eq!(read.state(), WireState::Running);
        assert!(read.cancel_requested);
        assert_eq!(
            triple(outcome_of(read)?),
            (WireCode::Cancelled, WireExecuted::Unknown, "")
        );
    }
    responder.release("never").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_written_with_the_header_before_the_call_is_accepted_cancels_it_once_it_is_with_executed_no()
-> Test {
    let busy = busy_responder_cluster().await?;
    let raw = busy.cluster.raw_client(2).await?;
    let mut call = raw.invoke();

    call.send(issue_header_frame(&Behaviour::Answer.order_id("early")))
        .await?;
    call.send(cancel_frame("before accepted")).await?;
    let call_id = accepted_call_id(&mut call).await?;
    let done = final_of(&mut call).await?;

    let outcome = done
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(triple(outcome), (WireCode::Cancelled, WireExecuted::No, ""));
    assert_eq!(outcome.call_id, call_id.to_string());
    assert_eq!(
        outcome.attempts, 1,
        "the call was dispatched, so its first attempt began, and no responder ever claimed it"
    );
    busy.responder.exactly("started answer:early", 0).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_that_names_a_call_no_node_admitted_is_told_the_call_is_unknown_and_writes_nothing()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let raw = cluster.raw_client(1).await?;
    let before = written(&cluster).await?;
    let cancelled = CallId::generate();

    let answer = raw.cancel(cancel_of(cancelled, "nobody")).await;
    let read = raw
        .get_call(GetCallRequest {
            call_id: cancelled.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await;

    for refused in [answer.map(|_| ()), read.map(|_| ())] {
        let Err(RawError::Status(status)) = refused else {
            return Err(format!("the node answered {refused:?}").into());
        };
        assert_eq!(
            (status.code(), status.message()),
            (Code::NotFound, "unknown call")
        );
    }
    assert_eq!(written(&cluster).await?, before);
    Ok(())
}

/// The heartbeats of a Session are the only other way a handler learns of a cancel, and this cluster's come
/// far less often than a scenario waits.
fn with_rare_heartbeats(nodes: usize) -> ostrel_e2e::cluster::ClusterOptions {
    ostrel_e2e::cluster::ClusterOptions {
        timing: Timing {
            heartbeat_interval: Duration::from_mins(5),
            lease_ttl: Duration::from_mins(15),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_sent_to_one_node_reaches_the_handler_on_another_node_long_before_its_next_heartbeat()
-> Test {
    let cluster = cluster_with(with_rare_heartbeats(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(2).await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("fast-path");
    let mut call = raw.invoke();
    call.send(issue_header_frame(&order)).await?;
    let call_id = accepted_call_id(&mut call).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    raw.cancel(cancel_of(call_id, "done with it")).await?;

    responder
        .event(
            "the handler seeing the cancel",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let done = final_of(&mut call).await?;
    let outcome = done
        .outcome
        .as_ref()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    responder.release("never").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_by_key_cancels_the_callers_own_call_and_the_same_cancel_again_finds_no_call_holding_the_key()
-> Test {
    let busy = busy_responder_cluster().await?;
    let raw = busy.cluster.raw_client(2).await?;
    let order = Behaviour::Answer.order_id("keyed");
    let mut queued = raw.invoke();
    queued.send(create_header_frame(&order)).await?;
    let accepted = accepted_frame(&mut queued).await?;

    let first = raw
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "by key"))
        .await?;
    let second = raw
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "by key"))
        .await;
    let ended = final_of(&mut queued).await?;
    let read = recorded(&busy.cluster, 1, accepted.call_id.parse()?).await?;

    assert!(!accepted.attached);
    assert_eq!(
        accepted.keepalive_interval,
        Some(prost_types::Duration {
            seconds: 2,
            nanos: 0
        }),
        "the interval the node was configured with"
    );
    let status = first.status.ok_or("the cancel answered no status")?;
    assert_eq!(status.call_id, accepted.call_id);
    assert_eq!(status.state(), WireState::Completed);
    assert!(
        status.cancel_requested,
        "the cancel found the call as {status:?}; the responder said {:?}",
        busy.responder.events.lines()
    );
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Cancelled, WireExecuted::No, ""),
        "the call ended as {status:?}; the responder said {:?}",
        busy.responder.events.lines()
    );
    let Err(RawError::Status(again)) = second else {
        return Err(format!("the same cancel answered {second:?}").into());
    };
    assert_eq!(
        (again.code(), again.message()),
        (Code::NotFound, "unknown call")
    );
    assert_eq!(
        read, status,
        "the call is read by the id the first answer carried"
    );
    assert_eq!(
        triple(
            ended
                .outcome
                .as_ref()
                .ok_or("the final frame has no outcome")?
        ),
        (WireCode::Cancelled, WireExecuted::No, "")
    );
    busy.responder
        .exactly(&format!("started {order}"), 0)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_by_key_cannot_name_another_scopes_call_and_that_call_runs_to_its_end() -> Test {
    let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                authz: Authz {
                    call: Authz::clients_only(&[CLIENT_ID, OTHER_CLIENT]),
                    cancel: Some("true".to_owned()),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let mine = cluster.raw_client(0).await?;
    let theirs = cluster.raw_client_as(1, OTHER_CLIENT).await?;
    let order = Behaviour::Gate("scoped".to_owned()).order_id("other-scope");
    let mut running = mine.invoke();
    running.send(create_header_frame(&order)).await?;
    let accepted = accepted_frame(&mut running).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let stranger = theirs
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "not mine"))
        .await;
    let status = recorded(&cluster, 1, accepted.call_id.parse()?).await?;
    responder.release("scoped").await?;
    let ended = final_of(&mut running).await?;

    let Err(RawError::Status(refusal)) = stranger else {
        return Err(format!("a key of another scope answered {stranger:?}").into());
    };
    assert_eq!(
        (refusal.code(), refusal.message()),
        (Code::NotFound, "unknown call")
    );
    assert_eq!(status.state(), WireState::Running);
    assert!(!status.cancel_requested);
    assert_eq!(
        triple(
            ended
                .outcome
                .as_ref()
                .ok_or("the final frame has no outcome")?
        ),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

fn by_the_sdk() -> Result<CancelReason, Box<dyn std::error::Error>> {
    Ok(CancelReason::try_from("by the sdk".to_owned())?)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sdk_cancels_the_callers_own_call_by_key_and_the_same_cancel_again_finds_no_call_holding_the_key()
-> Test {
    let busy = busy_responder_cluster().await?;
    let order = Behaviour::Answer.order_id("sdk-keyed");
    let queued = accepted(&busy.caller, create_call(&order, LONG_CALL)?).await?;
    let queued_id = queued.call_id();

    let first = busy
        .caller
        .cancel_by_key(Orders::CREATE.parse()?, order.clone(), by_the_sdk()?)
        .await?;
    let second = busy
        .caller
        .cancel_by_key(Orders::CREATE.parse()?, order.clone(), by_the_sdk()?)
        .await;
    let ended = bounded("the cancelled call ending", GRACE, queued.result()).await?;

    assert_eq!(first.call_id(), queued_id);
    assert_eq!(first.state(), CallState::Completed);
    assert!(
        first.cancel_requested(),
        "the cancel found the call as {:?}; the responder said {:?}",
        first.completion(),
        busy.responder.events.lines()
    );
    let Some(Completion::Failed(cancelled)) = first.completion() else {
        return Err(format!(
            "the cancel answered {:?}; the responder said {:?}",
            first.completion(),
            busy.responder.events.lines()
        )
        .into());
    };
    assert_eq!(
        (
            cancelled.code(),
            cancelled.executed(),
            cancelled.detail_code()
        ),
        (OutcomeCode::Cancelled, Executed::No, "")
    );
    assert_eq!(
        second,
        Err(RpcFailed::Refused {
            code: RpcCode::NotFound,
            message: "unknown call".to_owned()
        })
    );
    assert_eq!(&ended, first.completion().ok_or("no completion")?);
    busy.responder
        .exactly(&format!("started {order}"), 0)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sdk_cannot_cancel_by_key_the_call_of_another_client_and_that_call_runs_to_its_end()
-> Test {
    let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                authz: Authz {
                    call: Authz::clients_only(&[CLIENT_ID, OTHER_CLIENT]),
                    cancel: Some("true".to_owned()),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let mine = cluster.client(0).await?;
    cluster.until_serving(&mine).await?;
    let theirs = cluster.client_as(1, OTHER_CLIENT).await?;
    let order = Behaviour::Gate("scoped".to_owned()).order_id("sdk-other-scope");
    let running = accepted(&theirs, create_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let stranger = mine
        .cancel_by_key(Orders::CREATE.parse()?, order.clone(), by_the_sdk()?)
        .await;
    let status = theirs
        .call_status(running.call_id(), StatusRead::StateOnly)
        .await?;
    responder.release("scoped").await?;
    let ended = bounded("the call ending", GRACE, running.result()).await?;

    assert_eq!(
        stranger,
        Err(RpcFailed::Refused {
            code: RpcCode::NotFound,
            message: "unknown call".to_owned()
        })
    );
    assert_eq!(status.state(), CallState::Running);
    assert!(!status.cancel_requested());
    let Completion::Response(payload) = ended else {
        return Err(format!("the call ended {ended:?}").into());
    };
    assert_eq!(
        ostrel_testkit::example_contract::pb::CreateOrderResponse::decode(payload.as_slice())?
            .order_id,
        order
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_hides_an_op_neither_cancels_its_call_by_key_nor_by_id_and_the_call_runs_to_its_end()
-> Test {
    let (cluster, hiding) = cluster_with_a_listener_that_hides_every_op().await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let serving = cluster.raw_client(0).await?;
    let hides = cluster.raw_client(hiding).await?;
    let order = Behaviour::Gate("hidden".to_owned()).order_id("hidden-cancel");
    let mut running = serving.invoke();
    running.send(create_header_frame(&order)).await?;
    let accepted = accepted_frame(&mut running).await?;
    let call_id: CallId = accepted.call_id.parse()?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let by_key = hides
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "by key"))
        .await;
    let by_missing_key = hides
        .cancel(cancel_by_key_of(
            "acme.orders.v1.Orders/Missing",
            &order,
            "by key",
        ))
        .await;
    let by_id = hides.cancel(cancel_of(call_id, "by id")).await;
    let by_unknown_id = hides.cancel(cancel_of(CallId::generate(), "by id")).await;
    let status = recorded(&cluster, 2, call_id).await?;
    responder.release("hidden").await?;
    let ended = final_of(&mut running).await?;

    let refused = |answer: Result<_, RawError>| match answer {
        Err(RawError::Status(status)) => Ok((status.code(), status.message().to_owned())),
        other => Err(format!("the listener that hides the op answered {other:?}")),
    };
    assert_eq!(
        refused(by_key)?,
        (Code::NotFound, "unknown op".to_owned()),
        "a key of a hidden op is answered as a key of an op nobody knows"
    );
    assert_eq!(
        refused(by_missing_key)?,
        (Code::NotFound, "unknown op".to_owned())
    );
    assert_eq!(
        refused(by_id)?,
        (Code::NotFound, "unknown call".to_owned()),
        "the call id of a hidden op's call is answered as an id no call has"
    );
    assert_eq!(
        refused(by_unknown_id)?,
        (Code::NotFound, "unknown call".to_owned())
    );
    assert_eq!(status.state(), WireState::Running);
    assert!(!status.cancel_requested, "no cancel reached the call");
    assert_eq!(
        triple(
            ended
                .outcome
                .as_ref()
                .ok_or("the final frame has no outcome")?
        ),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}
