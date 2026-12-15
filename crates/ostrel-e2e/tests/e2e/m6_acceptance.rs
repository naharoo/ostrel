//! The acceptance of the audit log, the Admin API and `ostrel ctl`: an operator cancels a running call and a
//! viewer is refused, each audited; the effective policy of an op names the layer of every value; an audit
//! record past `audit.retention` is gone from the Backend. And of tracing: one call through three nodes exports
//! one trace over OTLP, and a call whose trace is not sampled exports nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use opentelemetry::trace::{FutureExt as _, TraceContextExt as _};
use ostrel_backend::types::{ExpiryKind, SweepKind};
use ostrel_e2e::cluster::{CliRun, Cluster, ClusterError, ClusterOptions};
use ostrel_e2e::config_options::{
    ADMIN_SUBJECT, ConfigOptions, ControlPrincipal, ControlRole, TOKENS_OUT_OF_REACH_OF_THE_CLOCK,
};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::OutcomeCode;
use ostrel_testkit::collector::Collector;
use ostrel_testkit::example_contract;
use ostrel_testkit::forms_contract::Bookings;
use reqwest::Method;
use serde_json::{Value, json};

use crate::otlp_trace::{
    CLIENT, CONSUMER, Exported, INTERNAL, PRODUCER, Responding, SERVER, SdkTracing, hex,
    unsampled_caller_in, until_exported,
};
use crate::support::{
    BILLING_PACKAGE, LONG_CALL, LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, cluster_with,
    create_call, failed, issue_call, options, retry_policy, retrying, until_backing_off,
    until_the_retry_timers_sleep,
};
use crate::user_support::{user_auth_lines, user_token};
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
        .push_with(0, Some("not-a-token"), BILLING_PACKAGE, DESCRIPTOR_SET, false)
        .await?;
    assert_eq!(control.status, 401, "{:?}", control.body);
    Ok(())
}

/// A read of a call that Redis does not answer within the command timeout, which the node counts as a Backend
/// error of its method; the answer is let through again once the node has counted it.
async fn a_backend_error_counted(cluster: &Cluster) -> Result<(), Box<dyn std::error::Error>> {
    let relays: Vec<_> = cluster
        .nodes
        .iter()
        .take(1)
        .filter_map(|node| node.redis_relay())
        .collect();
    assert_eq!(relays.len(), 1);
    for relay in &relays {
        relay.hold().await;
    }
    let raw = cluster.raw_client(0).await?;
    let counted = async {
        until("a node counting the Backend error", GRACE * 2, || async {
            let text = cluster.node(0).metrics().await.ok()?;
            text.contains("ostrel_backend_errors_total{").then_some(())
        })
        .await?;
        for relay in &relays {
            relay.release();
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (read, counted) = tokio::join!(
        raw.get_call(ostrel_proto::ostrel::gateway::v1::GetCallRequest {
            call_id: ostrel_proto::identifiers::CallId::generate().to_string(),
            ..Default::default()
        }),
        counted
    );
    counted?;
    assert!(read.is_err(), "{read:?}");
    Ok(())
}

/// A call to a deprecated op, which no one serves: counted when it is admitted.
async fn a_deprecated_op_called(client: &ostrel_sdk::Client) -> Result<(), Box<dyn std::error::Error>> {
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
        "move-rate", MOVE, SLOW_RATE, 2, "exact",
    ))];
    options.extra.redis_relay = true;
    options.extra.redis_command_timeout = Some(GRACE);
    let cluster =
        crate::http_support::cluster_of_forms_on(&crate::http_support::Web::of_clients(), options)
            .await?;
    let mut responder = cluster.responder(0, WAREHOUSE, 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    responder.until_ready(GRACE).await?;
    run_the_known_workload(&cluster, &mut responder, &first, &second).await?;
    let feeder = cluster.feed_responder(2, FEEDERS, 1)?;
    feeder.until_ready(GRACE).await?;
    streams_both_ways(&second).await?;
    a_deprecated_op_called(&first).await?;
    credentials_refused_on_every_surface(&cluster).await?;
    cluster.until_reapers_passed(ExpiryKind::AttemptLease).await?;
    cluster.until_sweeps_passed(SweepKind::Nodes).await?;

    // One stream is held by the feeders' only credit and one waits behind it, so that the queue and the calls in
    // flight of the cluster are not empty when the nodes sample. Only the feeder serves the ops of the feed, so
    // no registration a killed responder left behind can take either call.
    let feed = example_contract::FeedClient::new(&first);
    let _holding = feed.watch(example_contract::pb::CancelOrderRequest {
        order_id: "forever".to_owned(),
    }).await?;
    feeder
        .event("the held stream starting", "started forever", GRACE)
        .await?;
    let _queued = feed.watch(example_contract::pb::CancelOrderRequest {
        order_id: "forever".to_owned(),
    }).await?;
    // The queued stream is dispatched after its caller was told it is accepted, so the first sample after the
    // change may not see it: the clock is moved by the sampler's interval until a sample does.
    let scrapes = until("the queue depth sampled", GRACE * 3, || async {
        if let Err(error) = until_every_node_sampled_after_moving_by_its_interval(&cluster).await {
            eprintln!("the nodes were not all sampled after a move: {error}");
            return None;
        }
        let scrapes = scraped(&cluster).await.ok()?;
        let missing = crate::spec_metrics::what_the_scrapes_get_wrong(&scrapes)
            .iter()
            .any(|wrong| wrong.starts_with("ostrel_queue_depth"));
        (!missing).then_some(scrapes)
    })
    .await?;
    // Last, because a node whose Redis went quiet is not one the scenario can wait on again.
    a_backend_error_counted(&cluster).await?;
    let mut scrapes = scrapes;
    scrapes.push(cluster.node(0).metrics().await?);
    assert_eq!(
        crate::spec_metrics::what_the_scrapes_get_wrong(&scrapes),
        Vec::<String>::new()
    );
    Ok(())
}
