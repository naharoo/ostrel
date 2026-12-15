//! The acceptance of the audit log, the Admin API and `ostrel ctl`: an operator cancels a running call and a
//! viewer is refused, each audited; the effective policy of an op names the layer of every value; an audit
//! record past `audit.retention` is gone from the Backend.

use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_e2e::cluster::{CliRun, Cluster, ClusterError, ClusterOptions};
use ostrel_e2e::config_options::{
    ADMIN_SUBJECT, ConfigOptions, ControlPrincipal, ControlRole, TOKENS_OUT_OF_REACH_OF_THE_CLOCK,
};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::OutcomeCode;
use ostrel_testkit::example_contract;
use reqwest::Method;
use serde_json::{Value, json};

use crate::support::{
    BILLING_PACKAGE, LONG_CALL, Test, accepted, cluster_with, failed, issue_call, options,
};
use ostrel_testkit::billing_contract::DESCRIPTOR_SET;

const OPERATOR: &str = "e2e-operator";
const VIEWER: &str = "e2e-viewer";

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

fn json_of(run: &CliRun) -> Result<Value, Box<dyn std::error::Error>> {
    assert_eq!((run.code, run.stderr.as_str()), (Some(0), ""), "{run:?}");
    Ok(serde_json::from_str(&run.stdout)?)
}

fn array(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The audit records about the call: its cancel, which names it as target, and the refusal of a cancel of it,
/// which names the request in its details.
fn concerning(events: &Value, call_id: &str) -> Vec<Value> {
    array(events)
        .into_iter()
        .filter(|event| {
            event["target"] == json!(call_id) || text(event, "/details/detail").contains(call_id)
        })
        .collect()
}

fn assert_the_cancel_and_the_refusal_are_audited(audit: &Value, call_id: &str) {
    let mut records: Vec<(String, String, String, String, String)> = concerning(audit, call_id)
        .iter()
        .map(|event| {
            (
                text(event, "/action"),
                text(event, "/actor/subject"),
                text(event, "/outcome"),
                text(event, "/details/reason"),
                text(event, "/details/detail"),
            )
        })
        .collect();
    records.sort();
    assert_eq!(
        records,
        vec![
            (
                "call.cancelled".to_owned(),
                OPERATOR.to_owned(),
                "accepted".to_owned(),
                "the operator says stop".to_owned(),
                String::new()
            ),
            (
                "control.denied".to_owned(),
                VIEWER.to_owned(),
                "denied".to_owned(),
                String::new(),
                format!(
                    "POST /api/v1/calls/{call_id}:cancel needs the `operator` role and the bearer token grants `viewer`"
                )
            ),
        ],
        "{audit}"
    );
}

async fn operated_cluster() -> Result<Cluster, Box<dyn std::error::Error>> {
    cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                control_principals: vec![
                    ControlPrincipal::new(VIEWER, ControlRole::Viewer),
                    ControlPrincipal::new(OPERATOR, ControlRole::Operator),
                ],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    })
    .await
}

async fn running_call_listed(
    cluster: &Cluster,
    token: &str,
    control: &str,
    call_id: &str,
) -> Result<Value, Box<dyn std::error::Error>> {
    Ok(until(
        "the running call is listed by ostrel ctl",
        GRACE,
        || async {
            let run = ctl(
                cluster,
                token,
                control,
                &["calls", "list", "--state", "running"],
            )
            .await
            .ok()?;
            let calls = json_of(&run).ok()?;
            array(&calls)
                .iter()
                .any(|call| call["callId"] == json!(call_id))
                .then_some(calls)
        },
    )
    .await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_operator_lists_a_running_call_and_cancels_it_with_ostrel_ctl_the_cancel_is_in_the_audit_log_with_the_operators_subject_and_a_viewer_is_refused_the_same_cancel_which_is_audited_too()
-> Test {
    let cluster = operated_cluster().await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("answer".to_owned()).order_id("m6-cancel");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let call_id = handle.call_id().to_string();
    let control = cluster.node(2).control_url();
    let operator = cluster.issuer.token(OPERATOR)?;
    let viewer = cluster.issuer.token(VIEWER)?;
    let admin = cluster.admin_token()?;

    let listed = running_call_listed(&cluster, &operator, &control, &call_id).await?;
    let refused = ctl(
        &cluster,
        &viewer,
        &control,
        &["calls", "cancel", &call_id, "--reason", "a viewer tries"],
    )
    .await?;
    let untouched =
        json_of(&ctl(&cluster, &operator, &control, &["calls", "get", &call_id]).await?)?;
    let cancelled = json_of(
        &ctl(
            &cluster,
            &operator,
            &control,
            &[
                "calls",
                "cancel",
                &call_id,
                "--reason",
                "the operator says stop",
            ],
        )
        .await?,
    )?;
    responder
        .event(
            "the Responder told to stop",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    responder.release("answer").await?;
    let completion = bounded("the caller's answer", GRACE, handle.result()).await?;
    let audit = until(
        "the cancel and the refusal are in the audit log ctl reads",
        GRACE,
        || async {
            let run = ctl(&cluster, &admin, &control, &["audit", "list"])
                .await
                .ok()?;
            let events = json_of(&run).ok()?;
            (concerning(&events, &call_id).len() == 2).then_some(events)
        },
    )
    .await?;

    let listed_ours: Vec<Value> = array(&listed)
        .into_iter()
        .filter(|call| call["callId"] == json!(call_id))
        .collect();
    assert_eq!(listed_ours.len(), 1, "{listed}");
    assert_eq!(text(&listed_ours[0], "/state"), "RUNNING", "{listed}");
    assert_eq!(
        (refused.code, refused.stdout.as_str()),
        (Some(1), ""),
        "{refused:?}"
    );
    assert_eq!(
        refused.stderr,
        "Forbidden (403): the `operator` role is required and the bearer token grants `viewer`\n",
        "{refused:?}"
    );
    assert_eq!(text(&untouched, "/state"), "RUNNING", "{untouched}");
    assert!(
        untouched.get("cancel").is_none_or(Value::is_null),
        "{untouched}"
    );
    assert_eq!(cancelled["callId"], json!(call_id), "{cancelled}");
    assert_eq!(cancelled["made"], json!(true), "{cancelled}");
    assert_eq!(failed(completion)?.code(), OutcomeCode::Cancelled);
    assert_the_cancel_and_the_refusal_are_audited(&audit, &call_id);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_audit_record_older_than_audit_retention_is_gone_from_the_backend_and_a_younger_one_stays()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                ..ConfigOptions::default()
            },
            sections: vec!["audit:\n  retention: 1h\n".to_owned()],
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(2)
    })
    .await?;
    let admin = cluster
        .issuer
        .token_valid_for(ADMIN_SUBJECT, Duration::from_hours(24))?;
    let before = until("what the start and the setup audited", GRACE, || async {
        let actions = cluster.redis.audit_actions().await.ok()?;
        (actions.len() == 4).then_some(actions)
    })
    .await?;
    cluster.advance_clock(Duration::from_mins(40)).await?;
    let refused = cluster
        .push_with(0, None, BILLING_PACKAGE, DESCRIPTOR_SET, false)
        .await?;
    let younger = until("the refusal audited", GRACE, || async {
        let actions = cluster.redis.audit_actions().await.ok()?;
        (actions.len() == before.len() + 1).then_some(actions)
    })
    .await?;
    cluster.advance_clock(Duration::from_mins(30)).await?;

    cluster.until_sweeps_passed(SweepKind::Audit).await?;
    let kept = cluster.redis.audit_actions().await?;
    let listed = cluster
        .admin_request(0, Method::GET, "/audit", &admin, None)
        .await?;

    assert_eq!(refused.status, 401, "{:?}", refused.body);
    assert_eq!(
        before
            .iter()
            .filter(|action| *action == "node.started")
            .count(),
        2,
        "{before:?}"
    );
    assert_eq!(younger.last().map(String::as_str), Some("control.denied"));
    assert_eq!(kept, vec!["control.denied".to_owned()]);
    let shown: Vec<String> = listed.body["items"]
        .as_array()
        .map_or_default(Vec::as_slice)
        .iter()
        .map(|item| text(item, "/action"))
        .collect();
    assert_eq!(
        shown,
        vec!["control.denied".to_owned()],
        "{:?}",
        listed.body
    );
    Ok(())
}

const CREATE: &str = "acme.orders.v1.Orders/Create";

#[tokio::test(flavor = "multi_thread")]
async fn the_admin_api_shows_for_each_effective_policy_value_of_an_op_the_layer_it_came_from()
-> Test {
    let cluster = Cluster::start(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                op_timeout: Some(Duration::from_secs(90)),
                attempt_timeout: Some(Duration::from_secs(20)),
                progress_interval: Some(Duration::from_secs(6)),
                ..ConfigOptions::default()
            },
            sections: vec![
                format!(
                    "groups:\n  overrides:\n    - ops: [\"{CREATE}\"]\n      group: billing\n      group_max_in_flight: 4\n"
                ),
            ],
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let layered = Contract::of(example_contract::DESCRIPTOR_SET)?
        .with_service_defaults("Orders", |defaults| {
            defaults.progress_interval = Some("8s".to_owned());
            defaults.max_request_bytes = Some(4096);
        })?
        .with_op_options("Orders", "Create", |op| {
            op.timeout = Some("60s".to_owned());
        })?;
    let pushed = cluster
        .push_everywhere(0, example_contract::PACKAGE, &layered.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    let operator = cluster.admin_token()?;
    let control = cluster.node(1).control_url();

    let through_ctl = json_of(&ctl(&cluster, &operator, &control, &["ops", "get", CREATE]).await?)?;
    let through_the_api = cluster
        .admin_get(0, "/ops/acme.orders.v1.Orders%2FCreate")
        .await?;

    assert_eq!(through_the_api.status, 200, "{:?}", through_the_api.body);
    assert_eq!(through_ctl, through_the_api.body);
    let fields = through_ctl["policy"]["fields"]
        .as_object()
        .ok_or("the op shows no policy")?;
    let shown = |field: &str| {
        (
            text(&fields[field], "/source"),
            fields[field]["value"].clone(),
        )
    };
    assert_eq!(
        shown("attempt_timeout"),
        ("cluster".to_owned(), json!("20s")),
        "set by the cluster defaults alone"
    );
    assert_eq!(
        shown("progress_interval"),
        ("service".to_owned(), json!("8s")),
        "the service's default beats the cluster's 6s"
    );
    assert_eq!(
        shown("max_request_bytes"),
        ("service".to_owned(), json!(4096)),
        "set by the service defaults alone"
    );
    assert_eq!(
        shown("timeout"),
        ("op".to_owned(), json!("1m")),
        "the op's own timeout beats the cluster's 90s"
    );
    assert_eq!(
        shown("dispatch"),
        ("builtin".to_owned(), json!("UNICAST")),
        "nothing above the built-in sets it"
    );
    assert_eq!(
        through_ctl["policy"]["groupMaxInFlight"],
        json!({"billing": {"value": 4, "source": "group_override"}})
    );
    let mut sourced: Vec<(String, String)> = fields
        .iter()
        .filter(|(_path, field)| field["source"] != json!("builtin"))
        .map(|(path, field)| (path.clone(), text(field, "/source")))
        .collect();
    sourced.sort();
    let expected = [
        ("attempt_timeout", "cluster"),
        ("authz.call", "cluster"),
        ("authz.serve", "cluster"),
        ("delivery", "op"),
        ("errors", "op"),
        ("idempotency.source", "op"),
        ("max_request_bytes", "service"),
        ("progress_interval", "service"),
        ("retry.retry_on", "op"),
        ("timeout", "op"),
    ]
    .map(|(path, source)| (path.to_owned(), source.to_owned()));
    assert_eq!(sourced, expected);
    Ok(())
}
