//! `ostrel ctl` as an operator runs it, against the control port of a real node.

use ostrel_e2e::cluster::{CliRun, Cluster, ClusterError};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::OutcomeCode;
use serde_json::Value;

use crate::support::{LONG_CALL, Test, accepted, busy_responder_cluster, failed, issue_call};

fn json_of(run: &CliRun) -> Result<Value, serde_json::Error> {
    assert_eq!((run.code, run.stderr.as_str()), (Some(0), ""), "{run:?}");
    Ok(serde_json::from_str(&run.stdout)?)
}

async fn ctl(
    cluster: &Cluster,
    token: &str,
    control: &str,
    arguments: &[&str],
) -> Result<CliRun, ClusterError> {
    let mut all = vec!["ctl", "--server", control, "--output", "json"];
    all.extend_from_slice(arguments);
    cluster.run_cli(token, &all).await
}

fn members(array: &Value, name: &str) -> Vec<String> {
    array
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item.get(name).and_then(Value::as_str).map(str::to_owned))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_lists_contracts_cancels_a_queued_call_and_finds_the_cancel_in_the_audit() -> Test
{
    let busy = busy_responder_cluster().await?;
    let token = busy.cluster.admin_token()?;
    let control = busy.cluster.node(0).control_url();
    let queued = accepted(
        &busy.caller,
        issue_call(&Behaviour::Answer.order_id("ctl-queued"), LONG_CALL)?,
    )
    .await?;
    let call_id = queued.call_id().to_string();
    let contracts = json_of(&ctl(&busy.cluster, &token, &control, &["contracts", "list"]).await?)?;
    let listed = until("the queued call is listed by the binary", GRACE, || async {
        let run = ctl(
            &busy.cluster,
            &token,
            &control,
            &["calls", "list", "--state", "queued"],
        )
        .await
        .ok()?;
        let calls = json_of(&run).ok()?;
        members(&calls, "callId")
            .contains(&call_id)
            .then_some(calls)
    })
    .await?;
    let cancelled = json_of(
        &ctl(
            &busy.cluster,
            &token,
            &control,
            &["calls", "cancel", &call_id, "--reason", "from the ctl"],
        )
        .await?,
    )?;
    let completion = bounded("the caller's answer", GRACE, queued.result()).await?;
    let audited = until(
        "the cancel is in the audit the binary lists",
        GRACE,
        || async {
            let run = ctl(&busy.cluster, &token, &control, &["audit", "list"])
                .await
                .ok()?;
            let events = json_of(&run).ok()?;
            members(&events, "target")
                .contains(&call_id)
                .then_some(events)
        },
    )
    .await?;

    assert!(
        members(&contracts, "package").contains(&"acme.billing.v1".to_owned()),
        "{contracts}"
    );
    assert_eq!(members(&listed, "state"), vec!["QUEUED".to_owned()]);
    assert_eq!(
        cancelled["callId"],
        Value::String(call_id.clone()),
        "{cancelled}"
    );
    assert_eq!(cancelled["state"], "COMPLETED");
    assert_eq!(cancelled["made"], Value::Bool(true));
    let event = audited
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .find(|event| event["target"] == Value::String(call_id.clone()))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(event["action"], "call.cancelled", "{audited}");
    assert_eq!(event["details"]["reason"], "from the ctl");
    let failure = failed(completion)?;
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_prints_a_refused_request_on_the_error_stream_and_leaves_with_one() -> Test {
    let busy = busy_responder_cluster().await?;
    let token = busy.cluster.admin_token()?;
    let control = busy.cluster.node(0).control_url();

    let refused = busy
        .cluster
        .run_cli(
            &token,
            &["ctl", "--server", &control, "calls", "get", "no-such-call"],
        )
        .await?;

    assert_eq!(refused.code, Some(1), "{refused:?}");
    assert_eq!(refused.stdout, "");
    assert_eq!(refused.stderr, "Not found (404): no call has this id\n");
    Ok(())
}
