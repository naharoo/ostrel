//! The writes of the Admin API, and what the cancels of parties leave in the audit log, through real nodes on
//! Redis.

use ostrel_e2e::node_config::CLIENT_ID;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{CancelRequest, cancel_request};
use serde_json::Value;

use crate::support::{LONG_CALL, Test, accepted, busy_responder_cluster, issue_call};

fn cancel_of(call_id: CallId, reason: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
        reason: reason.to_owned(),
        on_behalf_of: String::new(),
    }
}

fn items(body: &Value) -> Vec<Value> {
    body.get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_a_caller_makes_over_grpc_is_audited_once_with_its_client_and_reason_and_a_repeat_is_not() -> Test {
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
