//! Joining a call that exists: who may, what a node says when it will not, what is left of a call after its
//! result and its record expire, and what the SDK does when its connection to a node is cut.

use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::pb as billing;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::RawError;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, CancelRequest, Executed as WireExecuted, GetCallRequest,
    OutcomeCode as WireCode, RejectReason as WireReason, cancel_request,
};
use prost::Message as _;
use tonic::Code;

use crate::support::{
    LONG_CALL, Test, accepted, accepted_call_id, attach_header_frame, cluster_serving_contracts,
    cluster_with, cluster_with_a_listener_that_hides_every_op, final_of, invoice_of, issue_call,
    issue_header_frame, options, outcome_of, recorded, triple,
};

const OTHER_CLIENT: &str = "e2e-other";

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_did_not_make_the_call_cannot_attach_to_it_nor_read_it_and_learns_nothing_of_it()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                authz: Authz {
                    cancel: Some("true".to_owned()),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("attach-rule");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let stranger = cluster.raw_client_as(2, OTHER_CLIENT).await?;

    let mut attaching = stranger.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let attached = final_of(&mut attaching).await?;
    let mut unknown = stranger.attach();
    unknown
        .send(attach_header_frame(CallId::generate()))
        .await?;
    let unattached = final_of(&mut unknown).await?;
    let read = stranger
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await;

    let refusal = |done: &ostrel_gateway_proto::ostrel::gateway::v1::Final| {
        done.outcome.as_ref().map(|outcome| {
            (
                outcome.code(),
                outcome.executed(),
                outcome.reject_reason(),
                outcome.detail.clone(),
                outcome.call_id.clone(),
                done.payload.clone(),
            )
        })
    };
    assert_eq!(
        refusal(&attached),
        Some((
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::NotFound,
            "unknown call".to_owned(),
            String::new(),
            Vec::new()
        ))
    );
    assert_eq!(refusal(&attached), refusal(&unattached));
    let Err(RawError::Status(status)) = read else {
        return Err(format!("the stranger's read answered {read:?}").into());
    };
    assert_eq!(
        (status.code(), status.message()),
        (Code::NotFound, "unknown call")
    );
    let owner_read = recorded(&cluster, 2, call_id).await?;
    assert_eq!(owner_read.state(), WireState::Running);
    responder.release("held").await?;
    assert_eq!(invoice_of(handle.result().await)?, invoice_number(&order));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_that_made_a_call_attaches_to_it_from_any_node_and_is_answered_accepted_then_the_result()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("owner-attach");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let raw = cluster.raw_client(2).await?;
    let mut attaching = raw.attach();

    attaching.send(attach_header_frame(call_id)).await?;
    let joined = accepted_call_id(&mut attaching).await?;
    responder.release("held").await?;
    let done = final_of(&mut attaching).await?;

    assert_eq!(joined, call_id);
    let outcome = outcome_of_final(&done)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(
        billing::Invoice::decode(done.payload.as_slice())?.number,
        invoice_number(&order)
    );
    drop(handle);
    Ok(())
}

fn outcome_of_final(
    done: &ostrel_gateway_proto::ostrel::gateway::v1::Final,
) -> Result<&ostrel_gateway_proto::ostrel::gateway::v1::Outcome, Box<dyn std::error::Error>> {
    done.outcome
        .as_ref()
        .ok_or_else(|| "the final frame has no outcome".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn get_call_says_where_a_call_stands_in_each_state_a_scenario_can_hold_it_in() -> Test {
    let busy = crate::support::busy_responder_cluster().await?;
    let cluster = &busy.cluster;
    let raw = cluster.raw_client(2).await?;
    let occupying_id = busy.occupying.call_id();
    let queued = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("queued"), LONG_CALL)?,
    )
    .await?;
    let queued_id = queued.call_id();

    let running = recorded(cluster, 2, occupying_id).await?;
    let waiting = until("the call queued", GRACE, || async {
        let status = recorded(cluster, 2, queued_id).await.ok()?;
        (status.state() != WireState::Admitted).then_some(status)
    })
    .await?;
    let short = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("short"), Duration::from_secs(3))?,
    )
    .await?;
    let short_id = short.call_id();
    short.result().await;
    let expired = recorded(cluster, 2, short_id).await?;
    busy.occupying
        .cancel(ostrel_sdk::CancelReason::try_from("stop".to_owned())?)
        .await?;
    let stopping = recorded(cluster, 2, occupying_id).await?;
    queued
        .cancel(ostrel_sdk::CancelReason::try_from("stop".to_owned())?)
        .await?;
    let cancelled = recorded(cluster, 2, queued_id).await?;
    drop(raw);

    assert_eq!(running.state(), WireState::Running);
    assert!(!running.cancel_requested);
    assert_eq!(running.outcome, None);
    assert!(running.deadline.is_some());
    assert_eq!(waiting.state(), WireState::Queued);
    assert!(!waiting.cancel_requested);
    assert_eq!(waiting.outcome, None);
    assert_eq!(stopping.state(), WireState::Running);
    assert!(stopping.cancel_requested);
    assert_eq!(
        triple(outcome_of(&stopping)?),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    assert_eq!(cancelled.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&cancelled)?),
        (WireCode::Cancelled, WireExecuted::No, "")
    );
    assert_eq!(expired.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&expired)?),
        (WireCode::DeadlineExceeded, WireExecuted::No, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn get_call_reads_each_way_a_call_can_end_with_the_outcome_it_ended_with() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let raw = cluster.raw_client(2).await?;
    let mut nobody = raw.invoke();
    nobody.send(issue_header_frame("nobody")).await?;
    let unserved_id = accepted_call_id(&mut nobody).await?;
    final_of(&mut nobody).await?;
    let responder = cluster.responder(1, "warehouse", 3)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let answered = accepted(&caller, issue_call("answered", LONG_CALL)?).await?;
    let answered_id = answered.call_id();
    answered.result().await;
    let panicked = accepted(
        &caller,
        issue_call(
            &Behaviour::Panic("boom".to_owned()).order_id("panicked"),
            LONG_CALL,
        )?,
    )
    .await?;
    let panicked_id = panicked.call_id();
    panicked.result().await;
    let hang = Behaviour::Hang.order_id("late");
    let late = accepted(&caller, issue_call(&hang, Duration::from_secs(4))?).await?;
    let late_id = late.call_id();
    responder
        .event("the handler starting", &format!("started {hang}"), GRACE)
        .await?;
    late.result().await;

    for (call_id, expected) in [
        (unserved_id, (WireCode::NoResponders, WireExecuted::No)),
        (answered_id, (WireCode::Ok, WireExecuted::Yes)),
        (
            panicked_id,
            (WireCode::ResponderFailed, WireExecuted::Unknown),
        ),
    ] {
        let status = recorded(&cluster, 2, call_id).await?;
        assert_eq!(status.state(), WireState::Completed, "{call_id}");
        let outcome = outcome_of(&status)?;
        assert_eq!(
            (
                outcome.code(),
                outcome.executed(),
                outcome.detail_code.as_str()
            ),
            (expected.0, expected.1, ""),
            "{call_id}"
        );
    }
    let late = recorded(&cluster, 2, late_id).await?;
    assert_eq!(
        late.state(),
        WireState::Running,
        "its handler never stopped"
    );
    assert!(!late.cancel_requested);
    assert_eq!(
        triple(outcome_of(&late)?),
        (WireCode::DeadlineExceeded, WireExecuted::Unknown, "")
    );
    drop(responder);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_id_the_client_never_was_given_reads_not_found_and_so_does_one_that_is_not_an_id()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let raw = cluster.raw_client(0).await?;

    let unknown = raw
        .get_call(GetCallRequest {
            call_id: CallId::generate().to_string(),
            ..GetCallRequest::default()
        })
        .await;
    let malformed = raw
        .get_call(GetCallRequest {
            call_id: "not-a-call".to_owned(),
            ..GetCallRequest::default()
        })
        .await;

    let (Err(RawError::Status(unknown)), Err(RawError::Status(malformed))) = (unknown, malformed)
    else {
        return Err("a read of no call was answered with a call".into());
    };
    assert_eq!(
        (unknown.code(), unknown.message()),
        (Code::NotFound, "unknown call")
    );
    assert_eq!(malformed.code(), Code::InvalidArgument);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_hides_an_op_neither_reads_nor_attaches_to_its_call_and_the_call_runs_to_its_end()
-> Test {
    let (cluster, hiding) = cluster_with_a_listener_that_hides_every_op().await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("hidden".to_owned()).order_id("hidden-attach");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let hides = cluster.raw_client(hiding).await?;
    let get = |call_id: CallId| GetCallRequest {
        call_id: call_id.to_string(),
        include_result: true,
        on_behalf_of: String::new(),
    };

    let read = hides.get_call(get(call_id)).await;
    let read_unknown = hides.get_call(get(CallId::generate())).await;
    let mut attaching = hides.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let attached = final_of(&mut attaching).await?;
    let mut unknown = hides.attach();
    unknown
        .send(attach_header_frame(CallId::generate()))
        .await?;
    let unattached = final_of(&mut unknown).await?;
    let status = recorded(&cluster, 2, call_id).await?;
    responder.release("hidden").await?;

    let refused = |answer: Result<_, RawError>| match answer {
        Err(RawError::Status(status)) => Ok((status.code(), status.message().to_owned())),
        other => Err(format!("the listener that hides the op answered {other:?}")),
    };
    assert_eq!(
        refused(read)?,
        (Code::NotFound, "unknown call".to_owned()),
        "the call of a hidden op is read as a call that does not exist"
    );
    assert_eq!(
        refused(read_unknown)?,
        (Code::NotFound, "unknown call".to_owned())
    );
    let rejection = |done: &ostrel_gateway_proto::ostrel::gateway::v1::Final| {
        done.outcome.as_ref().map(|outcome| {
            (
                outcome.code(),
                outcome.executed(),
                outcome.reject_reason(),
                outcome.detail.clone(),
                outcome.call_id.clone(),
                done.payload.clone(),
            )
        })
    };
    assert_eq!(
        rejection(&attached),
        Some((
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::NotFound,
            "unknown call".to_owned(),
            String::new(),
            Vec::new()
        ))
    );
    assert_eq!(rejection(&attached), rejection(&unattached));
    assert_eq!(status.state(), WireState::Running);
    assert_eq!(invoice_of(handle.result().await)?, invoice_number(&order));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_hides_an_op_still_neither_reads_attaches_to_nor_cancels_its_call_after_the_call_ended_ok()
-> Test {
    let (cluster, hiding) = cluster_with_a_listener_that_hides_every_op().await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let owner = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Answer.order_id("hidden-finished");
    let handle = accepted(&owner, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    assert_eq!(invoice_of(handle.result().await)?, invoice_number(&order));
    let before = recorded(&cluster, 2, call_id).await?;
    let hides = cluster.raw_client(hiding).await?;

    let read = hides
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await;
    let mut attaching = hides.attach();
    attaching.send(attach_header_frame(call_id)).await?;
    let attached = final_of(&mut attaching).await?;
    let cancelled = hides
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
            reason: "by id".to_owned(),
            on_behalf_of: String::new(),
        })
        .await;
    let after = recorded(&cluster, 2, call_id).await?;

    assert_eq!(before.state(), WireState::Completed);
    let Err(RawError::Status(read)) = read else {
        return Err("a finished call of a hidden op was read".into());
    };
    assert_eq!(
        (read.code(), read.message()),
        (Code::NotFound, "unknown call")
    );
    let outcome = attached
        .outcome
        .as_ref()
        .ok_or("the final has no outcome")?;
    assert_eq!(
        (
            outcome.code(),
            outcome.executed(),
            outcome.reject_reason(),
            outcome.detail.as_str(),
            outcome.call_id.as_str(),
            attached.payload.as_slice()
        ),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::NotFound,
            "unknown call",
            "",
            &[][..]
        ),
        "the attach to a finished call of a hidden op hands out no result"
    );
    let Err(RawError::Status(cancelled)) = cancelled else {
        return Err("a finished call of a hidden op was cancelled".into());
    };
    assert_eq!(
        (cancelled.code(), cancelled.message()),
        (Code::NotFound, "unknown call")
    );
    assert_eq!(after, before, "the call is as the cancel found it");
    Ok(())
}
