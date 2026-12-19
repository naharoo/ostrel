//! The writes of the Admin API, and what the cancels of parties leave in the audit log, through real nodes on
//! Redis.

use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::{Cluster, ControlAnswer};
use ostrel_e2e::node_config::CLIENT_ID;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CancelRequest, Deregister, Heartbeat, HeartbeatAck, cancel_request, session_client_frame,
    session_server_frame,
};
use ostrel_sdk::{OutcomeCode, RejectReason};
use reqwest::Method;
use serde_json::{Value, json};

use crate::session::{
    Answer, billing_registration, frame, grant_credits, next_frame, open, orders_registration,
    register, result_frame,
};
use crate::support::{
    LONG_CALL, LONGEST_CALL, Test, accepted, busy_responder_cluster, cluster_serving_contracts,
    create_call, failed, invoice_of, issue_call,
};

fn cancel_of(call_id: CallId, reason: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
        reason: reason.to_owned(),
        on_behalf_of: String::new(),
    }
}

pub(crate) fn items(body: &Value) -> Vec<Value> {
    body.get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_a_caller_makes_over_grpc_is_audited_once_with_its_client_and_reason_and_a_repeat_is_not()
-> Test {
    let busy = busy_responder_cluster().await?;
    let raw = busy.cluster.raw_client(2).await?;
    let first = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("audited-first"), LONG_CALL)?,
    )
    .await?
    .call_id();
    let marker = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("audited-marker"), LONG_CALL)?,
    )
    .await?
    .call_id();

    raw.cancel(cancel_of(first, "the first reason")).await?;
    raw.cancel(cancel_of(first, "a repeat")).await?;
    raw.cancel(cancel_of(marker, "the marker")).await?;
    let audited = until("the marker's cancel is audited", GRACE, || async {
        let answer = busy
            .cluster
            .admin_get(0, "/audit?action=call.cancelled")
            .await
            .ok()?;
        items(&answer.body)
            .iter()
            .any(|item| text(item, "/target") == marker.to_string())
            .then_some(answer)
    })
    .await?;

    let mut records: Vec<(String, String, String, String, String)> = items(&audited.body)
        .iter()
        .map(|item| {
            (
                text(item, "/target"),
                text(item, "/actor/surface"),
                text(item, "/actor/clientId"),
                text(item, "/details/reason"),
                text(item, "/outcome"),
            )
        })
        .collect();
    records.sort();
    let mut expected = vec![
        (
            first.to_string(),
            "grpc".to_owned(),
            CLIENT_ID.to_owned(),
            "the first reason".to_owned(),
            "accepted".to_owned(),
        ),
        (
            marker.to_string(),
            "grpc".to_owned(),
            CLIENT_ID.to_owned(),
            "the marker".to_owned(),
            "accepted".to_owned(),
        ),
    ];
    expected.sort();
    assert_eq!(records, expected, "{:?}", audited.body);
    Ok(())
}

async fn admin_post(
    cluster: &Cluster,
    path: &str,
    body: Value,
) -> Result<ControlAnswer, Box<dyn std::error::Error>> {
    let admin = cluster.admin_token()?;
    Ok(cluster
        .admin_request(0, Method::POST, path, &admin, Some(body))
        .await?)
}

/// How many calls the listing of `query` holds, read page by page through node 0.
pub(crate) async fn calls_listed(
    cluster: &Cluster,
    query: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    calls_listed_through(cluster, 0, query).await
}

/// How many calls the listing of `query` holds, read page by page through `node`.
pub(crate) async fn calls_listed_through(
    cluster: &Cluster,
    node: usize,
    query: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let mut count = 0;
    let mut cursor = String::new();
    loop {
        let page = cluster
            .admin_get(node, &format!("/calls?{query}&limit=100{cursor}"))
            .await?;
        assert_eq!(page.status, 200, "{:?}", page.body);
        count += items(&page.body).len();
        match page.body.get("next").and_then(Value::as_str) {
            Some(next) => cursor = format!("&cursor={next}"),
            None => return Ok(count),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_cancels_a_queued_call_and_a_repeat_changes_nothing_and_is_recorded_so() -> Test
{
    let busy = busy_responder_cluster().await?;
    let queued = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("queued"), LONG_CALL)?,
    )
    .await?;
    let call_id = queued.call_id().to_string();
    until("the call is queued", GRACE, || async {
        (calls_listed(
            &busy.cluster,
            "state=QUEUED&op=acme.billing.v1.Invoices/Issue",
        )
        .await
        .ok()?
            == 1)
            .then_some(())
    })
    .await?;
    let path = format!("/calls/{call_id}:cancel");

    let first = admin_post(&busy.cluster, &path, json!({"reason": "an operator"})).await?;
    let repeat = admin_post(&busy.cluster, &path, json!({"reason": "again"})).await?;
    let audited = until("both cancels are audited", GRACE, || async {
        let answer = busy
            .cluster
            .admin_get(0, "/audit?action=call.cancelled")
            .await
            .ok()?;
        (items(&answer.body).len() == 2).then_some(answer)
    })
    .await?;
    let completion = bounded("the caller's answer", GRACE, queued.result()).await?;

    assert_eq!(
        (first.status, repeat.status),
        (200, 200),
        "{first:?} {repeat:?}"
    );
    for answer in [&first, &repeat] {
        assert_eq!(text(&answer.body, "/callId"), call_id);
        assert_eq!(text(&answer.body, "/state"), "COMPLETED");
        assert_eq!(text(&answer.body, "/outcome/code"), "CANCELLED");
        assert_eq!(text(&answer.body, "/outcome/executed"), "NO");
    }
    assert_eq!(
        (first.body["made"].clone(), repeat.body["made"].clone()),
        (json!(true), json!(false))
    );
    let mut recorded: Vec<(String, String)> = items(&audited.body)
        .iter()
        .map(|item| (text(item, "/details/reason"), text(item, "/details/effect")))
        .collect();
    recorded.sort();
    assert_eq!(
        recorded,
        vec![
            ("again".to_owned(), "none".to_owned()),
            ("an operator".to_owned(), String::new())
        ]
    );
    let failure = failed(completion)?;
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    busy.responder.exactly("started answer:queued", 0).await?;
    Ok(())
}

const QUEUED_CREATES: usize = 120;
const QUEUED_ISSUES: usize = 3;

#[tokio::test(flavor = "multi_thread")]
async fn a_bulk_cancel_over_more_than_a_page_of_calls_counts_them_exactly_leaves_other_ops_alone_and_a_rerun_cancels_none()
-> Test {
    let busy = busy_responder_cluster().await?;
    let mut creates = Vec::new();
    for number in 0..QUEUED_CREATES {
        let order = Behaviour::Answer.order_id(&format!("bulk-{number}"));
        creates.push(accepted(&busy.caller, create_call(&order, LONG_CALL)?).await?);
    }
    let mut issues = Vec::new();
    for number in 0..QUEUED_ISSUES {
        let order = Behaviour::Answer.order_id(&format!("other-{number}"));
        issues.push(accepted(&busy.caller, issue_call(&order, LONG_CALL)?).await?);
    }
    until("every call is queued", GRACE, || async {
        let creating = calls_listed(
            &busy.cluster,
            &format!("state=QUEUED&op={}", Orders::CREATE),
        )
        .await
        .ok()?;
        let issuing = calls_listed(
            &busy.cluster,
            "state=QUEUED&op=acme.billing.v1.Invoices/Issue",
        )
        .await
        .ok()?;
        (creating == QUEUED_CREATES && issuing == QUEUED_ISSUES).then_some(())
    })
    .await?;
    let body = json!({"op": Orders::CREATE, "state": "QUEUED", "reason": "a bulk"});

    let first = admin_post(&busy.cluster, "/calls:cancel", body.clone()).await?;
    let rerun = admin_post(&busy.cluster, "/calls:cancel", body).await?;
    let creating = calls_listed(
        &busy.cluster,
        &format!("state=QUEUED&op={}", Orders::CREATE),
    )
    .await?;
    let issuing = calls_listed(
        &busy.cluster,
        "state=QUEUED&op=acme.billing.v1.Invoices/Issue",
    )
    .await?;
    let holding = busy
        .cluster
        .admin_get(0, &format!("/calls/{}", busy.occupying_orders.call_id()))
        .await?;
    let last = creates.pop().ok_or("no call was made")?;
    let completion = bounded("a cancelled call's answer", GRACE, last.result()).await?;

    assert_eq!(first.status, 200, "{:?}", first.body);
    assert_eq!(
        (first.body["cancelled"].clone(), first.body["more"].clone()),
        (json!(QUEUED_CREATES), json!(false)),
        "{:?}",
        first.body
    );
    assert_eq!(rerun.body["cancelled"], json!(0), "{:?}", rerun.body);
    assert_eq!((creating, issuing), (0, QUEUED_ISSUES));
    assert_eq!(
        text(&holding.body, "/state"),
        "RUNNING",
        "{:?}",
        holding.body
    );
    assert_eq!(failed(completion)?.code(), OutcomeCode::Cancelled);
    Ok(())
}

/// More calls than one bulk cancels, which is a thousand.
const PAST_THE_CAP: usize = 1_005;

/// The mutation that fails it: the bulk has no cap, and the first request cancels all of them.
#[tokio::test(flavor = "multi_thread")]
async fn a_bulk_cancel_stops_at_its_cap_of_a_thousand_calls_says_more_remain_and_a_rerun_takes_the_rest()
-> Test {
    let busy = busy_responder_cluster().await?;
    for number in 0..PAST_THE_CAP {
        let order = Behaviour::Answer.order_id(&format!("cap-{number}"));
        // The handle is let go at once: a thousand live streams are what one connection allows, and a call a
        // caller lets go of stays queued.
        drop(accepted(&busy.caller, create_call(&order, LONG_CALL)?).await?);
    }
    let queued = || async {
        calls_listed(
            &busy.cluster,
            &format!("state=QUEUED&op={}", Orders::CREATE),
        )
        .await
    };
    until("every call is queued", GRACE * 4, || async {
        (queued().await.ok()? == PAST_THE_CAP).then_some(())
    })
    .await?;
    let body = json!({"op": Orders::CREATE, "state": "QUEUED", "reason": "a bulk"});

    let first = admin_post(&busy.cluster, "/calls:cancel", body.clone()).await?;
    let left_after_the_first = queued().await?;
    let second = admin_post(&busy.cluster, "/calls:cancel", body).await?;
    let left_after_the_second = queued().await?;

    assert_eq!(first.status, 200, "{:?}", first.body);
    assert_eq!(
        (first.body["cancelled"].clone(), first.body["more"].clone()),
        (json!(1_000), json!(true)),
        "{:?}",
        first.body
    );
    assert_eq!(left_after_the_first, PAST_THE_CAP - 1_000);
    assert_eq!(
        (
            second.body["cancelled"].clone(),
            second.body["more"].clone()
        ),
        (json!(PAST_THE_CAP - 1_000), json!(false)),
        "{:?}",
        second.body
    );
    assert_eq!(left_after_the_second, 0);
    Ok(())
}

async fn heartbeat_ack(
    session: &mut crate::session::Session,
    attempts: Vec<ostrel_gateway_proto::ostrel::gateway::v1::AttemptRef>,
) -> Result<HeartbeatAck, Box<dyn std::error::Error>> {
    session
        .send(frame(session_client_frame::Frame::Heartbeat(Heartbeat {
            in_flight: attempts
                .into_iter()
                .map(
                    |attempt| ostrel_gateway_proto::ostrel::gateway::v1::AttemptHeartbeat {
                        r#ref: Some(attempt),
                        progress: None,
                    },
                )
                .collect(),
        })))
        .await?;
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::HeartbeatAck(ack)) => return Ok(ack),
            Some(_) => {}
            None => return Err("the session ended".into()),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forced_removal_lets_the_attempt_in_flight_finish_and_the_session_registers_again() -> Test
{
    let cluster = cluster_serving_contracts(1).await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(removed) =
        register(&mut session, billing_registration("first", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &removed.reg_id, 2).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call("INV-in-flight", LONGEST_CALL)?).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    let admin = cluster.admin_token()?;

    let removal = cluster
        .admin_request(
            0,
            Method::DELETE,
            &format!("/registrations/{}", removed.reg_id),
            &admin,
            None,
        )
        .await?;
    let ack = heartbeat_ack(&mut session, vec![attempt.clone()]).await?;
    session
        .send(result_frame(&attempt, "INV-in-flight"))
        .await?;
    let session_server_frame::Frame::ResultAck(accepted_result) = next_frame(&mut session).await?
    else {
        return Err("the result was not acknowledged".into());
    };
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let Answer::Registered(again) =
        register(&mut session, billing_registration("second", "raw")).await?
    else {
        return Err("the session could not register again".into());
    };
    grant_credits(&mut session, &again.reg_id, 1).await?;
    let second = accepted(&caller, issue_call("INV-after", LONGEST_CALL)?).await?;
    let session_server_frame::Frame::Invocation(next) = next_frame(&mut session).await? else {
        return Err("the new registration was given no invocation".into());
    };
    let claimed_under = next.reg_id.clone();
    session
        .send(result_frame(
            &next
                .r#ref
                .ok_or("the invocation has no attempt reference")?,
            "INV-after",
        ))
        .await?;
    let second_completion = bounded("the second call ending", GRACE, second.result()).await?;

    assert_eq!(removal.status, 200, "{:?}", removal.body);
    let states: Vec<(String, bool)> = ack
        .registrations
        .iter()
        .map(|state| (state.reg_id.clone(), state.live))
        .collect();
    assert_eq!(states, vec![(removed.reg_id.clone(), false)]);
    assert_ne!(again.reg_id, removed.reg_id);
    assert_eq!(
        claimed_under, again.reg_id,
        "the second call was claimed under the new registration, though the removed one still had a credit"
    );
    assert_eq!(
        (accepted_result.accepted, accepted_result.retry),
        (true, false)
    );
    assert_eq!(invoice_of(completion)?, "INV-in-flight");
    assert_eq!(invoice_of(second_completion)?, "INV-after");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contract_is_deleted_once_nothing_uses_it_and_a_second_node_then_answers_its_callers_not_found()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, orders_registration("orders", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    let admin = cluster.admin_token()?;
    let path = format!("/contracts/{}", example_contract::PACKAGE);
    let delete = || async {
        cluster
            .admin_request(0, Method::DELETE, &path, &admin, None)
            .await
    };

    let in_use = delete().await?;
    session
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id: registered.reg_id,
        })))
        .await?;
    crate::session::heartbeat_acked(&mut session).await?;
    let deleted = delete().await?;
    until(
        "the second node no longer holds the contract",
        GRACE,
        || async {
            let listed = cluster.admin_get(1, "/contracts").await.ok()?;
            (!items(&listed.body)
                .iter()
                .any(|item| item["package"] == example_contract::PACKAGE))
            .then_some(())
        },
    )
    .await?;
    let caller = cluster.client(1).await?;
    let completion = caller.call(create_call("INV-gone", LONG_CALL)?).await;
    let revisions = cluster.admin_get(1, &format!("{path}/revisions")).await?;
    let audited = until("the deletion is audited", GRACE, || async {
        let answer = cluster
            .admin_get(0, "/audit?action=contract.deleted")
            .await
            .ok()?;
        (items(&answer.body).len() == 2).then_some(answer)
    })
    .await?;

    assert_eq!(in_use.status, 409, "{:?}", in_use.body);
    assert_eq!(in_use.body["ops"], json!([Orders::CREATE]));
    assert_eq!(deleted.status, 200, "{:?}", deleted.body);
    assert_eq!(deleted.body["package"], json!(example_contract::PACKAGE));
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.reject_reason()),
        (OutcomeCode::Rejected, RejectReason::NotFound)
    );
    assert_eq!(revisions.status, 404, "{:?}", revisions.body);
    let mut outcomes: Vec<(String, String)> = items(&audited.body)
        .iter()
        .map(|item| (text(item, "/outcome"), text(item, "/target")))
        .collect();
    outcomes.sort();
    assert_eq!(
        outcomes,
        vec![
            ("accepted".to_owned(), example_contract::PACKAGE.to_owned()),
            ("denied".to_owned(), example_contract::PACKAGE.to_owned()),
        ]
    );
    Ok(())
}
