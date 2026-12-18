//! The acceptance of the audit log, the Admin API and `ostrel ctl`: an operator cancels a running call and a
//! viewer is refused, each audited; the effective policy of an op names the layer of every value; an audit
//! record past `audit.retention` is gone from the Backend. And of tracing: one call through three nodes exports
//! one trace over OTLP, and a call whose trace is not sampled exports nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use opentelemetry::trace::{FutureExt as _, TraceContextExt as _};
use ostrel_backend::types::{ExpiryKind, SweepKind};
use ostrel_contract_fixtures::example_contract;
use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_e2e::cluster::{CliRun, Cluster, ClusterError, ClusterOptions};
use ostrel_e2e::config_options::{
    ADMIN_SUBJECT, ConfigOptions, ControlPrincipal, ControlRole, TOKENS_OUT_OF_REACH_OF_THE_CLOCK,
};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::OutcomeCode;
use ostrel_testkit::collector::Collector;
use reqwest::Method;
use serde_json::{Value, json};

use crate::otlp_trace::{
    CLIENT, CONSUMER, Exported, INTERNAL, PRODUCER, Responding, SERVER, SdkTracing, hex,
    unsampled_caller_in, until_exported,
};
use crate::support::{
    BILLING_PACKAGE, LONG_CALL, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, cluster_with,
    create_call, failed, invoice_of, issue_call, on_a_manual_clock, options, outcome_of,
    retry_policy, retrying, triple, until_backing_off, until_the_retry_timers_sleep,
    with_contracts,
};
use crate::user_support::{user_auth_lines, user_token};
use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;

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

const CALLER_TRACE: &str = "5b8efff798038103d269b633813fc60c";
const UPSTREAM_SPAN: &str = "00f067aa0ba902b7";
const PAYLOAD_MARKER: &str = "payload-marker-5b1e8c0a93d2447f";
const CREATE_SPAN: &str = "acme.orders.v1.Orders/Create";

/// The attributes a span may carry: those of the span table, and the user's attributes the config lists.
const ALLOWED_ATTRIBUTES: [&str; 12] = [
    "rpc.system",
    "rpc.service",
    "rpc.method",
    "ostrel.op",
    "ostrel.call_id",
    "ostrel.attempt",
    "ostrel.group",
    "ostrel.exchange_pattern",
    "ostrel.outcome",
    "ostrel.executed",
    "ostrel.client_id",
    "ostrel.tenant",
];

fn attributes(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn attributes_of(span: &Exported) -> BTreeMap<String, String> {
    span.attributes.iter().cloned().collect()
}

fn tracing_section(collector: &Collector) -> String {
    format!(
        "observability:\n  trace_user_attributes: [subject]\n  otlp:\n    endpoint: {}\n    protocol: grpc\n    sample_ratio: 1.0\n",
        collector.endpoint()
    )
}

async fn traced_cluster(
    nodes: usize,
    collector: &Collector,
    idp: &Issuer,
) -> Result<Cluster, Box<dyn std::error::Error>> {
    let mut traced = retrying(nodes, retry_policy());
    traced.extra.sections.push(tracing_section(collector));
    traced
        .extra
        .auth_lines
        .extend(user_auth_lines(idp, &["subject"]));
    cluster_with(traced).await
}

fn only<'a>(
    spans: &'a [Exported],
    name: &str,
    kind: i32,
) -> Result<&'a Exported, Box<dyn std::error::Error>> {
    let named: Vec<&Exported> = spans
        .iter()
        .filter(|span| span.name == name && span.kind == kind)
        .collect();
    match named.as_slice() {
        [one] => Ok(one),
        other => Err(format!("{} spans of {name} (kind {kind}): {spans:#?}", other.len()).into()),
    }
}

/// The spans of the retried call, each found by what it is and not by where it arrived.
struct Trace<'a> {
    app: &'a Exported,
    sdk_call: &'a Exported,
    admit: &'a Exported,
    node_call: &'a Exported,
    first: &'a Exported,
    second: &'a Exported,
    first_handle: &'a Exported,
    second_handle: &'a Exported,
}

impl<'a> Trace<'a> {
    fn identify(spans: &'a [Exported]) -> Result<Self, Box<dyn std::error::Error>> {
        let name = format!("ostrel.call {CREATE_SPAN}");
        let attempt_name = format!("ostrel.attempt {CREATE_SPAN}");
        let handle_name = format!("ostrel.handle {CREATE_SPAN}");
        let app = only(spans, "m6.caller", INTERNAL)?;
        let sdk_call = only(spans, &name, CLIENT)?;
        let admit = only(spans, &format!("ostrel.admit {CREATE_SPAN}"), SERVER)?;
        let node_call = only(spans, &name, INTERNAL)?;
        let attempts: Vec<&Exported> = spans
            .iter()
            .filter(|span| span.name == attempt_name)
            .collect();
        let handles: Vec<&Exported> = spans
            .iter()
            .filter(|span| span.name == handle_name)
            .collect();
        assert_eq!(
            (attempts.len(), handles.len()),
            (2, 2),
            "a retry is a sibling attempt: {spans:#?}"
        );
        let attempt_of = |number: &str| -> Result<&Exported, Box<dyn std::error::Error>> {
            attempts
                .iter()
                .find(|attempt| attempt.attribute("ostrel.attempt") == Some(number))
                .copied()
                .ok_or_else(|| format!("no attempt {number}: {spans:#?}").into())
        };
        let (first, second) = (attempt_of("1")?, attempt_of("2")?);
        let handle_of = |attempt: &Exported| -> Result<&Exported, Box<dyn std::error::Error>> {
            handles
                .iter()
                .find(|handle| handle.parent == attempt.id)
                .copied()
                .ok_or_else(|| format!("no handler span under {}: {spans:#?}", attempt.name).into())
        };
        let (first_handle, second_handle) = (handle_of(first)?, handle_of(second)?);

        Ok(Self {
            app,
            sdk_call,
            admit,
            node_call,
            first,
            second,
            first_handle,
            second_handle,
        })
    }

    fn assert_parents_kinds_and_times(&self, spans: &[Exported]) {
        let Self {
            app,
            sdk_call,
            admit,
            node_call,
            first,
            second,
            first_handle,
            second_handle,
        } = self;
        assert_eq!(hex(&app.parent), UPSTREAM_SPAN, "the caller's own span");
        assert_eq!(
            sdk_call.parent, app.id,
            "the SDK's span is under the caller's"
        );
        assert_eq!(admit.parent, sdk_call.id, "{admit:#?}");
        assert_eq!(node_call.parent, sdk_call.id, "{node_call:#?}");
        for attempt in [first, second] {
            assert_eq!(attempt.kind, PRODUCER, "{attempt:#?}");
            assert_eq!(attempt.parent, node_call.id, "{attempt:#?}");
        }
        for handler in [first_handle, second_handle] {
            assert_eq!(handler.kind, CONSUMER, "{handler:#?}");
        }
        assert_ne!(first_handle.id, second_handle.id);
        let ids: BTreeSet<&Vec<u8>> = spans.iter().map(|span| &span.id).collect();
        assert_eq!(ids.len(), 8, "every span has an id of its own");
        assert!(
            spans.iter().all(|span| span.links == 0),
            "no attach or re-attach was made: {spans:#?}"
        );
        for span in spans {
            assert!(span.start <= span.end, "{span:#?}");
        }
        assert!(
            node_call.start <= first.start
                && first.end <= second.start
                && second.end <= node_call.end,
            "on the clock of the Backend, the attempts follow one another inside the call: {spans:#?}"
        );
        let nodes: BTreeSet<&str> = [admit, first, second]
            .iter()
            .filter_map(|span| span.instance.as_deref())
            .collect();
        assert_eq!(
            nodes.len(),
            3,
            "three nodes made the node's spans: {spans:#?}"
        );
        assert_eq!(
            node_call.instance, second.instance,
            "the call ends on the node that ended the last attempt"
        );
        assert_eq!(sdk_call.instance, None, "the SDK's spans come from no node");
        assert!(
            node_call.events.contains(&"retry_scheduled".to_owned()),
            "{node_call:#?}"
        );
    }

    fn assert_attributes(&self, call_id: ostrel_proto::identifiers::CallId) {
        let Self {
            app,
            sdk_call,
            admit,
            node_call,
            first,
            second,
            first_handle,
            second_handle,
        } = self;
        let id = call_id.to_string();
        let sdk = || {
            attributes(&[
                ("rpc.system", "ostrel"),
                ("ostrel.op", CREATE_SPAN),
                ("ostrel.call_id", &id),
            ])
        };
        let on_the_node = |extra: &[(&str, &str)]| {
            let mut shared = attributes(&[
                ("rpc.system", "ostrel"),
                ("rpc.service", "Orders"),
                ("rpc.method", "Create"),
                ("ostrel.op", CREATE_SPAN),
                ("ostrel.call_id", &id),
                ("ostrel.exchange_pattern", "REQUEST_RESPONSE"),
                ("ostrel.client_id", "e2e-client"),
                ("ostrel.user.subject", "alice"),
            ]);
            shared.extend(attributes(extra));
            shared
        };
        assert_eq!(app.attributes, vec![], "{app:#?}");
        assert_eq!(attributes_of(sdk_call), sdk(), "{sdk_call:#?}");
        assert_eq!(attributes_of(first_handle), sdk(), "{first_handle:#?}");
        assert_eq!(attributes_of(second_handle), sdk(), "{second_handle:#?}");
        assert_eq!(attributes_of(admit), on_the_node(&[]), "{admit:#?}");
        assert_eq!(
            attributes_of(node_call),
            on_the_node(&[("ostrel.outcome", "OK"), ("ostrel.executed", "YES")]),
            "{node_call:#?}"
        );
        assert_eq!(
            attributes_of(first),
            on_the_node(&[
                ("ostrel.attempt", "1"),
                ("ostrel.group", "warehouse"),
                ("ostrel.outcome", "RESPONDER_FAILED"),
                ("ostrel.executed", "UNKNOWN"),
            ]),
            "{first:#?}"
        );
        assert_eq!(
            attributes_of(second),
            on_the_node(&[
                ("ostrel.attempt", "2"),
                ("ostrel.group", "warehouse"),
                ("ostrel.outcome", "OK"),
                ("ostrel.executed", "YES"),
            ]),
            "{second:#?}"
        );
    }
}

fn assert_only_allowed_attributes(spans: &[Exported]) {
    for span in spans {
        for (key, _value) in &span.attributes {
            assert!(
                ALLOWED_ATTRIBUTES.contains(&key.as_str()) || key == "ostrel.user.subject",
                "{key}: {span:#?}"
            );
        }
    }
}

fn assert_nothing_secret(spans: &[Exported], user: &str) {
    let mut secrets = vec![PAYLOAD_MARKER.to_owned(), user.to_owned()];
    secrets.extend(user.split('.').map(str::to_owned));
    secrets.push(ostrel_e2e::node_config::CLIENT_SECRET.to_owned());
    for span in spans {
        for secret in &secrets {
            let found = span
                .bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes());
            assert!(!found, "{secret} is in {span:#?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_call_through_3_nodes_exports_a_single_trace_over_otlp_with_the_callers_trace_id_the_nodes_spans_and_the_responders_span_as_their_child()
-> Test {
    let collector = Collector::grpc().await?;
    let tracing = SdkTracing::exporting_to(&collector)?;
    let idp = Issuer::start().await?;
    let cluster = traced_cluster(3, &collector, &idp).await?;
    let caller = cluster.client(0).await?;
    let user = user_token(&idp, "alice")?;
    let first_responder = Responding::start(&cluster.client(1).await?, "warehouse").await?;
    let order = Behaviour::PanicOnFirstAttempt("m6-panic".to_owned()).order_id(PAYLOAD_MARKER);
    let context = tracing.caller_in(CALLER_TRACE, UPSTREAM_SPAN)?;

    let handle = accepted(
        &caller,
        create_call(&order, LONGEST_CALL)?.on_behalf_of(user.parse()?),
    )
    .with_context(context.clone())
    .await?;
    let call_id = handle.call_id();
    until_backing_off(&cluster, call_id).await?;
    first_responder.stop().await?;
    let second_responder = Responding::start(&cluster.client(2).await?, "warehouse").await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    context.span().end();
    let spans = until_exported("the eight spans of the call", &collector, |spans| {
        spans.len() >= 8
    })
    .await?;
    drop(second_responder);

    assert!(
        matches!(completion, ostrel_sdk::Completion::Response(_)),
        "{completion:?}"
    );
    assert_eq!(spans.len(), 8, "{spans:#?}");
    let traces: BTreeSet<String> = spans.iter().map(|span| hex(&span.trace)).collect();
    assert_eq!(traces, BTreeSet::from([CALLER_TRACE.to_owned()]));
    let trace = Trace::identify(&spans)?;
    trace.assert_parents_kinds_and_times(&spans);
    trace.assert_attributes(call_id);
    assert_only_allowed_attributes(&spans);
    assert_nothing_secret(&spans, &user);
    Ok(())
}

const UNSAMPLED_TRACE: &str = "0af7651916cd43dd8448eb211c80319c";

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_trace_is_not_sampled_exports_nothing_from_any_node_or_sdk_and_the_call_after_it_that_is_sampled_exports_all_its_spans()
-> Test {
    let collector = Collector::grpc().await?;
    let tracing = SdkTracing::exporting_to(&collector)?;
    let idp = Issuer::start().await?;
    let cluster = traced_cluster(2, &collector, &idp).await?;
    let caller = cluster.client(0).await?;
    let _responder = Responding::start(&cluster.client(1).await?, "warehouse").await?;
    let unsampled_order = Behaviour::Answer.order_id("unsampled");
    let order = Behaviour::Answer.order_id("sampled");

    let unsampled = unsampled_caller_in(UNSAMPLED_TRACE, UPSTREAM_SPAN)?;
    let silent = accepted(&caller, create_call(&unsampled_order, LONGEST_CALL)?)
        .with_context(unsampled.clone())
        .await?;
    let silent = bounded("the unsampled call ending", GRACE, silent.result()).await?;
    let sampled = tracing.caller_in(CALLER_TRACE, UPSTREAM_SPAN)?;
    let loud = accepted(&caller, create_call(&order, LONGEST_CALL)?)
        .with_context(sampled.clone())
        .await?;
    let loud = bounded("the sampled call ending", GRACE, loud.result()).await?;
    sampled.span().end();
    let spans = until_exported("the six spans of the sampled call", &collector, |spans| {
        spans.len() >= 6
    })
    .await?;

    assert!(
        matches!(silent, ostrel_sdk::Completion::Response(_)),
        "the unsampled call was served all the same: {silent:?}"
    );
    assert!(
        matches!(loud, ostrel_sdk::Completion::Response(_)),
        "{loud:?}"
    );
    let traces: BTreeSet<String> = spans.iter().map(|span| hex(&span.trace)).collect();
    assert_eq!(
        traces,
        BTreeSet::from([CALLER_TRACE.to_owned()]),
        "nothing of the unsampled trace {UNSAMPLED_TRACE}: {spans:#?}"
    );
    let mut named: Vec<(String, i32)> = spans
        .iter()
        .map(|span| (span.name.clone(), span.kind))
        .collect();
    named.sort();
    let mut wanted = vec![
        ("m6.caller".to_owned(), INTERNAL),
        (format!("ostrel.admit {CREATE_SPAN}"), SERVER),
        (format!("ostrel.attempt {CREATE_SPAN}"), PRODUCER),
        (format!("ostrel.call {CREATE_SPAN}"), CLIENT),
        (format!("ostrel.call {CREATE_SPAN}"), INTERNAL),
        (format!("ostrel.handle {CREATE_SPAN}"), CONSUMER),
    ];
    wanted.sort();
    assert_eq!(named, wanted, "{spans:#?}");
    Ok(())
}

// ---- the metrics: clause 2

const WAREHOUSE: &str = "warehouse";
const FEEDERS: &str = "feeders";

/// The loop of the sampler on each node sleeps on its wait at a later generation than before a move of the
/// clock by its interval, so that each node has asked for the lease and, if it holds it, read and shown the
/// counts after everything the test did before the move.
pub(crate) async fn until_every_node_sampled_after_moving_by_its_interval(
    cluster: &Cluster,
) -> Result<(), Box<dyn std::error::Error>> {
    let label = ostrel_core::armed_waits::CLUSTER_SAMPLER_LABEL;
    let mut asleep = Vec::new();
    for node in 0..cluster.nodes.len() {
        asleep.push(cluster.until_asleep(node, label).await?);
    }
    cluster.advance_clock(Duration::from_secs(5)).await?;
    for (node, generation) in asleep.into_iter().enumerate() {
        cluster.until_asleep_after(node, label, generation).await?;
    }
    Ok(())
}

pub(crate) async fn scraped(cluster: &Cluster) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut scrapes = Vec::new();
    for node in &cluster.nodes {
        scrapes.push(node.metrics().await?);
    }
    Ok(scrapes)
}

/// A refused credential on each surface a node counts one on.
async fn credentials_refused_on_every_surface(
    cluster: &Cluster,
) -> Result<(), Box<dyn std::error::Error>> {
    let garbage = ostrel_e2e::raw_client::RawClient::with_token(
        &cluster.node(0).data_endpoint(),
        "not-a-token",
    )?;
    let refused = garbage
        .get_call(ostrel_proto::ostrel::gateway::v1::GetCallRequest {
            call_id: ostrel_proto::identifiers::CallId::generate().to_string(),
            ..Default::default()
        })
        .await;
    assert!(refused.is_err(), "{refused:?}");

    let token = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .form(&[("grant_type", "client_credentials")])
        .basic_auth(ostrel_e2e::node_config::CLIENT_ID, Some("wrong-secret"))
        .send()
        .await?;
    assert_eq!(token.status().as_u16(), 401);

    let web = crate::http_support::web_url(cluster)?;
    let over_http = crate::http_support::Request::post(&format!("{web}/v1/ops/{}", Bookings::BOOK))
        .bearer("not-a-token")
        .body(crate::http_support::JSON, b"{}".to_vec())
        .send()
        .await?;
    assert_eq!(over_http.status, 401, "{over_http:?}");

    let control = cluster
        .push_with(
            0,
            Some("not-a-token"),
            BILLING_PACKAGE,
            DESCRIPTOR_SET,
            false,
        )
        .await?;
    assert_eq!(control.status, 401, "{:?}", control.body);
    Ok(())
}

/// A read of a call that fails because Redis cannot be reached: the relay of node 0 closes the connections it
/// has and accepts none that goes anywhere, and goes back to its Redis once the read has failed. The node counts
/// the Backend error of the method it read with. No wait here is the command timeout of the node, which the
/// scenario leaves out of reach of its own waits.
async fn a_backend_error_counted(cluster: &Cluster) -> Result<(), Box<dyn std::error::Error>> {
    let relay = cluster
        .node(0)
        .redis_relay()
        .ok_or("node 0 has no relay of its Redis")?;
    let backends = relay.backends();
    assert!(!backends.is_empty(), "the relay goes to a Redis");
    let raw = cluster.raw_client(0).await?;

    relay.point_at(Vec::new());
    relay.cut_connections();
    let read = bounded(
        "the read of a call failing while Redis cannot be reached",
        GRACE,
        raw.get_call(ostrel_proto::ostrel::gateway::v1::GetCallRequest {
            call_id: ostrel_proto::identifiers::CallId::generate().to_string(),
            ..Default::default()
        }),
    )
    .await;
    relay.point_at(backends);

    let read = read?;
    assert!(read.is_err(), "{read:?}");
    bounded("a node counting the Backend error", GRACE, async {
        loop {
            let text = cluster.node(0).metrics().await?;
            if text.contains("ostrel_backend_errors_total{") {
                return Ok::<(), Box<dyn std::error::Error>>(());
            }
            tokio::time::sleep(ostrel_e2e::wait::POLL_INTERVAL).await;
        }
    })
    .await??;
    Ok(())
}

/// A call to a deprecated op, which no one serves: counted when it is admitted.
async fn a_deprecated_op_called(
    client: &ostrel_sdk::Client,
) -> Result<(), Box<dyn std::error::Error>> {
    use prost::Message as _;
    let request = example_contract::pb::CancelOrderRequest {
        order_id: "deprecated".to_owned(),
    };
    let call = ostrel_sdk::Call::of(
        example_contract::Orders::CANCEL.parse()?,
        request.encode_to_vec(),
    )
    .request_type("acme.orders.v1.CancelOrderRequest".to_owned())
    .timeout(ostrel_sdk::CallTimeout::try_from(LONG_CALL)?);
    bounded("the deprecated call ending", GRACE, client.call(call)).await?;
    Ok(())
}

/// A Broadcast to one group that answers: the call is one in flight and its branch one attempt, counted like any
/// other call. The Responder that answered is handed back: it is killed when its handle is dropped, and a
/// registration of a Responder that is gone only lapses a lease later.
async fn a_broadcast_answered(
    cluster: &Cluster,
    client: &ostrel_sdk::Client,
) -> Result<ostrel_e2e::responder_process::ResponderProcess, Box<dyn std::error::Error>> {
    use futures_core::Stream as _;
    let announcers = cluster.notices_responder(1, "announcers", 2)?;
    announcers.until_ready(GRACE).await?;
    let mut branches = example_contract::NoticesClient::new(client)
        .announce(example_contract::pb::Total { value: 0 })
        .timeout(LONG_CALL)
        .branches()
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    let mut answered = 0;
    while let Some(branch) = bounded(
        "a branch of the Broadcast",
        GRACE,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut branches).poll_next(cx)),
    )
    .await?
    {
        branch
            .result()
            .as_ref()
            .map_err(|failure| format!("{failure:?}"))?;
        answered += 1;
    }
    assert_eq!(answered, 1, "one branch for the one group");
    let collected = bounded("the Broadcast decided", GRACE, branches.collect())
        .await?
        .map_err(|failed| format!("{failed}"))?;
    assert_eq!(collected.branches().len(), 1);
    Ok(announcers)
}

/// A stream of each direction: items down from a request stream, items up to a client stream.
async fn streams_both_ways(client: &ostrel_sdk::Client) -> Result<(), Box<dyn std::error::Error>> {
    use ostrel_sdk::Stream as _;
    let feed = example_contract::FeedClient::new(client);
    let mut events = feed
        .watch(example_contract::pb::CancelOrderRequest {
            order_id: "2".to_owned(),
        })
        .await?;
    let mut seen = 0;
    while let Some(item) = bounded(
        "the next item",
        GRACE,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut events).poll_next(cx)),
    )
    .await?
    {
        item?;
        seen += 1;
    }
    assert_eq!(seen, 2);
    let (mut tx, response) = feed.sync().open().await?;
    for number in 0..2 {
        tx.send(example_contract::pb::OrderEvent {
            order_id: "order".to_owned(),
            status: number.to_string(),
        })
        .await?;
    }
    tx.close()?;
    assert_eq!(bounded("the response", GRACE, response).await??.events, 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_metric_of_the_specification_but_the_key_providers_is_exposed_with_its_type_and_exactly_its_labels_by_a_cluster_of_three_nodes_after_a_workload_that_touches_all()
-> Test {
    use crate::exact_counters::run_the_known_workload;
    use crate::quotas::{MOVE, SLOW_RATE, quotas_section, rate_quota};

    let mut options = retrying(3, retry_policy());
    options.extra.sections = vec![quotas_section(&rate_quota(
        "move-rate",
        MOVE,
        SLOW_RATE,
        2,
        "exact",
    ))];
    options.extra.redis_relay = true;
    let cluster =
        crate::http_support::cluster_of_forms_on(&crate::http_support::Web::of_clients(), options)
            .await?;
    let mut responder = cluster.responder(0, WAREHOUSE, 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    responder.until_ready(GRACE).await?;
    run_the_known_workload(&cluster, &mut responder, &first, &second).await?;
    let feeder = cluster.feed_responder_on_the_manual_clock(2, FEEDERS, 1)?;
    feeder.until_ready(GRACE).await?;
    streams_both_ways(&second).await?;
    a_deprecated_op_called(&first).await?;
    let _announcers = a_broadcast_answered(&cluster, &first).await?;
    credentials_refused_on_every_surface(&cluster).await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    cluster.until_sweeps_passed(SweepKind::Nodes).await?;

    // One stream is held by the feeders' only credit and one waits behind it, so that the queue and the calls in
    // flight of the cluster are not empty when the nodes sample. Only the feeder serves the ops of the feed, so
    // no registration a killed responder left behind can take either call.
    let feed = example_contract::FeedClient::new(&first);
    let _holding = feed
        .watch(example_contract::pb::CancelOrderRequest {
            order_id: "forever".to_owned(),
        })
        .await?;
    feeder
        .event("the held stream starting", "started forever", GRACE)
        .await?;
    let _queued = feed
        .watch(example_contract::pb::CancelOrderRequest {
            order_id: "forever".to_owned(),
        })
        .await?;
    a_backend_error_counted(&cluster).await?;
    // The queued stream is dispatched after its caller was told it is accepted, so the first sample after the
    // change may not see it: the clock is moved by the sampler's interval until a sample does.
    let scrapes = bounded("the queue depth sampled", GRACE * 3, async {
        loop {
            until_every_node_sampled_after_moving_by_its_interval(&cluster).await?;
            let scrapes = scraped(&cluster).await?;
            let wrongs = crate::spec_metrics::what_the_scrapes_get_wrong(&scrapes);
            let missing = wrongs
                .iter()
                .any(|wrong| wrong.starts_with("ostrel_queue_depth"));
            if !missing {
                return Ok::<_, Box<dyn std::error::Error>>(scrapes);
            }
        }
    })
    .await??;
    let mut scrapes = scrapes;
    scrapes.push(cluster.node(0).metrics().await?);
    assert_eq!(
        crate::spec_metrics::what_the_scrapes_get_wrong(&scrapes),
        Vec::<String>::new()
    );
    Ok(())
}

// ---- the gauges of a known workload

/// The four sampled gauges, which carry no `node` label.
const SAMPLED: [&str; 4] = [
    "ostrel_calls_in_flight",
    "ostrel_queue_depth",
    "ostrel_registrations",
    "ostrel_responder_free_credits",
];

/// What the cluster holds, by gauge and series (`op=…,group=…`).
type Counts = BTreeMap<(String, String), f64>;

/// A gauge, the labels of a series of it and its value.
type Wanted<'a> = (&'a str, &'a [(&'a str, &'a str)], f64);

fn counted(wanted: &[Wanted<'_>]) -> Counts {
    wanted
        .iter()
        .map(|(name, labels, value)| {
            let series = labels
                .iter()
                .map(|(label, text)| format!("{label}={text}"))
                .collect::<Vec<_>>()
                .join(",");
            (((*name).to_owned(), series), *value)
        })
        .collect()
}

/// The four gauges summed over the scrapes, so that a node that exposes them while another does counts twice.
fn summed_counts(scrapes: &[String]) -> Counts {
    let mut counts = Counts::new();
    for sample in scrapes
        .iter()
        .flat_map(|text| ostrel_e2e::metrics::parse(text))
    {
        if !SAMPLED.contains(&sample.name.as_str()) {
            continue;
        }
        let series = sample
            .labels
            .iter()
            .map(|(label, text)| format!("{label}={text}"))
            .collect::<Vec<_>>()
            .join(",");
        *counts.entry((sample.name, series)).or_insert(0.0) += sample.value;
    }
    counts
}

/// The indexes (within `scrapes`) of the scrapes that carry any of the four gauges.
fn exposing(scrapes: &[String]) -> Vec<usize> {
    scrapes
        .iter()
        .enumerate()
        .filter(|(_, text)| {
            ostrel_e2e::metrics::parse(text)
                .iter()
                .any(|sample| SAMPLED.contains(&sample.name.as_str()))
        })
        .map(|(index, _)| index)
        .collect()
}

/// As the sampler wait of the completeness scenario, for the nodes `live` only.
async fn until_sampled_after_moving_by_the_interval(
    cluster: &Cluster,
    live: &[usize],
) -> Result<(), Box<dyn std::error::Error>> {
    let label = ostrel_core::armed_waits::CLUSTER_SAMPLER_LABEL;
    let mut asleep = Vec::new();
    for node in live {
        asleep.push(cluster.until_asleep(*node, label).await?);
    }
    cluster.advance_clock(Duration::from_secs(5)).await?;
    for (node, generation) in live.iter().zip(asleep) {
        cluster.until_asleep_after(*node, label, generation).await?;
    }
    Ok(())
}

async fn scraped_of(
    cluster: &Cluster,
    live: &[usize],
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut scrapes = Vec::new();
    for node in live {
        scrapes.push(cluster.node(*node).metrics().await?);
    }
    Ok(scrapes)
}

/// How many moves of the clock by the interval the nodes get to agree with a change: the dispatch that follows
/// an admission is the only thing a sample can still be ahead of, and it is done within the first.
const MOVES_TO_AGREE: usize = 6;

/// Moves the clock by the interval, at most `MOVES_TO_AGREE` times, each time after the nodes `live` slept on the sampler, until
/// the four gauges, summed over the nodes `live`, equal `wanted`. The move comes after the change the test made
/// and the nodes sampled after the move, so a count that matches is a sample of the change; the counts that
/// follow a dispatch the nodes make on their own are what the repeated moves wait for. The scrapes at the
/// match are answered.
async fn until_the_gauges_equal(
    cluster: &Cluster,
    live: &[usize],
    wanted: &Counts,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut last = Counts::new();
    for _ in 0..MOVES_TO_AGREE {
        until_sampled_after_moving_by_the_interval(cluster, live).await?;
        let scrapes = scraped_of(cluster, live).await?;
        last = summed_counts(&scrapes);
        if &last == wanted {
            assert_eq!(
                exposing(&scrapes).len(),
                1,
                "exactly one node exposes the gauges"
            );
            return Ok(scrapes);
        }
    }
    Err(
        format!("after {MOVES_TO_AGREE} moves the gauges read {last:?}, not the known {wanted:?}")
            .into(),
    )
}

fn sessions_of(text: &str) -> f64 {
    ostrel_e2e::metrics::sum(&ostrel_e2e::metrics::parse(text), "ostrel_sessions", &[])
}

/// `GET /nodes` lists every node `alive` with the Sessions the test holds on it and the connections it counts
/// itself. The node publishes its counts with each renewal of its lease, which follows a move of the clock, so
/// the list is read until it agrees with a scrape taken right after it.
async fn until_every_node_is_alive_in_the_node_list_with_its_counts(
    cluster: &Cluster,
    sessions: &BTreeMap<usize, f64>,
) -> Result<(), Box<dyn std::error::Error>> {
    let live: Vec<usize> = sessions.keys().copied().collect();
    until(
        "the node list showing every node alive with its counts",
        GRACE,
        || async {
            let listed = cluster.admin_get(*live.first()?, "/nodes").await.ok()?;
            let items = listed.body.get("items")?.as_array()?.clone();
            let scrapes = scraped_of(cluster, &live).await.ok()?;
            for (text, wanted) in scrapes.iter().zip(sessions.values()) {
                let id = ostrel_e2e::node_records::node_id_of(text)?;
                let item = items.iter().find(|item| item["nodeId"] == id.as_str())?;
                let connections = ostrel_e2e::metrics::sum(
                    &ostrel_e2e::metrics::parse(text),
                    "ostrel_connections",
                    &[],
                );
                let counted = same(item["sessions"].as_f64()?, *wanted)
                    && same(item["connections"].as_f64()?, connections);
                if item["health"] != "alive" || !counted {
                    return None;
                }
            }
            Some(())
        },
    )
    .await?;
    Ok(())
}

fn same(left: f64, right: f64) -> bool {
    (left - right).abs() < f64::EPSILON
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: its steps share the cluster, the Sessions and the held calls"
)]
async fn the_four_cluster_gauges_of_a_known_workload_summed_over_three_nodes_equal_its_counts_through_a_change_a_drain_and_a_crash_of_the_holder_and_each_node_counts_its_sessions()
-> Test {
    use crate::session::{
        Answer, billing_registration, frame, grant_credits, heartbeat_acked, next_frame, open,
        order_result_frame, orders_registration, register, result_frame,
    };
    use ostrel_proto::ostrel::gateway::v1::{
        Deregister, session_client_frame, session_server_frame,
    };

    let mut cluster = cluster_with(on_a_manual_clock(3)).await?;
    let callers = [
        cluster.client(0).await?,
        cluster.client(1).await?,
        cluster.client(2).await?,
    ];
    let all = [0, 1, 2];

    // A Session that serves an op nothing else serves, so that the gauges exist and the holder shows itself.
    let probe_raw = cluster.raw_client(0).await?;
    let mut probe = open(&probe_raw).await?;
    let mut tracking = orders_registration("probe", "probe");
    tracking.ops = vec![example_contract::Orders::TRACK.to_owned()];
    let Answer::Registered(probe_registered) = register(&mut probe, tracking).await? else {
        return Err("the probe's registration was refused".into());
    };
    until_sampled_after_moving_by_the_interval(&cluster, &all).await?;
    let holders = exposing(&scraped_of(&cluster, &all).await?);
    assert_eq!(holders.len(), 1, "exactly one node holds the sampler lease");
    let [holder] = holders.as_slice() else {
        return Err("no single holder".into());
    };
    let holder = *holder;

    // The Sessions of the workload sit on the nodes that are not the holder, which is drained later.
    let others: Vec<usize> = all.iter().copied().filter(|node| *node != holder).collect();
    let [x, y] = others.as_slice() else {
        return Err("the holder is one of three nodes".into());
    };
    let (x, y) = (*x, *y);
    let raw_x = cluster.raw_client(x).await?;
    let raw_y = cluster.raw_client(y).await?;
    let mut creating = open(&raw_x).await?;
    let mut with_room = orders_registration("creating", "g1");
    with_room.capacity = 4;
    let Answer::Registered(creating_registered) = register(&mut creating, with_room).await? else {
        return Err("the registration of g1 was refused".into());
    };
    grant_credits(&mut creating, &creating_registered.reg_id, 2).await?;
    let mut issuing = open(&raw_y).await?;
    let mut with_credits = billing_registration("issuing", "g2");
    with_credits.capacity = 4;
    let Answer::Registered(issuing_registered) = register(&mut issuing, with_credits).await? else {
        return Err("the registration of g2 was refused".into());
    };
    grant_credits(&mut issuing, &issuing_registered.reg_id, 3).await?;

    // Four calls of `Create`: the two the Session has credits for are claimed and held, two wait. One `Issue`
    // is claimed and held. A registration has its capacity until a claim uses it: g1 has four less two, g2 four
    // less one.
    let mut calls = Vec::new();
    for (number, caller) in callers.iter().cycle().take(4).enumerate() {
        calls.push(
            accepted(
                caller,
                create_call(&format!("known-{number}"), LONGEST_CALL)?,
            )
            .await?,
        );
    }
    let last_caller = callers.last().ok_or("no caller")?;
    calls.push(accepted(last_caller, issue_call("known-invoice", LONGEST_CALL)?).await?);
    let mut held = Vec::new();
    for _ in 0..2 {
        let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut creating).await?
        else {
            return Err("the Session was handed no invocation".into());
        };
        held.push(invocation.r#ref.ok_or("an invocation without an attempt")?);
    }
    let session_server_frame::Frame::Invocation(invoiced) = next_frame(&mut issuing).await? else {
        return Err("the Session was handed no invocation".into());
    };
    let invoicing = invoiced.r#ref.ok_or("an invocation without an attempt")?;

    let create = "acme.orders.v1.Orders/Create";
    let issue = "acme.billing.v1.Invoices/Issue";
    let track = "acme.orders.v1.Orders/Track";
    let known = counted(&[
        ("ostrel_calls_in_flight", &[("op", create)], 4.0),
        ("ostrel_calls_in_flight", &[("op", issue)], 1.0),
        (
            "ostrel_queue_depth",
            &[("group", "g1"), ("op", create)],
            2.0,
        ),
        (
            "ostrel_registrations",
            &[("group", "g1"), ("op", create)],
            1.0,
        ),
        (
            "ostrel_registrations",
            &[("group", "g2"), ("op", issue)],
            1.0,
        ),
        (
            "ostrel_registrations",
            &[("group", "probe"), ("op", track)],
            1.0,
        ),
        (
            "ostrel_responder_free_credits",
            &[("group", "g1"), ("op", create)],
            2.0,
        ),
        (
            "ostrel_responder_free_credits",
            &[("group", "g2"), ("op", issue)],
            3.0,
        ),
        (
            "ostrel_responder_free_credits",
            &[("group", "probe"), ("op", track)],
            1.0,
        ),
    ]);
    let scrapes = until_the_gauges_equal(&cluster, &all, &known).await?;
    let mut sessions: BTreeMap<usize, f64> = all.iter().map(|node| (*node, 0.0)).collect();
    for node in [0, x, y] {
        *sessions.entry(node).or_default() += 1.0;
    }
    for (text, wanted) in scrapes.iter().zip(sessions.values()) {
        assert!(same(sessions_of(text), *wanted), "the Sessions of a node");
        let internal = ostrel_e2e::metrics::sum(
            &ostrel_e2e::metrics::parse(text),
            "ostrel_connections",
            &[("listener", "internal")],
        );
        assert!(
            same(internal, wanted + 1.0),
            "the connections of a node: one caller and one per Session"
        );
    }
    until_every_node_is_alive_in_the_node_list_with_its_counts(&cluster, &sessions).await?;

    // Complete the held calls, end a Session, deregister the other and end the probe.
    for attempt in &held {
        creating.send(order_result_frame(attempt, "done")).await?;
    }
    issuing.send(result_frame(&invoicing, "INV")).await?;
    issuing
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id: issuing_registered.reg_id,
        })))
        .await?;
    probe
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id: probe_registered.reg_id,
        })))
        .await?;
    // A heartbeat is answered after the frames sent before it were handled.
    for session in [&mut creating, &mut issuing, &mut probe] {
        heartbeat_acked(session).await?;
    }
    drop(issuing);
    drop(raw_y);
    drop(probe);
    drop(probe_raw);
    let sessions: BTreeMap<usize, f64> = all
        .iter()
        .map(|node| (*node, if *node == x { 1.0 } else { 0.0 }))
        .collect();
    until("the ended Sessions no longer counted", GRACE, || async {
        let scrapes = scraped_of(&cluster, &all).await.ok()?;
        scrapes
            .iter()
            .zip(sessions.values())
            .all(|(text, wanted)| same(sessions_of(text), *wanted))
            .then_some(())
    })
    .await?;
    let changed = counted(&[
        ("ostrel_calls_in_flight", &[("op", create)], 2.0),
        (
            "ostrel_queue_depth",
            &[("group", "g1"), ("op", create)],
            2.0,
        ),
        (
            "ostrel_registrations",
            &[("group", "g1"), ("op", create)],
            1.0,
        ),
        (
            "ostrel_responder_free_credits",
            &[("group", "g1"), ("op", create)],
            0.0,
        ),
    ]);
    until_the_gauges_equal(&cluster, &all, &changed).await?;
    until_every_node_is_alive_in_the_node_list_with_its_counts(&cluster, &sessions).await?;

    // The holder is drained: it holds no Session, so the counts stay and another node exposes them.
    let draining = cluster
        .nodes
        .get_mut(holder)
        .ok_or("the holder is a node")?;
    draining.terminate()?;
    let drain_timeout = cluster.timing().drain_timeout;
    cluster
        .nodes
        .get_mut(holder)
        .ok_or("the holder is a node")?
        .exited_within(drain_timeout + GRACE)
        .await?;
    let after_the_drain = until_the_gauges_equal(&cluster, &others, &changed).await?;
    let exposed = exposing(&after_the_drain);
    let [exposed] = exposed.as_slice() else {
        return Err("one node exposes the gauges".into());
    };
    let (second, survivor) = match others.as_slice() {
        [first, other] if exposed == &0 => (*first, *other),
        [first, other] => (*other, *first),
        _ => return Err("two nodes remain".into()),
    };

    // The new holder crashes: another node shows nothing while its lease lasts and takes it over after.
    cluster
        .nodes
        .get_mut(second)
        .ok_or("the holder is a node")?
        .kill()
        .await?;
    until_sampled_after_moving_by_the_interval(&cluster, &[survivor]).await?;
    let during_the_lease = scraped_of(&cluster, &[survivor]).await?;
    assert_eq!(exposing(&during_the_lease), Vec::<usize>::new());
    until_the_gauges_equal(&cluster, &[survivor], &changed).await?;
    drop(calls);
    Ok(())
}

// ---- clause 7: a Redis primary lost and a replica promoted

/// Two nodes that each reach Redis through a relay over one command connection, with a replica of their Redis in
/// sync with it. One connection is what makes the moment a node has left the dead primary a single event.
pub(crate) async fn cluster_with_a_replica()
-> Result<(Cluster, ostrel_e2e::redis::Redis), Box<dyn std::error::Error>> {
    cluster_with_a_replica_timing_out_after(None).await
}

/// As [`cluster_with_a_replica`], the nodes giving up on a Redis command after `command_timeout`.
async fn cluster_with_a_replica_timing_out_after(
    command_timeout: Option<Duration>,
) -> Result<(Cluster, ostrel_e2e::redis::Redis), Box<dyn std::error::Error>> {
    cluster_with_a_replica_from(options(2), command_timeout).await
}

/// As [`cluster_with_a_replica`] for two nodes on a manual clock whose tokens outlast every move of it.
pub(crate) async fn cluster_with_a_replica_on_a_manual_clock()
-> Result<(Cluster, ostrel_e2e::redis::Redis), Box<dyn std::error::Error>> {
    cluster_with_a_replica_from(
        crate::support::with_tokens_out_of_reach_of_the_clock(crate::support::on_a_manual_clock(2)),
        None,
    )
    .await
}

async fn cluster_with_a_replica_from(
    mut options: ClusterOptions,
    command_timeout: Option<Duration>,
) -> Result<(Cluster, ostrel_e2e::redis::Redis), Box<dyn std::error::Error>> {
    options.extra.redis_relay = true;
    options.extra.redis_pool_size = Some(1);
    options.extra.redis_command_timeout = command_timeout;
    let cluster = cluster_with(options).await?;
    let replica = cluster.redis.start_replica(GRACE).await?;
    Ok((cluster, replica))
}

/// The primary is killed, the replica made a primary, and the address every node reaches Redis at, which a Service
/// or a proxy that follows the primary moves, leads to it, with the connections to the old one dropped.
pub(crate) async fn fail_over_to(
    cluster: &Cluster,
    replica: &ostrel_e2e::redis::Redis,
) -> Result<(), Box<dyn std::error::Error>> {
    cluster.redis.kill().await?;
    replica.promote(GRACE).await?;
    let address = replica.socket_address().await?;
    for node in &cluster.nodes {
        let relay = node.redis_relay().ok_or("a node without a Redis relay")?;
        relay.point_at(vec![address]);
        relay.cut_connections();
    }
    Ok(())
}

/// The primary stops answering without any connection to it closing, as when its host is lost or the network
/// between it and the nodes partitions; the replica is made a primary, and the address every node reaches Redis at
/// leads to it for the connections made from now on.
async fn lose_the_primary_silently_and_fail_over_to(
    cluster: &Cluster,
    replica: &ostrel_e2e::redis::Redis,
) -> Result<(), Box<dyn std::error::Error>> {
    for node in &cluster.nodes {
        node.redis_relay()
            .ok_or("a node without a Redis relay")?
            .swallow_open_connections();
    }
    replica.promote(GRACE).await?;
    let address = replica.socket_address().await?;
    for node in &cluster.nodes {
        node.redis_relay()
            .ok_or("a node without a Redis relay")?
            .point_at(vec![address]);
    }
    Ok(())
}

/// `GetCall` of `call_id` through `node`.
pub(crate) async fn read_call(
    cluster: &Cluster,
    node: usize,
    call_id: ostrel_proto::identifiers::CallId,
) -> Result<
    Result<ostrel_proto::ostrel::gateway::v1::CallStatus, tonic::Status>,
    Box<dyn std::error::Error>,
> {
    let read = cluster
        .raw_client(node)
        .await?
        .get_call(ostrel_proto::ostrel::gateway::v1::GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await;
    match read {
        Ok(status) => Ok(Ok(status)),
        Err(ostrel_e2e::raw_client::RawError::Status(status)) => Ok(Err(status)),
        Err(other) => Err(format!("the read of the call failed as {other:?}").into()),
    }
}

/// Answers once each node reads from the promoted replica: a node's one connection to the lost primary fails the
/// first command that uses it, and every command after that goes to the replica. A node that is asked about a
/// call before that answers `INTERNAL`, which says nothing of the call; at most one such answer is passed over per
/// node, since the nodes have one command connection each, and a node that needs more has not left the primary.
pub(crate) async fn until_every_node_reads_the_replica(
    cluster: &Cluster,
    call_id: ostrel_proto::identifiers::CallId,
    within: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    for node in 0..cluster.nodes.len() {
        let internal = std::sync::atomic::AtomicUsize::new(0);
        until(
            "a node reading from the promoted replica",
            within,
            || async {
                let read = read_call(cluster, node, call_id).await.ok()?;
                let answered = read
                    .as_ref()
                    .map_or_else(|status| status.code() != tonic::Code::Internal, |_| true);
                if !answered {
                    internal.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                answered.then_some(())
            },
        )
        .await?;
        let passed_over = internal.load(std::sync::atomic::Ordering::SeqCst);
        if passed_over > 1 {
            return Err(format!(
                "node {node} answered INTERNAL {passed_over} times before it read the replica, one command connection allows 1"
            )
            .into());
        }
    }
    Ok(())
}

/// How the call `call_id` ends for a caller that attaches to it now.
pub(crate) async fn attached_ending(
    client: &ostrel_sdk::Client,
    call_id: ostrel_proto::identifiers::CallId,
) -> Result<ostrel_sdk::Completion, Box<dyn std::error::Error>> {
    attached_ending_within(client, call_id, GRACE * 3).await
}

/// [`attached_ending`], waiting `within` for a call that goes on.
pub(crate) async fn attached_ending_within(
    client: &ostrel_sdk::Client,
    call_id: ostrel_proto::identifiers::CallId,
    within: Duration,
) -> Result<ostrel_sdk::Completion, Box<dyn std::error::Error>> {
    match client.attach(call_id, None).await {
        Ok(ostrel_sdk::Attachment::Running(handle)) => {
            Ok(bounded("the attached call ending", within, handle.result()).await?)
        }
        Ok(ostrel_sdk::Attachment::Ended(completion)) => Ok(completion),
        Err(failure) => Ok(ostrel_sdk::Completion::Failed(failure)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_writes_the_replica_acknowledged_completes_once_through_the_promoted_replica_and_a_call_after_the_failover_completes_too()
-> Test {
    let (cluster, replica) = cluster_with_a_replica().await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("survives");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;
    assert!(replica.holds_marker().await?);
    assert_eq!(replica.call_record_keys().await?.len(), 1);

    fail_over_to(&cluster, &replica).await?;
    until_every_node_reads_the_replica(&cluster, call_id, GRACE).await?;
    let running = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(running.state(), WireState::Running);
    responder.release("held").await?;

    let invoice = attached_ending(&caller, call_id).await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&order));
    let read = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(
        triple(outcome_of(&read)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;

    let after = Behaviour::Answer.order_id("after-the-failover");
    let handle = accepted(&caller, issue_call(&after, LONG_CALL)?).await?;
    let invoice = bounded(
        "the call after the failover ending",
        GRACE * 3,
        handle.result(),
    )
    .await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&after));
    Ok(())
}

/// Longer than any delay of a loaded machine reaches in a healthy moment, and what a lost primary costs each node once.
const SILENT_PRIMARY_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_writes_the_replica_acknowledged_completes_once_after_the_primary_went_silent_without_closing_a_connection_and_the_replica_was_promoted()
-> Test {
    let (cluster, replica) =
        cluster_with_a_replica_timing_out_after(Some(SILENT_PRIMARY_COMMAND_TIMEOUT)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("survives-silence");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;
    assert_eq!(replica.call_record_keys().await?.len(), 1);

    lose_the_primary_silently_and_fail_over_to(&cluster, &replica).await?;
    until_every_node_reads_the_replica(&cluster, call_id, GRACE * 3).await?;
    let running = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(running.state(), WireState::Running);
    responder.release("held").await?;

    let invoice = attached_ending(&caller, call_id).await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_writes_the_replica_never_got_is_unknown_to_get_call_and_attach_after_the_failover_and_never_answers()
-> Test {
    let (cluster, replica) = cluster_with_a_replica().await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    cluster.redis.until_replicated(GRACE).await?;
    replica.until_cut_off(&cluster.redis, GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("lost");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(cluster.redis.call_record_keys().await?.len(), 1);
    assert_eq!(replica.call_record_keys().await?, Vec::<String>::new());

    fail_over_to(&cluster, &replica).await?;
    until_every_node_reads_the_replica(&cluster, call_id, GRACE).await?;

    for node in 0..cluster.nodes.len() {
        let status = read_call(&cluster, node, call_id)
            .await?
            .expect_err("the lost call is read");
        assert_eq!(
            (status.code(), status.message()),
            (tonic::Code::NotFound, "unknown call")
        );
    }
    let ended = attached_ending(&caller, call_id).await?;
    let ostrel_sdk::Completion::Failed(failure) = ended else {
        return Err(format!("the lost call was answered {ended:?}").into());
    };
    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.reject_reason(),
            failure.detail()
        ),
        (
            OutcomeCode::Rejected,
            ostrel_sdk::Executed::No,
            ostrel_sdk::RejectReason::NotFound,
            "unknown call"
        )
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    responder.release("held").await?;
    Ok(())
}

// ---- clause 7: a Redis primary lost behind three Sentinels

/// Two nodes on one command connection each, in `backend.redis.mode: sentinel`, over a primary and a replica that
/// three Sentinels watch, with the replica in sync.
pub(crate) async fn cluster_behind_sentinels() -> Result<Cluster, Box<dyn std::error::Error>> {
    let mut options = options(2);
    options.extra.redis_pool_size = Some(1);
    with_contracts(Cluster::start_behind_sentinels(options).await?).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_writes_the_replica_acknowledged_completes_once_after_the_sentinels_promote_the_replica_and_the_nodes_find_it_by_themselves()
-> Test {
    let cluster = cluster_behind_sentinels().await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("survives");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;
    assert_eq!(replica.call_record_keys().await?.len(), 1);

    cluster.redis.kill().await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;
    until_every_node_reads_the_replica(&cluster, call_id, GRACE).await?;
    let running = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(running.state(), WireState::Running);
    responder.release("held").await?;

    let invoice = attached_ending(&caller, call_id).await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&order));
    let read = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(
        triple(outcome_of(&read)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;

    let after = Behaviour::Answer.order_id("after-the-failover");
    let handle = accepted(&caller, issue_call(&after, LONG_CALL)?).await?;
    let invoice = bounded(
        "the call after the failover ending",
        GRACE * 3,
        handle.result(),
    )
    .await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&after));
    Ok(())
}

/// How many times the nodes refused a result a Responder reported and asked it to deliver again.
fn results_refused(cluster: &Cluster) -> usize {
    cluster
        .nodes
        .iter()
        .flat_map(|node| node.logs.lines())
        .filter(|line| line.contains("a result a responder reported was not recorded"))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_a_responder_reports_while_the_primary_is_lost_is_delivered_again_and_recorded_once_after_the_sentinels_promote_the_replica()
-> Test {
    a_result_reported_in_an_outage_is_recorded_once(Duration::from_secs(1)).await
}

/// The scenario of a result reported while the primary is lost, for Responders that heartbeat every `heartbeat`.
pub(crate) async fn a_result_reported_in_an_outage_is_recorded_once(heartbeat: Duration) -> Test {
    let mut options = options(2);
    options.extra.redis_pool_size = Some(1);
    options.timing.heartbeat_interval = heartbeat;
    let cluster = with_contracts(Cluster::start_behind_sentinels(options).await?).await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("reported-in-the-outage");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;

    cluster.redis.kill().await?;
    let lost_at = std::time::Instant::now();
    responder.release("held").await?;
    until(
        "a node refusing the result for a Backend it cannot reach",
        GRACE,
        || async { (results_refused(&cluster) > 0).then_some(()) },
    )
    .await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;
    // The Responder asks again after waits that double from 100 ms and never past its heartbeat, so the ask that
    // follows the promotion comes at most twice the time the outage lasted after it: the wait for the result is
    // what the outage measured makes of that, and not a guess of how long an outage lasts.
    let outage = lost_at.elapsed();

    let invoice = attached_ending_within(&caller, call_id, GRACE * 3 + outage * 2).await?;
    assert_eq!(invoice_of(invoice)?, invoice_number(&order));
    let read = read_call(&cluster, 0, call_id).await?;
    let read =
        read.map_err(|status| format!("the call was not read from the replica: {status:?}"))?;
    assert_eq!(
        triple(outcome_of(&read)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

// ---- clause 7: what a party is told while a node is still on connections to a primary Sentinel has replaced

pub(crate) const POOL: u32 = 3;

/// What a party asks a node for while the node still holds connections to the server a failover replaced.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Probe {
    /// A new call, which the node admits before it answers anything.
    Invoke,
    /// The stream of a call the node holds.
    Attach,
    /// The status of a call the node holds.
    GetCall,
}

/// How a refusal of a call is told: nothing for a call that runs or ended well.
fn refusal(answer: Result<ostrel_sdk::Attachment, ostrel_sdk::Failure>) -> Option<String> {
    let (Ok(ostrel_sdk::Attachment::Ended(ostrel_sdk::Completion::Failed(failure))) | Err(failure)) =
        answer
    else {
        return None;
    };
    Some(format!(
        "{:?} {:?} {}",
        failure.code(),
        failure.executed(),
        failure.detail()
    ))
}

/// How a probe of `node` was answered: nothing for an answer that is no refusal, and the answer of a refusal.
pub(crate) async fn probed(
    cluster: &Cluster,
    clients: &[ostrel_sdk::Client],
    node: usize,
    call_id: ostrel_proto::identifiers::CallId,
    probe: Probe,
    number: usize,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let client = clients.get(node).ok_or("a client of the node")?;
    Ok(match probe {
        Probe::Invoke => {
            let order = Behaviour::Answer.order_id(&format!("probe-{node}-{number}"));
            refusal(client.start(issue_call(&order, LONG_CALL)?).await)
        }
        Probe::Attach => refusal(client.attach(call_id, None).await),
        Probe::GetCall => read_call(cluster, node, call_id)
            .await?
            .err()
            .map(|status| format!("{:?} {}", status.code(), status.message())),
    })
}

/// A primary that three Sentinels fail over while it is up, so that each node's connections to it are closed by the
/// failover and not by the loss of the server, and the party's `probe` of each node until `2 * POOL` of them were
/// answered. Every node holds one connection per slot of its pool, a connection that failed is replaced by itself,
/// and every command takes the next slot: so at most `POOL` commands of a node fail, and after the first `POOL` all
/// slots are replaced. Returns how each probe of each node was refused, in order.
pub(crate) async fn probes_after_a_failover(
    probe: Probe,
) -> Result<Vec<Vec<Option<String>>>, Box<dyn std::error::Error>> {
    let mut options = options(2);
    options.extra.redis_pool_size = Some(POOL);
    let cluster = with_contracts(Cluster::start_behind_sentinels(options).await?).await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let clients = [cluster.client(0).await?, cluster.client(1).await?];
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("held-through-the-failover");
    let handle = accepted(&clients[0], issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;

    sentinels.start_failover().await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;
    cluster.redis.until_a_replica(GRACE * 3).await?;

    let mut answers = Vec::new();
    for node in 0..cluster.nodes.len() {
        let mut node_answers = Vec::new();
        for number in 0..2 * POOL as usize {
            node_answers.push(probed(&cluster, &clients, node, call_id, probe, number).await?);
        }
        answers.push(node_answers);
    }
    responder.release("held").await?;
    Ok(answers)
}

async fn a_party_is_refused_at_most_once_per_connection_after_a_failover(probe: Probe) -> Test {
    let answers = probes_after_a_failover(probe).await?;
    for (node, node_answers) in answers.iter().enumerate() {
        let (first, last) = node_answers.split_at(POOL as usize);
        assert!(
            first.iter().flatten().count() <= POOL as usize,
            "node {node}: {node_answers:?}"
        );
        assert_eq!(
            last.iter().flatten().collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "node {node}: {node_answers:?}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_call_is_refused_on_each_connection_to_the_replaced_primary_at_most_once_and_after_that_admitted()
-> Test {
    a_party_is_refused_at_most_once_per_connection_after_a_failover(Probe::Invoke).await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attach_is_refused_on_each_connection_to_the_replaced_primary_at_most_once_and_after_that_answered()
-> Test {
    a_party_is_refused_at_most_once_per_connection_after_a_failover(Probe::Attach).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_call_is_refused_on_each_connection_to_the_replaced_primary_at_most_once_and_after_that_answered()
-> Test {
    a_party_is_refused_at_most_once_per_connection_after_a_failover(Probe::GetCall).await
}
