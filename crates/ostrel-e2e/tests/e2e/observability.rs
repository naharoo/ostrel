//! What a node says of a call: the trace it is in, the log lines it leaves, the counters it adds to, and what
//! no log may hold.

use ostrel_backend::types::ExpiryKind;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions};
use ostrel_e2e::metrics;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::call_header;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    GrantInvocations, InvokeClientFrame, TraceContext, invoke_client_frame, session_client_frame,
    session_server_frame,
};
use ostrel_testkit::collector::Collector;
use prost::Message as _;
use serde_json::Value;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, booking_json, client_token,
    cluster_of_forms_on, web_url,
};
use crate::session::{
    Answer, billing_registration, frame, next_frame, open, register, result_frame,
};
use crate::support::{
    LEASE_TTL, LONG_CALL, LONGEST_CALL, Test, accepted, accepted_call_id, cancel_frame,
    cluster_serving_shipping_with, cluster_with, dispatch_call, final_of, issue_call,
    on_a_manual_clock, options, summed, until_call_watched,
};

const TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";
const CALLER_SPAN: &str = "b7ad6b7169203331";

fn debugging(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        ..options(nodes)
    }
}

fn traced_header(order_id: &str) -> InvokeClientFrame {
    let mut header = call_header(
        Invoices::ISSUE,
        billing::IssueRequest {
            order_id: order_id.to_owned(),
        }
        .encode_to_vec(),
    );
    header.trace = Some(TraceContext {
        traceparent: format!("00-{TRACE_ID}-{CALLER_SPAN}-01"),
        ..TraceContext::default()
    });
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

fn logged(cluster: &Cluster) -> Vec<Value> {
    cluster
        .nodes
        .iter()
        .flat_map(|node| node.logs.lines())
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_trace_a_caller_names_reaches_the_responder_and_the_log_lines_of_the_call_carry_its_context()
-> Test {
    let cluster = cluster_with(debugging(2)).await?;
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("trace", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    let raw = cluster.raw_client(0).await?;
    let mut cancelled = raw.invoke();
    cancelled.send(traced_header("o-cancelled")).await?;
    let cancelled_id = accepted_call_id(&mut cancelled).await?;
    cancelled.send(cancel_frame("changed my mind")).await?;
    final_of(&mut cancelled).await?;
    session
        .send(frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: registered.reg_id,
                n: 1,
            },
        )))
        .await?;
    let mut served = raw.invoke();
    served.send(traced_header("o-served")).await?;
    accepted_call_id(&mut served).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    session
        .send(result_frame(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "INV",
        ))
        .await?;
    final_of(&mut served).await?;

    let lines = logged(&cluster);
    let of_the_call: Vec<&Value> = lines
        .iter()
        .filter(|line| line["call_id"] == cancelled_id.to_string())
        .collect();
    let cancel_lines = of_the_call
        .iter()
        .filter(|line| line["msg"] == "a party cancelled the call it waits on")
        .count();

    let trace = invocation.trace.ok_or("the invocation carries no trace")?;
    assert!(
        trace.traceparent.starts_with(&format!("00-{TRACE_ID}-")),
        "{trace:?}"
    );
    assert_eq!(cancel_lines, 1, "{of_the_call:?}");
    for line in &of_the_call {
        assert_eq!(line["trace_id"], TRACE_ID, "{line}");
        assert_eq!(line["op"], Invoices::ISSUE, "{line}");
        assert_eq!(line["client_id"], "e2e-client", "{line}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parent_a_responder_is_given_is_the_span_id_of_the_attempt_span_the_node_exports()
-> Test {
    let collector = Collector::grpc().await?;
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            sections: vec![format!(
                "observability:\n  otlp:\n    endpoint: {}\n    protocol: grpc\n    sample_ratio: 1.0\n",
                collector.endpoint()
            )],
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("parent", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    let raw = cluster.raw_client(0).await?;
    let mut served = raw.invoke();
    served.send(traced_header("o-parent")).await?;
    accepted_call_id(&mut served).await?;
    session
        .send(frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: registered.reg_id,
                n: 1,
            },
        )))
        .await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    session
        .send(result_frame(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "INV",
        ))
        .await?;
    final_of(&mut served).await?;

    let given = invocation
        .trace
        .ok_or("the invocation carries no trace")?
        .traceparent;
    let given_parent = given.split('-').nth(2).ok_or("no parent id")?.to_owned();
    let given_bytes = given_parent
        .as_bytes()
        .chunks(2)
        .map(|pair| Ok(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?))
        .collect::<Result<Vec<u8>, Box<dyn std::error::Error>>>()?;
    let exported = until(
        "the node exported the attempt span",
        Duration::from_secs(60),
        || async {
            collector
                .received()
                .iter()
                .flat_map(|received| &received.spans)
                .find(|span| span.name.starts_with("ostrel.attempt"))
                .map(|span| span.span_id.clone())
        },
    )
    .await?;

    assert_eq!(given_bytes, exported, "{given}");
    assert_ne!(
        given_parent, CALLER_SPAN,
        "the caller's own span is not the parent"
    );
    Ok(())
}

fn hex_of(span_id: &[u8]) -> Option<String> {
    Some(format!(
        "{:016x}",
        u64::from_be_bytes(span_id.try_into().ok()?)
    ))
}

async fn cluster_logging_payloads(
    collector: &Collector,
) -> Result<Cluster, Box<dyn std::error::Error>> {
    cluster_of_forms_on(
        &Web::of_clients(),
        ClusterOptions {
            extra: Extra {
                log_level: Some("debug".to_owned()),
                sections: vec![
                    format!(
                        "observability:\n  otlp:\n    endpoint: {}\n    protocol: grpc\n    sample_ratio: 1.0\n",
                        collector.endpoint()
                    ),
                    "defaults:\n  op_policy:\n    log_payloads: true\n".to_owned(),
                ],
                ..Extra::default()
            },
            ..options(1)
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_over_the_http_edge_logs_its_payloads_under_the_context_and_the_spans_the_collector_received()
-> Test {
    let collector = Collector::grpc().await?;
    let cluster = cluster_logging_payloads(&collector).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;

    let posting = Request::post(&format!(
        "{url}/v1/ops/{}",
        ostrel_contract_fixtures::forms_contract::Bookings::HOLD
    ))
    .bearer(&token)
    .header("traceparent", &format!("00-{TRACE_ID}-{CALLER_SPAN}-01"))
    .body(JSON, booking_json("b-1").into_bytes())
    .send();
    let serving = async {
        let invocation = responder.invocation().await?;
        responder
            .confirm(
                invocation.r#ref.as_ref().ok_or("no attempt")?,
                "b-1",
                "told",
            )
            .await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (finished, served) = tokio::join!(posting, serving);
    let finished = finished?;
    served?;
    let call_id = finished.call_id()?;

    let exported = until(
        "the node exported the call and the attempt spans",
        Duration::from_secs(60),
        || async {
            let spans: Vec<_> = collector
                .received()
                .iter()
                .flat_map(|received| received.spans.clone())
                .collect();
            let call = spans
                .iter()
                .find(|span| span.name.starts_with("ostrel.call"))?;
            let attempt = spans
                .iter()
                .find(|span| span.name.starts_with("ostrel.attempt"))?;
            Some((hex_of(&call.span_id)?, hex_of(&attempt.span_id)?))
        },
    )
    .await?;
    let lines = logged(&cluster);
    let of = |message: &str| -> Vec<&Value> {
        lines
            .iter()
            .filter(|line| line["call_id"] == call_id && line["msg"] == message)
            .collect()
    };
    let request = of("the request payload of a call");
    let response = of("the response payload of a call");
    let edge = of("a call watch is open");

    assert_eq!(finished.status, 200, "{finished:?}");
    assert_eq!(request.len(), 1, "{request:?}");
    assert_eq!(response.len(), 1, "{response:?}");
    assert_eq!(edge.len(), 1, "{edge:?}");
    for line in [request[0], response[0], edge[0]] {
        assert_eq!(line["level"], "DEBUG", "{line}");
        assert_eq!(line["trace_id"], TRACE_ID, "{line}");
        assert_eq!(
            line["op"],
            ostrel_contract_fixtures::forms_contract::Bookings::HOLD,
            "{line}"
        );
        assert_eq!(line["client_id"], "e2e-client", "{line}");
    }
    assert_eq!(
        request[0]["span_id"], exported.0,
        "the request is of the call span"
    );
    assert_eq!(
        response[0]["span_id"], exported.1,
        "the response is of the attempt span"
    );
    assert_eq!(
        edge[0]["span_id"], exported.0,
        "a line the HTTP edge's wait writes is of the call span"
    );
    assert!(
        request[0]["json"]
            .as_str()
            .is_some_and(|text| text.contains("b-1")),
        "{}",
        request[0]
    );
    assert!(
        response[0]["json"]
            .as_str()
            .is_some_and(|text| text.contains("told")),
        "{}",
        response[0]
    );
    Ok(())
}

const FORBIDDEN_LABELS: [&str; 4] = ["call_id", "trace_id", "client_id", "tenant"];

#[derive(Debug, PartialEq)]
struct Counted {
    ok: f64,
    no_responders: f64,
    responder_lost: f64,
    calls: f64,
    admitted: f64,
    attempts_ok: f64,
    attempts_lost: f64,
}

async fn counted(cluster: &Cluster) -> Result<Counted, Box<dyn std::error::Error>> {
    Ok(Counted {
        ok: summed(cluster, "ostrel_calls_total", &[("outcome", "OK")]).await?,
        no_responders: summed(
            cluster,
            "ostrel_calls_total",
            &[("outcome", "NO_RESPONDERS")],
        )
        .await?,
        responder_lost: summed(
            cluster,
            "ostrel_calls_total",
            &[("outcome", "RESPONDER_LOST")],
        )
        .await?,
        calls: summed(cluster, "ostrel_calls_total", &[]).await?,
        admitted: summed(cluster, "ostrel_admission_duration_seconds_count", &[]).await?,
        attempts_ok: summed(cluster, "ostrel_attempts_total", &[("outcome", "OK")]).await?,
        attempts_lost: summed(
            cluster,
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_LOST")],
        )
        .await?,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_counters_of_a_known_workload_add_up_to_its_calls_across_the_nodes_and_carry_no_identity_label()
-> Test {
    let cluster = cluster_serving_shipping_with(on_a_manual_clock(3)).await?;
    let callers = [
        cluster.client(0).await?,
        cluster.client(1).await?,
        cluster.client(2).await?,
    ];
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let before = counted(&cluster).await?;

    for caller in &callers[..2] {
        caller.call(dispatch_call("unserved", LONGEST_CALL)?).await;
    }
    for (index, caller) in callers.iter().enumerate() {
        caller
            .call(issue_call(&format!("answered-{index}"), LONGEST_CALL)?)
            .await;
    }
    let lost = Behaviour::Hang.order_id("lost");
    let hanging = accepted(&callers[2], issue_call(&lost, LONGEST_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {lost}"), GRACE)
        .await?;
    until_call_watched(&cluster, 2, hanging.call_id()).await?;
    let session = cluster
        .session_serving(Invoices::ISSUE, "warehouse")
        .await?;
    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    bounded("the lost call ending", GRACE, hanging.result()).await?;
    let added = |now: &Counted| {
        [
            now.ok - before.ok,
            now.no_responders - before.no_responders,
            now.responder_lost - before.responder_lost,
            now.calls - before.calls,
            now.admitted - before.admitted,
            now.attempts_ok - before.attempts_ok,
            now.attempts_lost - before.attempts_lost,
        ]
    };
    let wanted = [3.0, 2.0, 1.0, 6.0, 6.0, 3.0, 1.0];
    until(
        "every counter of the workload reaching its count",
        GRACE,
        || async {
            let now = counted(&cluster).await.ok()?;
            added(&now)
                .iter()
                .zip(wanted)
                .all(|(counted, wanted)| *counted >= wanted)
                .then_some(())
        },
    )
    .await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    let after = counted(&cluster).await?;

    assert_eq!(added(&after), wanted);
    for node in &cluster.nodes {
        for sample in metrics::parse(&node.metrics().await?) {
            for label in FORBIDDEN_LABELS {
                assert_eq!(sample.label(label), None, "{sample:?}");
            }
        }
    }
    Ok(())
}

fn unique_markers() -> Result<(ClientSpec, String), Box<dyn std::error::Error>> {
    let secret = "marker-secret-7f3a91c2d8e04b65".to_owned();
    Ok((ClientSpec::with_secret("e2e-marked", &secret)?, secret))
}

#[tokio::test(flavor = "multi_thread")]
async fn no_secret_token_key_or_payload_a_workload_used_appears_in_any_log_of_any_node() -> Test {
    let (marked, secret) = unique_markers()?;
    let config = ConfigOptions {
        clients: vec![ConfigOptions::default().clients.remove(0), marked],
        ..ConfigOptions::default()
    };
    let signing_key_marker = config.signing_keys_json();
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: config,
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client_as(0, "e2e-marked").await?;
    responder.until_ready(GRACE).await?;
    let payload = "payload-marker-5b1e8c0a93d2447f";
    caller.call(issue_call(payload, LONG_CALL)?).await;
    let token = cluster
        .raw_client_as(1, "e2e-marked")
        .await?
        .token()
        .to_owned();
    let refused = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", "e2e-marked"),
            ("client_secret", "wrong-secret-marker-c41d"),
        ])
        .send()
        .await?;
    let control_token = cluster.admin_token()?;
    cluster
        .push_with(
            0,
            Some(&control_token),
            "acme.billing.v1",
            b"not a descriptor set",
            false,
        )
        .await?;

    let keys: Value = serde_json::from_str(&signing_key_marker)?;
    let private_key = keys["keys"][0]["jwk"]["d"]
        .as_str()
        .ok_or("the signing key has no private part")?
        .to_owned();
    let secrets = [
        secret.as_str(),
        "wrong-secret-marker-c41d",
        payload,
        token.as_str(),
        control_token.as_str(),
        private_key.as_str(),
    ];
    let lines: Vec<String> = cluster
        .nodes
        .iter()
        .flat_map(|node| node.logs.lines())
        .collect();

    assert_eq!(refused.status().as_u16(), 401);
    assert!(
        lines.len() > 10,
        "the nodes logged at debug level: {} lines",
        lines.len()
    );
    for marker in secrets {
        let leaking: Vec<&String> = lines.iter().filter(|line| line.contains(marker)).collect();
        assert!(leaking.is_empty(), "{marker}: {leaking:?}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scrape_that_asks_for_openmetrics_shows_the_trace_id_of_a_sampled_call_on_its_duration_and_one_end_of_the_document()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            sections: vec!["observability:\n  metrics:\n    exemplars: true\n".to_owned()],
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let mut call = cluster.raw_client(0).await?.invoke();
    call.send(traced_header("o-exemplar")).await?;
    accepted_call_id(&mut call).await?;
    final_of(&mut call).await?;

    let scraped = || async {
        let mut texts = Vec::new();
        for node in &cluster.nodes {
            let text = reqwest::Client::new()
                .get(format!("{}/metrics", node.ops_url()))
                .header("accept", "application/openmetrics-text")
                .send()
                .await
                .ok()?
                .text()
                .await
                .ok()?;
            texts.push(text);
        }
        Some(texts)
    };
    let texts = until(
        "the duration of the call carrying its trace id",
        GRACE,
        || async {
            let texts = scraped().await?;
            texts
                .iter()
                .any(|text| exemplar_of_the_duration(text))
                .then_some(texts)
        },
    )
    .await?;

    for text in &texts {
        assert_eq!(text.matches("# EOF").count(), 1, "{text}");
    }
    let with_the_exemplar = texts
        .iter()
        .filter(|text| exemplar_of_the_duration(text))
        .count();
    assert_eq!(
        with_the_exemplar, 1,
        "the node that ended the call shows it"
    );
    Ok(())
}

fn exemplar_of_the_duration(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("ostrel_call_duration_seconds_bucket")
            && line.contains(&format!("# {{trace_id=\"{TRACE_ID}\"}}"))
    })
}
