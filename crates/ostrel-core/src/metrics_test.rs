use std::collections::{BTreeMap, BTreeSet};

use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};

use ostrel_auth::client::Throttled;
use ostrel_backend::types::{QueueGroup, StreamDirection};

use super::*;
use crate::admission::rejection::Rejection;
use crate::auth_failures::{AuthFailureReason, AuthSurface};

const OP: &str = "acme.orders.v1.Orders/Create";

/// The table of the metrics spec, row by row: name, type, labels, and whether a node of this release
/// exposes it. A metric that is not shipped must not be exposed at all, so that nothing is half there.
const TABLE: [(&str, &str, &[&str], bool); 36] = [
    (
        "ostrel_calls_total",
        "counter",
        &["op", "exchange_pattern", "outcome", "node"],
        true,
    ),
    (
        "ostrel_call_duration_seconds",
        "histogram",
        &["op", "outcome", "node"],
        true,
    ),
    (
        "ostrel_admission_duration_seconds",
        "histogram",
        &["op", "node"],
        true,
    ),
    (
        "ostrel_attempts_total",
        "counter",
        &["op", "group", "outcome", "node"],
        true,
    ),
    (
        "ostrel_redeliveries_total",
        "counter",
        &["op", "group", "node"],
        true,
    ),
    (
        "ostrel_retries_total",
        "counter",
        &["op", "outcome", "node"],
        true,
    ),
    ("ostrel_calls_in_flight", "gauge", &["op"], true),
    ("ostrel_queue_depth", "gauge", &["op", "group"], true),
    ("ostrel_registrations", "gauge", &["op", "group"], true),
    (
        "ostrel_responder_free_credits",
        "gauge",
        &["op", "group"],
        true,
    ),
    (
        "ostrel_stream_items_total",
        "counter",
        &["op", "direction", "node"],
        true,
    ),
    (
        "ostrel_dedup_total",
        "counter",
        &["op", "result", "node"],
        false,
    ),
    (
        "ostrel_throttled_total",
        "counter",
        &["op", "quota", "node"],
        false,
    ),
    (
        "ostrel_deprecated_calls_total",
        "counter",
        &["op", "node"],
        true,
    ),
    (
        "ostrel_dispatch_local_total",
        "counter",
        &["op", "node"],
        true,
    ),
    (
        "ostrel_dispatch_remote_total",
        "counter",
        &["op", "node"],
        true,
    ),
    ("ostrel_connections", "gauge", &["listener", "node"], true),
    ("ostrel_sessions", "gauge", &["node"], true),
    (
        "ostrel_auth_failures_total",
        "counter",
        &["surface", "reason", "node"],
        true,
    ),
    (
        "ostrel_token_requests_throttled_total",
        "counter",
        &["limit", "client", "node"],
        true,
    ),
    (
        "ostrel_backend_requests_seconds",
        "histogram",
        &["shard", "method", "node"],
        true,
    ),
    (
        "ostrel_backend_errors_total",
        "counter",
        &["shard", "method", "kind", "node"],
        true,
    ),
    ("ostrel_backend_shard_up", "gauge", &["shard", "node"], true),
    (
        "ostrel_unconfirmed_admissions_total",
        "counter",
        &["node"],
        true,
    ),
    ("ostrel_admission_queue_depth", "gauge", &["node"], true),
    (
        "ostrel_admission_queue_wait_seconds",
        "histogram",
        &["node"],
        true,
    ),
    (
        "ostrel_admission_refusals_total",
        "counter",
        &["reason", "node"],
        true,
    ),
    (
        "ostrel_dispatch_local_refusals_total",
        "counter",
        &["reason", "node"],
        true,
    ),
    (
        "ostrel_reaper_claims_total",
        "counter",
        &["kind", "node"],
        true,
    ),
    (
        "ostrel_reaper_passes_total",
        "counter",
        &["kind", "node"],
        true,
    ),
    (
        "ostrel_sweeper_passes_total",
        "counter",
        &["kind", "node"],
        true,
    ),
    (
        "ostrel_housekeeping_restarts_total",
        "counter",
        &["kind", "node"],
        true,
    ),
    (
        "ostrel_housekeeping_given_up_total",
        "counter",
        &["kind", "node"],
        true,
    ),
    ("ostrel_registry_invalid_ops", "gauge", &["node"], true),
    (
        "ostrel_quota_reservations_reclaimed_total",
        "counter",
        &["node"],
        true,
    ),
    (
        "ostrel_kms_requests_total",
        "counter",
        &["operation", "outcome", "node"],
        true,
    ),
];

/// Always shipped, so it carries no shipped flag and sits outside `TABLE`.
const BUILD_INFO: (&str, &str, &[&str]) = (
    "ostrel_build_info",
    "gauge",
    &["version", "protocol", "node"],
);

/// The labels the metrics spec and the decision on auxiliary labels allow on any metric.
const ALLOWED_LABELS: [&str; 19] = [
    "op",
    "shard",
    "group",
    "exchange_pattern",
    "outcome",
    "node",
    "direction",
    "result",
    "quota",
    "listener",
    "kind",
    "method",
    "surface",
    "reason",
    "operation",
    "version",
    "protocol",
    "limit",
    "client",
];

/// What identifies one call, one caller or one user, and so never labels a metric.
const FORBIDDEN_LABELS: [&str; 9] = [
    "trace_id",
    "span_id",
    "call_id",
    "client_id",
    "tenant",
    "user",
    "subject",
    "idempotency_key",
    "attempt",
];

#[derive(Debug, Clone, PartialEq)]
struct Sample {
    name: String,
    labels: BTreeMap<String, String>,
    value: f64,
}

/// An exposition read back: the type each metric declared and every sample.
#[derive(Debug, Default)]
struct Exposed {
    types: BTreeMap<String, String>,
    samples: Vec<Sample>,
}

fn labels_of(inside: &str) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    let mut rest = inside;
    while let Some((name, after_name)) = rest.split_once("=\"") {
        let (value, after_value) = after_name.split_once('"').expect("a closing quote");
        labels.insert(name.to_owned(), value.to_owned());
        rest = after_value.strip_prefix(',').unwrap_or(after_value);
    }
    labels
}

fn exposed(text: &str) -> Exposed {
    let mut read = Exposed::default();
    for line in text.lines() {
        if let Some(declared) = line.strip_prefix("# TYPE ") {
            let (name, kind) = declared.split_once(' ').expect("a name and a type");
            read.types.insert(name.to_owned(), kind.to_owned());
        } else if !line.starts_with('#') && !line.is_empty() {
            let (series, value) = line.rsplit_once(' ').expect("a series and a value");
            let (name, labels) = match series.split_once('{') {
                Some((name, labelled)) => (
                    name,
                    labels_of(labelled.strip_suffix('}').expect("a closing brace")),
                ),
                None => (series, BTreeMap::new()),
            };
            read.samples.push(Sample {
                name: name.to_owned(),
                labels,
                value: value.parse().expect("a number"),
            });
        }
    }
    read
}

impl Exposed {
    /// The label names of every sample of the metric declared as `name`, without the bucket bound.
    fn label_names(&self, name: &str) -> BTreeSet<String> {
        self.samples
            .iter()
            .filter(|sample| {
                sample.name == name
                    || ["_bucket", "_sum", "_count"]
                        .iter()
                        .any(|suffix| sample.name == format!("{name}{suffix}"))
            })
            .flat_map(|sample| sample.labels.keys().cloned())
            .filter(|label| label != "le")
            .collect()
    }

    /// The value of the one sample called `name` that carries every one of `labels`.
    fn value(&self, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
        let found: Vec<&Sample> = self
            .samples
            .iter()
            .filter(|sample| {
                sample.name == name
                    && labels.iter().all(|(key, value)| {
                        sample.labels.get(*key).map(String::as_str) == Some(*value)
                    })
            })
            .collect();
        match found.as_slice() {
            [only] => Some(only.value),
            _ => None,
        }
    }
}

fn node() -> NodeId {
    NodeId::generate()
}

fn build() -> BuildInfo<'static> {
    BuildInfo {
        version: "1.2.3",
        protocol: "ostrel.gateway.v1",
    }
}

fn metrics_of(node: NodeId) -> Metrics {
    Metrics::new(node, true, &build())
}

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn finished(outcome: OutcomeCode) -> CallFinished {
    CallFinished {
        op: op(),
        exchange_pattern: ExchangePattern::RequestResponse,
        outcome,
        duration: Duration::from_millis(250),
        trace_id: None,
    }
}

fn ended(outcome: OutcomeCode) -> AttemptEnded {
    AttemptEnded {
        op: op(),
        group: GroupName::try_from("payments").expect("a group name"),
        outcome,
    }
}

fn failing(kind: &str) -> BackendError {
    let source = || kind.to_owned().into();
    match kind {
        "not_executed" => BackendError::NotExecuted { source: source() },
        "ambiguous" => BackendError::Ambiguous { source: source() },
        "conflict" => BackendError::Conflict {
            detail: kind.to_owned(),
        },
        "invalid" => BackendError::Invalid {
            detail: kind.to_owned(),
        },
        _ => BackendError::Internal { source: source() },
    }
}

/// A node that has measured one of everything it measures.
fn measured() -> (Metrics, NodeId) {
    let node = node();
    let metrics = metrics_of(node);
    metrics.admission_observed(&op(), Duration::from_millis(5));
    metrics.deprecated_call_admitted(&op());
    metrics.dispatched_locally(&op());
    metrics.dispatched_remotely(&op());
    metrics.token_request_throttled(Throttled::Client("orders-app"));
    metrics.stream_item_appended(&op(), StreamDirection::Up);
    metrics.call_finished(&finished(OutcomeCode::Ok));
    metrics.attempt_ended(&ended(OutcomeCode::Ok));
    metrics.retried(&retried(OutcomeCode::ResponderLost));
    metrics.redelivered(&redelivered("payments"));
    metrics.reaper_claimed(ExpiryKind::Dispatch, 2);
    metrics.reaper_pass_over(ExpiryKind::Dispatch);
    metrics.sweeper_pass_began(SweepKind::Quotas);
    metrics.housekeeping_restarted("reaper:dispatch");
    metrics.housekeeping_given_up("reaper:dispatch");
    metrics.kms_requested("generate_data_key", "ok");
    metrics.backend_request(
        "all",
        "admit",
        Duration::from_millis(3),
        Some(&failing("ambiguous")),
    );
    metrics.set_backend_shard_up("0", true);
    metrics.set_registry_invalid_ops(1);
    drop(metrics.connections_on("public").enter());
    drop(metrics.sessions().enter());
    metrics
        .auth_failures()
        .refused(AuthSurface::Grpc, AuthFailureReason::Missing);
    metrics.show_cluster_counts(&ClusterCounts {
        calls_in_flight: BTreeMap::from([(op(), 3)]),
        queue_depth: BTreeMap::from([((op(), QueueGroup::Unassigned), 2)]),
        registrations: BTreeMap::from([((op(), group_named("payments")), 1)]),
        free_credits: BTreeMap::from([((op(), group_named("payments")), 4)]),
    });
    (metrics, node)
}

#[test]
fn the_exposition_is_the_text_format_a_scraper_reads() {
    assert_eq!(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8");
}

#[test]
fn every_shipped_metric_has_the_name_type_and_labels_of_the_spec_table() {
    let (metrics, _node) = measured();

    let read = exposed(&metrics.render());

    for (name, kind, labels, shipped) in
        TABLE
            .iter()
            .copied()
            .chain([(BUILD_INFO.0, BUILD_INFO.1, BUILD_INFO.2, true)])
    {
        if !shipped {
            assert_eq!(read.types.get(name), None, "{name} is not shipped");
            continue;
        }
        assert_eq!(
            read.types.get(name).map(String::as_str),
            Some(kind),
            "the type of {name}"
        );
        let expected: BTreeSet<String> = labels.iter().map(|label| (*label).to_owned()).collect();
        assert_eq!(read.label_names(name), expected, "the labels of {name}");
    }
}

#[test]
fn nothing_is_exposed_that_the_spec_table_does_not_list() {
    let (metrics, _node) = measured();

    let read = exposed(&metrics.render());

    let listed: BTreeSet<&str> = TABLE
        .iter()
        .map(|row| row.0)
        .chain([BUILD_INFO.0])
        .collect();
    for name in read.types.keys() {
        assert!(listed.contains(name.as_str()), "{name} is not in the table");
    }
}

#[test]
fn no_metric_carries_a_label_outside_the_allowed_set_or_one_that_identifies_a_call() {
    let (metrics, _node) = measured();

    let read = exposed(&metrics.render());

    for sample in &read.samples {
        for label in sample.labels.keys().filter(|label| *label != "le") {
            assert!(
                ALLOWED_LABELS.contains(&label.as_str()),
                "{label} on {} is not an allowed label",
                sample.name
            );
            assert!(
                !FORBIDDEN_LABELS.contains(&label.as_str()),
                "{label} on {} identifies a call, a caller or a user",
                sample.name
            );
        }
    }
}

/// The four gauges that are facts of the cluster, which carry no node.
const CLUSTER_GAUGES: [&str; 4] = [
    "ostrel_calls_in_flight",
    "ostrel_queue_depth",
    "ostrel_registrations",
    "ostrel_responder_free_credits",
];

fn group_named(name: &str) -> GroupName {
    GroupName::try_from(name).expect("a group name")
}

#[test]
fn the_four_gauges_of_the_cluster_carry_no_node_and_every_other_sample_does() {
    let (metrics, node) = measured();

    let read = exposed(&metrics.render());

    for name in CLUSTER_GAUGES {
        assert_ne!(
            read.samples
                .iter()
                .filter(|sample| sample.name == name)
                .count(),
            0,
            "{name} has a series"
        );
    }
    for sample in &read.samples {
        let node_label = sample.labels.get("node").map(String::as_str);
        if CLUSTER_GAUGES.contains(&sample.name.as_str()) {
            assert_eq!(node_label, None, "{} carries no node", sample.name);
        } else {
            assert_eq!(
                node_label,
                Some(node.to_string().as_str()),
                "{} carries its node",
                sample.name
            );
        }
    }
}

#[test]
fn a_node_that_shows_nothing_exposes_none_of_the_four_gauges_and_keeps_its_other_metrics() {
    let (metrics, _node) = measured();

    metrics.hide_cluster_counts();

    let read = exposed(&metrics.render());
    for name in CLUSTER_GAUGES {
        assert_eq!(
            read.samples
                .iter()
                .filter(|sample| sample.name == name)
                .count(),
            0,
            "{name} has no series, which is not a series of zero"
        );
    }
    assert_ne!(read.value("ostrel_registry_invalid_ops", &[]), None);
}

#[test]
fn every_sample_carries_the_node_it_was_measured_on() {
    let (metrics, node) = measured();

    let read = exposed(&metrics.render());

    assert_ne!(read.samples.len(), 0, "the node measured something");
    for sample in read
        .samples
        .iter()
        .filter(|sample| !CLUSTER_GAUGES.contains(&sample.name.as_str()))
    {
        assert_eq!(
            sample.labels.get("node").map(String::as_str),
            Some(node.to_string().as_str()),
            "{}",
            sample.name
        );
    }
}

#[test]
fn a_finished_call_is_counted_by_op_pattern_and_outcome_and_timed_by_op_and_outcome() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.call_finished(&finished(OutcomeCode::Ok));
    metrics.call_finished(&finished(OutcomeCode::Ok));
    metrics.call_finished(&finished(OutcomeCode::DeadlineExceeded));

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_calls_total",
            &[
                ("op", OP),
                ("exchange_pattern", "REQUEST_RESPONSE"),
                ("outcome", "OK"),
                ("node", &node)
            ]
        ),
        Some(2.0)
    );
    assert_eq!(
        read.value(
            "ostrel_calls_total",
            &[("outcome", "DEADLINE_EXCEEDED"), ("node", &node)]
        ),
        Some(1.0)
    );
    assert_eq!(
        read.value(
            "ostrel_call_duration_seconds_count",
            &[("op", OP), ("outcome", "OK"), ("node", &node)]
        ),
        Some(2.0)
    );
    assert_eq!(
        read.value(
            "ostrel_call_duration_seconds_sum",
            &[("op", OP), ("outcome", "OK"), ("node", &node)]
        ),
        Some(0.5)
    );
}

#[test]
fn an_ended_attempt_is_counted_by_op_group_and_outcome() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.attempt_ended(&ended(OutcomeCode::ResponderLost));

    let read = exposed(&metrics.render());

    assert_eq!(
        read.value(
            "ostrel_attempts_total",
            &[
                ("op", OP),
                ("group", "payments"),
                ("outcome", "RESPONDER_LOST"),
                ("node", &node.to_string())
            ]
        ),
        Some(1.0)
    );
}

#[test]
fn the_group_label_is_left_out_where_the_config_turns_it_off() {
    let node = node();
    let metrics = Metrics::new(node, false, &build());
    metrics.attempt_ended(&ended(OutcomeCode::Ok));
    metrics.attempt_ended(&AttemptEnded {
        group: GroupName::try_from("shipping").expect("a group name"),
        ..ended(OutcomeCode::Ok)
    });

    let read = exposed(&metrics.render());

    let expected: BTreeSet<String> = ["op", "outcome", "node"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(read.label_names("ostrel_attempts_total"), expected);
    assert_eq!(
        read.value(
            "ostrel_attempts_total",
            &[("op", OP), ("outcome", "OK"), ("node", &node.to_string())]
        ),
        Some(2.0),
        "both groups count under the one series"
    );
}

#[test]
fn an_admission_is_timed_by_op() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.admission_observed(&op(), Duration::from_millis(5));

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_admission_duration_seconds_count",
            &[("op", OP), ("node", &node)]
        ),
        Some(1.0)
    );
    assert_eq!(
        read.value(
            "ostrel_admission_duration_seconds_sum",
            &[("op", OP), ("node", &node)]
        ),
        Some(0.005)
    );
}

#[test]
fn a_deprecated_call_is_counted_by_op() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.deprecated_call_admitted(&op());
    metrics.deprecated_call_admitted(&op());

    let read = exposed(&metrics.render());

    assert_eq!(
        read.value(
            "ostrel_deprecated_calls_total",
            &[("op", OP), ("node", &node.to_string())]
        ),
        Some(2.0)
    );
}

#[test]
fn a_local_and_a_remote_dispatch_are_counted_by_op_apart() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.dispatched_locally(&op());
    metrics.dispatched_remotely(&op());
    metrics.dispatched_remotely(&op());

    let read = exposed(&metrics.render());

    let labels = [("op", OP), ("node", &node.to_string())];
    assert_eq!(
        read.value("ostrel_dispatch_local_total", &labels),
        Some(1.0)
    );
    assert_eq!(
        read.value("ostrel_dispatch_remote_total", &labels),
        Some(2.0)
    );
}

#[test]
fn an_op_dispatched_only_one_way_shows_the_other_dispatch_counter_at_zero() {
    let node = node();
    let labels = [("op", OP), ("node", &node.to_string())];

    let remote_only = metrics_of(node);
    remote_only.dispatched_remotely(&op());
    let read = exposed(&remote_only.render());
    assert_eq!(
        read.value("ostrel_dispatch_local_total", &labels),
        Some(0.0)
    );
    assert_eq!(
        read.value("ostrel_dispatch_remote_total", &labels),
        Some(1.0)
    );

    let local_only = metrics_of(node);
    local_only.dispatched_locally(&op());
    let read = exposed(&local_only.render());
    assert_eq!(
        read.value("ostrel_dispatch_local_total", &labels),
        Some(1.0)
    );
    assert_eq!(
        read.value("ostrel_dispatch_remote_total", &labels),
        Some(0.0)
    );
}

#[test]
fn a_node_that_throttled_no_token_request_exposes_the_counter_with_its_address_series_at_zero() {
    let node = node();
    let read = exposed(&metrics_of(node).render());

    assert_eq!(
        read.types
            .get("ostrel_token_requests_throttled_total")
            .map(String::as_str),
        Some("counter")
    );
    assert_eq!(
        read.value(
            "ostrel_token_requests_throttled_total",
            &[
                ("limit", "source"),
                ("client", ""),
                ("node", &node.to_string())
            ]
        ),
        Some(0.0)
    );
}

#[test]
fn a_token_request_over_the_limit_of_an_address_is_counted_with_no_address_on_it() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.token_request_throttled(Throttled::Source);
    metrics.token_request_throttled(Throttled::Source);

    let read = exposed(&metrics.render());

    let name = "ostrel_token_requests_throttled_total";
    assert_eq!(
        read.value(name, &[("limit", "source"), ("client", "")]),
        Some(2.0)
    );
    assert_eq!(
        read.label_names(name),
        ["client", "limit", "node"].map(str::to_owned).into()
    );
}

#[test]
fn a_token_request_over_the_limit_of_a_client_is_counted_under_the_client_and_apart_from_the_address_limit()
 {
    let metrics = metrics_of(node());
    for _ in 0..3 {
        metrics.token_request_throttled(Throttled::Client("orders-app"));
    }
    metrics.token_request_throttled(Throttled::Client("billing-app"));

    let read = exposed(&metrics.render());

    let name = "ostrel_token_requests_throttled_total";
    assert_eq!(
        read.value(name, &[("limit", "client"), ("client", "orders-app")]),
        Some(3.0)
    );
    assert_eq!(
        read.value(name, &[("limit", "client"), ("client", "billing-app")]),
        Some(1.0)
    );
    assert_eq!(
        read.value(name, &[("limit", "source"), ("client", "")]),
        Some(0.0)
    );
}

#[test]
fn the_client_label_is_on_the_throttled_token_requests_and_on_no_other_metric() {
    let (metrics, _node) = measured();

    let read = exposed(&metrics.render());

    for sample in &read.samples {
        if sample.name != "ostrel_token_requests_throttled_total" {
            assert!(
                !sample.labels.contains_key("client"),
                "{} carries a client",
                sample.name
            );
        }
    }
}

#[test]
fn the_items_appended_to_a_stream_are_counted_by_op_and_direction() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.stream_item_appended(&op(), StreamDirection::Up);
    metrics.stream_item_appended(&op(), StreamDirection::Up);
    metrics.stream_item_appended(&op(), StreamDirection::Down);

    let read = exposed(&metrics.render());

    let count = |direction: &str| {
        read.value(
            "ostrel_stream_items_total",
            &[
                ("op", OP),
                ("direction", direction),
                ("node", &node.to_string()),
            ],
        )
    };
    assert_eq!((count("up"), count("down")), (Some(2.0), Some(1.0)));
}

#[test]
fn every_pass_of_a_reaper_is_counted_as_it_is_over_under_the_name_of_its_kind() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.reaper_pass_over(ExpiryKind::RetryDue);
    metrics.reaper_pass_over(ExpiryKind::RetryDue);
    metrics.reaper_pass_over(ExpiryKind::Wait);

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_reaper_passes_total",
            &[("kind", "retry_due"), ("node", &node)]
        ),
        Some(2.0)
    );
    assert_eq!(
        read.value(
            "ostrel_reaper_passes_total",
            &[("kind", "wait"), ("node", &node)]
        ),
        Some(1.0)
    );
    assert_eq!(
        read.value(
            "ostrel_reaper_passes_total",
            &[("kind", "queue"), ("node", &node)]
        ),
        None
    );
}

#[test]
fn reaper_claims_add_the_entries_a_pass_claimed_under_the_name_of_their_kind() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.reaper_claimed(ExpiryKind::Dispatch, 2);
    metrics.reaper_claimed(ExpiryKind::Dispatch, 1);
    metrics.reaper_claimed(ExpiryKind::AttemptLease, 4);

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_reaper_claims_total",
            &[("kind", "dispatch"), ("node", &node)]
        ),
        Some(3.0)
    );
    assert_eq!(
        read.value(
            "ostrel_reaper_claims_total",
            &[("kind", "attempt_lease"), ("node", &node)]
        ),
        Some(4.0)
    );
}

#[test]
fn every_expiry_kind_is_labelled_in_snake_case() {
    let expected = [
        (ExpiryKind::NodeLease, "node_lease"),
        (ExpiryKind::Dispatch, "dispatch"),
        (ExpiryKind::AttemptLease, "attempt_lease"),
        (ExpiryKind::AttemptTimeout, "attempt_timeout"),
        (ExpiryKind::Progress, "progress"),
        (ExpiryKind::StopGrace, "stop_grace"),
        (ExpiryKind::Queue, "queue"),
        (ExpiryKind::Wait, "wait"),
        (ExpiryKind::RetryDue, "retry_due"),
        (ExpiryKind::CallDeadline, "call_deadline"),
        (ExpiryKind::StreamIdle, "stream_idle"),
    ];
    assert_eq!(expected.len(), ExpiryKind::ALL.len());
    let node = node();
    let metrics = metrics_of(node);
    for (kind, _) in expected {
        metrics.reaper_claimed(kind, 1);
    }

    let read = exposed(&metrics.render());

    let node = node.to_string();
    for (kind, label) in expected {
        assert_eq!(
            read.value(
                "ostrel_reaper_claims_total",
                &[("kind", label), ("node", &node)]
            ),
            Some(1.0),
            "{kind:?}"
        );
    }
}

#[test]
fn a_pass_that_claimed_nothing_adds_no_series() {
    let metrics = metrics_of(node());
    metrics.reaper_claimed(ExpiryKind::Queue, 0);

    let read = exposed(&metrics.render());

    assert_eq!(
        read.samples
            .iter()
            .filter(|sample| sample.name == "ostrel_reaper_claims_total")
            .count(),
        0
    );
}

#[test]
fn a_backend_request_is_timed_by_method_and_a_failure_is_counted_by_its_kind() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.backend_request("all", "admit", Duration::from_millis(30), None);
    for kind in [
        "not_executed",
        "ambiguous",
        "conflict",
        "invalid",
        "internal",
    ] {
        metrics.backend_request(
            "all",
            "admit",
            Duration::from_millis(1),
            Some(&failing(kind)),
        );
    }

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_backend_requests_seconds_count",
            &[("shard", "all"), ("method", "admit"), ("node", &node)]
        ),
        Some(6.0),
        "a failed request is timed too"
    );
    for kind in [
        "not_executed",
        "ambiguous",
        "conflict",
        "invalid",
        "internal",
    ] {
        assert_eq!(
            read.value(
                "ostrel_backend_errors_total",
                &[
                    ("shard", "all"),
                    ("method", "admit"),
                    ("kind", kind),
                    ("node", &node)
                ]
            ),
            Some(1.0),
            "{kind}"
        );
    }
}

#[test]
fn a_backend_request_that_succeeded_counts_no_error() {
    let metrics = metrics_of(node());
    metrics.backend_request("all", "now", Duration::from_millis(1), None);

    let read = exposed(&metrics.render());

    assert_eq!(
        read.samples
            .iter()
            .filter(|sample| sample.name == "ostrel_backend_errors_total")
            .count(),
        0
    );
}

#[test]
fn the_invalid_ops_of_the_registry_are_a_gauge_that_follows_the_last_value_set() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.set_registry_invalid_ops(3);
    metrics.set_registry_invalid_ops(1);

    let read = exposed(&metrics.render());

    assert_eq!(
        read.value(
            "ostrel_registry_invalid_ops",
            &[("node", &node.to_string())]
        ),
        Some(1.0)
    );
}

#[test]
fn the_build_info_gauge_is_one_for_this_nodes_version_and_protocol() {
    let node = node();
    let metrics = metrics_of(node);

    let read = exposed(&metrics.render());

    assert_eq!(
        read.value(
            "ostrel_build_info",
            &[
                ("version", "1.2.3"),
                ("protocol", "ostrel.gateway.v1"),
                ("node", &node.to_string())
            ]
        ),
        Some(1.0)
    );
}

#[test]
fn every_pass_of_a_sweeper_is_counted_as_it_begins_under_the_name_of_its_kind() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.sweeper_pass_began(SweepKind::Quotas);
    metrics.sweeper_pass_began(SweepKind::Quotas);
    metrics.sweeper_pass_began(SweepKind::Dedup);

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        [
            read.value(
                "ostrel_sweeper_passes_total",
                &[("kind", "quotas"), ("node", &node)]
            ),
            read.value(
                "ostrel_sweeper_passes_total",
                &[("kind", "dedup"), ("node", &node)]
            ),
            read.value(
                "ostrel_sweeper_passes_total",
                &[("kind", "calls"), ("node", &node)]
            ),
        ],
        [Some(2.0), Some(1.0), None]
    );
}

#[test]
fn every_sweep_kind_is_labelled_in_snake_case() {
    let expected = [
        (SweepKind::Calls, "calls"),
        (SweepKind::Results, "results"),
        (SweepKind::Dedup, "dedup"),
        (SweepKind::Streams, "streams"),
        (SweepKind::Registrations, "registrations"),
        (SweepKind::Nodes, "nodes"),
        (SweepKind::Revisions, "revisions"),
        (SweepKind::Deks, "deks"),
        (SweepKind::Audit, "audit"),
        (SweepKind::Quotas, "quotas"),
    ];
    assert_eq!(expected.len(), SweepKind::ALL.len());

    let labels: Vec<&str> = expected
        .iter()
        .map(|(kind, _)| sweep_kind_label(*kind))
        .collect();

    assert_eq!(labels, expected.map(|(_, label)| label));
}

fn retried(code: OutcomeCode) -> Retried {
    Retried {
        op: op(),
        outcome: code,
    }
}

fn redelivered(name: &str) -> Redelivered {
    Redelivered {
        op: op(),
        group: GroupName::try_from(name).expect("a group name"),
    }
}

#[test]
fn a_retry_is_counted_under_the_op_and_the_outcome_of_the_attempt_retried() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.retried(&retried(OutcomeCode::ResponderLost));
    metrics.retried(&retried(OutcomeCode::ResponderLost));
    metrics.retried(&retried(OutcomeCode::NoResponders));

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_retries_total",
            &[("op", OP), ("outcome", "RESPONDER_LOST"), ("node", &node)]
        ),
        Some(2.0)
    );
    assert_eq!(
        read.value(
            "ostrel_retries_total",
            &[("op", OP), ("outcome", "NO_RESPONDERS"), ("node", &node)]
        ),
        Some(1.0)
    );
}

#[test]
fn a_redelivery_is_counted_under_the_op_and_the_group() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.redelivered(&redelivered("payments"));
    metrics.redelivered(&redelivered("payments"));
    metrics.redelivered(&redelivered("shipping"));

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_redeliveries_total",
            &[("op", OP), ("group", "payments"), ("node", &node)]
        ),
        Some(2.0)
    );
    assert_eq!(
        read.value(
            "ostrel_redeliveries_total",
            &[("op", OP), ("group", "shipping"), ("node", &node)]
        ),
        Some(1.0)
    );
}

#[test]
fn the_group_label_of_a_redelivery_is_left_out_where_the_config_turns_it_off() {
    let node = node();
    let metrics = Metrics::new(node, false, &build());
    metrics.redelivered(&redelivered("payments"));
    metrics.redelivered(&redelivered("shipping"));

    let read = exposed(&metrics.render());

    let expected: BTreeSet<String> = ["op", "node"].into_iter().map(str::to_owned).collect();
    assert_eq!(read.label_names("ostrel_redeliveries_total"), expected);
    assert_eq!(
        read.value(
            "ostrel_redeliveries_total",
            &[("op", OP), ("node", &node.to_string())]
        ),
        Some(2.0),
        "both groups count under the one series"
    );
}

#[test]
fn a_listener_with_no_connection_yet_shows_a_connection_count_of_zero() {
    let node = node();
    let metrics = metrics_of(node);

    let _count = metrics.connections_on("public");

    let read = exposed(&metrics.render());
    assert_eq!(
        read.value(
            "ostrel_connections",
            &[("listener", "public"), ("node", &node.to_string())]
        ),
        Some(0.0)
    );
}

#[test]
fn the_connections_of_each_listener_are_counted_apart_and_fall_as_they_end() {
    let node = node();
    let metrics = metrics_of(node);
    let public = metrics.connections_on("public");
    let internal = metrics.connections_on("internal");
    let first = public.enter();
    let second = public.enter();
    let third = internal.enter();
    let node_label = node.to_string();
    let count = |listener: &str| {
        exposed(&metrics.render()).value(
            "ostrel_connections",
            &[("listener", listener), ("node", &node_label)],
        )
    };

    assert_eq!(count("public"), Some(2.0));
    assert_eq!(count("internal"), Some(1.0));
    drop(first);
    assert_eq!(count("public"), Some(1.0));
    drop((second, third));
    assert_eq!(count("public"), Some(0.0));
    assert_eq!(count("internal"), Some(0.0));
}

#[test]
fn two_handles_of_one_listener_count_into_the_same_series() {
    let metrics = metrics_of(node());
    let first = metrics.connections_on("public");
    let second = metrics.connections_on("public");

    let held = first.enter();

    assert_eq!(second.current(), 1);
    drop(held);
    assert_eq!(second.current(), 0);
}

#[test]
fn the_sessions_of_the_node_are_counted_and_fall_as_they_end() {
    let node = node();
    let metrics = metrics_of(node);
    let sessions = metrics.sessions();
    let node_label = node.to_string();
    let count = || exposed(&metrics.render()).value("ostrel_sessions", &[("node", &node_label)]);
    assert_eq!(count(), Some(0.0));

    let first = sessions.enter();
    let second = sessions.enter();
    assert_eq!(count(), Some(2.0));

    drop(first);
    assert_eq!(count(), Some(1.0));
    drop(second);
    assert_eq!(count(), Some(0.0));
}

#[test]
fn a_refused_credential_is_counted_by_surface_and_reason_on_the_node_that_refused_it() {
    let node = node();
    let metrics = metrics_of(node);
    let failures = metrics.auth_failures();

    failures.refused(AuthSurface::Grpc, AuthFailureReason::Expired);
    failures.refused(AuthSurface::Grpc, AuthFailureReason::Expired);
    failures.refused(AuthSurface::Token, AuthFailureReason::Invalid);

    let read = exposed(&metrics.render());
    let node_label = node.to_string();
    let count = |surface: &str, reason: &str| {
        read.value(
            "ostrel_auth_failures_total",
            &[
                ("surface", surface),
                ("reason", reason),
                ("node", &node_label),
            ],
        )
    };
    assert_eq!(count("grpc", "expired"), Some(2.0));
    assert_eq!(count("token", "invalid"), Some(1.0));
    assert_eq!(count("http", "expired"), None);
}

#[test]
fn an_assertion_refused_for_a_full_cache_is_exposed_under_its_own_reason() {
    let node = node();
    let metrics = metrics_of(node);

    metrics
        .auth_failures()
        .refused(AuthSurface::Token, AuthFailureReason::AssertionCacheFull);

    let read = exposed(&metrics.render());
    let node_label = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_auth_failures_total",
            &[
                ("surface", "token"),
                ("reason", "assertion_cache_full"),
                ("node", &node_label),
            ],
        ),
        Some(1.0)
    );
}

#[test]
fn a_node_that_refused_no_credential_exposes_no_failure_series() {
    let metrics = metrics_of(node());

    let read = exposed(&metrics.render());

    assert!(
        read.samples
            .iter()
            .all(|sample| sample.name != "ostrel_auth_failures_total"),
        "no series before the first refusal"
    );
}

#[test]
fn a_call_refused_for_its_credential_is_counted_once_under_the_reason_it_was_decided() {
    let metrics = metrics_of(node());
    let failures = metrics.auth_failures();

    let answered = failures.rejected(AuthSurface::Http, Rejection::AuthorizationNotText);
    let untouched = failures.rejected(AuthSurface::Http, Rejection::UnknownOp);

    assert_eq!(answered, Rejection::AuthorizationNotText);
    assert_eq!(untouched, Rejection::UnknownOp);
    let read = exposed(&metrics.render());
    let total: f64 = read
        .samples
        .iter()
        .filter(|sample| sample.name == "ostrel_auth_failures_total")
        .map(|sample| sample.value)
        .sum();
    assert_eq!(total, 1.0);
}

const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";

fn finished_in_trace(trace_id: Option<&str>) -> CallFinished {
    CallFinished {
        trace_id: trace_id.map(str::to_owned),
        ..finished(OutcomeCode::Ok)
    }
}

fn exemplar_lines(exposition: &str) -> Vec<&str> {
    exposition
        .lines()
        .filter(|line| line.contains(" # {"))
        .collect()
}

#[test]
fn a_sampled_call_that_finished_attaches_its_trace_id_to_the_bucket_its_duration_fell_in() {
    let metrics = metrics_of(node()).with_exemplars(true);
    metrics.call_finished(&finished_in_trace(Some(TRACE)));

    let exposition = metrics.render_openmetrics();

    let lines = exemplar_lines(&exposition);
    assert_eq!(lines.len(), 1, "{exposition}");
    assert!(
        lines[0].starts_with("ostrel_call_duration_seconds_bucket{node="),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].ends_with(
            "le=\"0.48828125\",op=\"acme.orders.v1.Orders/Create\",outcome=\"OK\"} 1 # {trace_id=\"0af7651916cd43dd8448eb211c80319c\"} 0.25"
        ),
        "{}",
        lines[0]
    );
}

#[test]
fn a_call_whose_trace_is_not_sampled_attaches_no_exemplar() {
    let metrics = metrics_of(node()).with_exemplars(true);
    metrics.call_finished(&finished_in_trace(None));

    let exposition = metrics.render_openmetrics();

    assert_eq!(exemplar_lines(&exposition), Vec::<&str>::new());
    assert!(
        exposition.contains("ostrel_call_duration_seconds_count{"),
        "the call was still observed"
    );
}

#[test]
fn with_exemplars_off_a_sampled_call_attaches_none() {
    let metrics = metrics_of(node()).with_exemplars(false);
    metrics.call_finished(&finished_in_trace(Some(TRACE)));

    assert_eq!(
        exemplar_lines(&metrics.render_openmetrics()),
        Vec::<&str>::new()
    );
}

#[test]
fn the_text_format_is_the_same_bytes_with_exemplars_on_or_off() {
    let node = node();
    let on = metrics_of(node).with_exemplars(true);
    let off = metrics_of(node).with_exemplars(false);
    for metrics in [&on, &off] {
        metrics.call_finished(&finished_in_trace(Some(TRACE)));
    }

    let text = on.render();

    assert_eq!(text, off.render());
    assert!(!text.contains("trace_id"), "{text}");
    assert!(!text.contains("# EOF"), "{text}");
}

#[test]
fn the_openmetrics_document_has_one_end_marker_and_the_cluster_gauges_before_it() {
    let (metrics, _node) = measured();
    let metrics = metrics.with_exemplars(true);

    let document = metrics.render_openmetrics();

    assert_eq!(document.matches("# EOF").count(), 1, "{document}");
    assert!(document.ends_with("# EOF\n"), "{document}");
    let eof = document.find("# EOF").unwrap_or_default();
    for name in [
        "ostrel_calls_in_flight{",
        "ostrel_queue_depth{",
        "ostrel_registrations{",
        "ostrel_responder_free_credits{",
        "ostrel_calls_total{",
    ] {
        let at = document.find(name);
        assert!(at.is_some_and(|at| at < eof), "{name} in {document}");
    }
}

#[test]
fn the_connections_of_every_listener_are_counted_in_all_and_a_dropped_one_is_counted_out() {
    let metrics = metrics_of(node());
    let public = metrics.connections_on("public");
    let control = metrics.connections_on("control");
    assert_eq!(metrics.open_connections(), 0);

    let first = public.enter();
    let second = public.enter();
    let third = control.enter();
    assert_eq!(metrics.open_connections(), 3);

    drop((first, third));
    assert_eq!(metrics.open_connections(), 1);
    drop(second);
    assert_eq!(metrics.open_connections(), 0);
}

#[test]
fn every_request_to_kms_is_counted_under_its_operation_and_its_outcome() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.kms_requested("generate_data_key", "ok");
    metrics.kms_requested("decrypt", "throttled");
    metrics.kms_requested("decrypt", "throttled");
    metrics.kms_requested("decrypt", "refused");

    let read = exposed(&metrics.render());

    let node = node.to_string();
    let count = |operation: &str, outcome: &str| {
        read.value(
            "ostrel_kms_requests_total",
            &[
                ("operation", operation),
                ("outcome", outcome),
                ("node", &node),
            ],
        )
    };
    assert_eq!(count("generate_data_key", "ok"), Some(1.0));
    assert_eq!(count("decrypt", "throttled"), Some(2.0));
    assert_eq!(count("decrypt", "refused"), Some(1.0));
    assert_eq!(count("decrypt", "ok"), None);
}

#[test]
fn a_restart_and_a_give_up_of_a_housekeeping_kind_are_counted_under_its_name() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.housekeeping_restarted("reaper:dispatch");
    metrics.housekeeping_restarted("reaper:dispatch");
    metrics.housekeeping_restarted("sweeper:calls");
    metrics.housekeeping_given_up("sweeper:calls");

    let read = exposed(&metrics.render());

    let node = node.to_string();
    let value = |name: &str, kind: &str| read.value(name, &[("kind", kind), ("node", &node)]);
    assert_eq!(
        value("ostrel_housekeeping_restarts_total", "reaper:dispatch"),
        Some(2.0)
    );
    assert_eq!(
        value("ostrel_housekeeping_restarts_total", "sweeper:calls"),
        Some(1.0)
    );
    assert_eq!(
        value("ostrel_housekeeping_given_up_total", "sweeper:calls"),
        Some(1.0)
    );
    assert_eq!(
        value("ostrel_housekeeping_given_up_total", "reaper:dispatch"),
        None
    );
}

#[test]
fn reclaimed_quota_reservations_add_up_as_the_router_reports_them() {
    let node = node();
    let metrics = metrics_of(node);

    metrics.quota_reservations_reclaimed(2);
    metrics.quota_reservations_reclaimed(3);

    assert_eq!(
        exposed(&metrics.render()).value(
            "ostrel_quota_reservations_reclaimed_total",
            &[("node", &node.to_string())]
        ),
        Some(5.0)
    );
}

#[test]
fn backend_requests_and_errors_are_told_apart_by_the_shard_that_answered() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.backend_request("0", "now", Duration::from_millis(1), None);
    metrics.backend_request("1", "now", Duration::from_millis(1), None);
    metrics.backend_request(
        "1",
        "now",
        Duration::from_millis(1),
        Some(&failing("not_executed")),
    );

    let read = exposed(&metrics.render());

    let node = node.to_string();
    for (shard, count) in [("0", 1.0), ("1", 2.0)] {
        assert_eq!(
            read.value(
                "ostrel_backend_requests_seconds_count",
                &[("shard", shard), ("method", "now"), ("node", &node)]
            ),
            Some(count),
            "shard {shard}"
        );
    }
    assert_eq!(
        read.value(
            "ostrel_backend_errors_total",
            &[
                ("shard", "1"),
                ("method", "now"),
                ("kind", "not_executed"),
                ("node", &node)
            ]
        ),
        Some(1.0)
    );
    assert_eq!(
        read.value(
            "ostrel_backend_errors_total",
            &[("shard", "0"), ("method", "now"), ("node", &node)]
        ),
        None
    );
}

#[test]
fn a_shard_is_up_while_it_answers_and_down_from_the_probe_that_it_did_not() {
    let node = node();
    let metrics = metrics_of(node);
    metrics.set_backend_shard_up("0", true);
    metrics.set_backend_shard_up("1", true);
    metrics.set_backend_shard_up("1", false);

    let read = exposed(&metrics.render());

    let node = node.to_string();
    assert_eq!(
        read.value(
            "ostrel_backend_shard_up",
            &[("shard", "0"), ("node", &node)]
        ),
        Some(1.0)
    );
    assert_eq!(
        read.value(
            "ostrel_backend_shard_up",
            &[("shard", "1"), ("node", &node)]
        ),
        Some(0.0)
    );
}

#[test]
fn the_three_reasons_a_local_seat_was_refused_show_from_the_start_at_zero() {
    let node = node();
    let read = exposed(&metrics_of(node).render());

    for reason in ["no_seat", "no_room", "no_credit"] {
        assert_eq!(
            read.value(
                "ostrel_dispatch_local_refusals_total",
                &[("reason", reason), ("node", &node.to_string())]
            ),
            Some(0.0),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn the_refusals_of_the_seats_a_node_counts_are_read_when_the_endpoint_is_scraped() {
    use crate::local_seats::{LocalSeats, SeatTerms, UnpromisedCredits};
    use ostrel_backend::types::SessionId;
    use ostrel_gateway_proto::identifiers::RegId;

    let node = node();
    let metrics = metrics_of(node);
    let seats = LocalSeats::new();
    metrics.counting_seat_refusals_of(Arc::clone(&seats));
    let group: GroupName = "eu".parse().expect("a group");
    assert!(seats.reserve(&op(), &group).is_none());
    assert!(seats.reserve(&op(), &group).is_none());
    let (sender, _deliveries) = tokio::sync::mpsc::channel(1);
    let _spent = seats.enrol(
        SeatTerms {
            reg_id: RegId::generate(),
            session_id: SessionId::try_from("s-1").expect("a session id"),
            group: group.clone(),
            ops: vec![op()],
            credits: UnpromisedCredits::granted(0),
        },
        sender,
    );
    assert!(seats.reserve(&op(), &group).is_none());

    let read = exposed(&metrics.render());

    let value = |reason: &str| {
        read.value(
            "ostrel_dispatch_local_refusals_total",
            &[("reason", reason), ("node", &node.to_string())],
        )
    };
    assert_eq!(value("no_seat"), Some(2.0));
    assert_eq!(value("no_room"), Some(0.0));
    assert_eq!(value("no_credit"), Some(1.0));
}

#[tokio::test]
async fn the_seats_counted_first_stay_the_ones_the_endpoint_shows() {
    let node = node();
    let metrics = metrics_of(node);
    let first = LocalSeats::new();
    let second = LocalSeats::new();
    metrics.counting_seat_refusals_of(Arc::clone(&first));
    metrics.counting_seat_refusals_of(Arc::clone(&second));
    let group: GroupName = "eu".parse().expect("a group");
    assert!(first.reserve(&op(), &group).is_none());
    assert!(second.reserve(&op(), &group).is_none());
    assert!(second.reserve(&op(), &group).is_none());

    let read = exposed(&metrics.render());

    assert_eq!(
        read.value(
            "ostrel_dispatch_local_refusals_total",
            &[("reason", "no_seat"), ("node", &node.to_string())]
        ),
        Some(1.0),
        "the second seats were not counted"
    );
}
