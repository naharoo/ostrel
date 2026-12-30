//! The metrics table of the specification as the acceptance scenarios expect it: every row, written out by hand
//! here and checked against the table in the specification itself, and the check of the scrapes of a cluster
//! against it.

use std::collections::BTreeSet;

use ostrel_e2e::metrics;

const SPECIFICATION: &str = include_str!("../../../../docs/spec/28-observability.md");

/// The metric the acceptance leaves out: no node of this release has a key provider.
pub(crate) const KMS: &str = "ostrel_kms_requests_total";

/// The metric only a Backend of several shards exposes; the cluster of one shard the scrapes come from has no series of it.
pub(crate) const SHARD_UP: &str = "ostrel_backend_shard_up";

/// Every row of the table but the key provider's: the metric, its type and exactly its label names.
pub(crate) const EXPECTED: [(&str, &str, &[&str]); 34] = [
    (
        "ostrel_calls_total",
        "counter",
        &["op", "exchange_pattern", "outcome", "node"],
    ),
    (
        "ostrel_call_duration_seconds",
        "histogram",
        &["op", "outcome", "node"],
    ),
    (
        "ostrel_admission_duration_seconds",
        "histogram",
        &["op", "node"],
    ),
    (
        "ostrel_attempts_total",
        "counter",
        &["op", "group", "outcome", "node"],
    ),
    (
        "ostrel_redeliveries_total",
        "counter",
        &["op", "group", "node"],
    ),
    (
        "ostrel_retries_total",
        "counter",
        &["op", "outcome", "node"],
    ),
    ("ostrel_calls_in_flight", "gauge", &["op"]),
    ("ostrel_queue_depth", "gauge", &["op", "group"]),
    ("ostrel_registrations", "gauge", &["op", "group"]),
    ("ostrel_responder_free_credits", "gauge", &["op", "group"]),
    (
        "ostrel_stream_items_total",
        "counter",
        &["op", "direction", "node"],
    ),
    ("ostrel_dedup_total", "counter", &["op", "result", "node"]),
    (
        "ostrel_throttled_total",
        "counter",
        &["op", "quota", "node"],
    ),
    ("ostrel_deprecated_calls_total", "counter", &["op", "node"]),
    ("ostrel_dispatch_local_total", "counter", &["op", "node"]),
    ("ostrel_dispatch_remote_total", "counter", &["op", "node"]),
    ("ostrel_connections", "gauge", &["listener", "node"]),
    ("ostrel_sessions", "gauge", &["node"]),
    (
        "ostrel_auth_failures_total",
        "counter",
        &["surface", "reason", "node"],
    ),
    (
        "ostrel_token_requests_throttled_total",
        "counter",
        &["limit", "client", "node"],
    ),
    (
        "ostrel_backend_requests_seconds",
        "histogram",
        &["method", "node", "shard"],
    ),
    (
        "ostrel_backend_errors_total",
        "counter",
        &["method", "kind", "node", "shard"],
    ),
    ("ostrel_unconfirmed_admissions_total", "counter", &["node"]),
    ("ostrel_admission_queue_depth", "gauge", &["node"]),
    (
        "ostrel_admission_queue_wait_seconds",
        "histogram",
        &["node"],
    ),
    (
        "ostrel_admission_refusals_total",
        "counter",
        &["reason", "node"],
    ),
    (
        "ostrel_dispatch_local_refusals_total",
        "counter",
        &["reason", "node"],
    ),
    ("ostrel_reaper_claims_total", "counter", &["kind", "node"]),
    ("ostrel_reaper_passes_total", "counter", &["kind", "node"]),
    ("ostrel_sweeper_passes_total", "counter", &["kind", "node"]),
    (
        "ostrel_housekeeping_restarts_total",
        "counter",
        &["kind", "node"],
    ),
    (
        "ostrel_housekeeping_given_up_total",
        "counter",
        &["kind", "node"],
    ),
    ("ostrel_registry_invalid_ops", "gauge", &["node"]),
    (
        "ostrel_build_info",
        "gauge",
        &["version", "protocol", "node"],
    ),
];

/// A cell of the table without the notes in parentheses.
fn without_notes(cell: &str) -> String {
    let mut depth = 0_u32;
    cell.chars()
        .filter(|character| match character {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

/// The rows of the table of the specification: name, type and label names.
fn rows_of_the_specification() -> Vec<(String, String, BTreeSet<String>)> {
    let table = SPECIFICATION
        .split("## 28.3")
        .nth(1)
        .and_then(|rest| rest.split("## 28.4").next())
        .unwrap_or_default();
    table
        .lines()
        .filter(|line| line.starts_with("| `ostrel_"))
        .filter_map(|line| {
            let mut cells = line.trim_matches('|').split('|').map(str::trim);
            let name = cells.next()?.trim_matches('`').to_owned();
            let kind = without_notes(cells.next()?)
                .split_whitespace()
                .next()?
                .to_owned();
            let labels = without_notes(cells.next()?)
                .split(',')
                .map(|label| label.trim().trim_matches('`').to_owned())
                .filter(|label| !label.is_empty())
                .collect();
            Some((name, kind, labels))
        })
        .collect()
}

#[test]
fn the_expected_table_is_the_table_of_the_specification_but_for_the_key_provider() {
    let in_the_specification = rows_of_the_specification();
    let expected: Vec<(String, String, BTreeSet<String>)> = EXPECTED
        .iter()
        .map(|(name, kind, labels)| {
            (
                (*name).to_owned(),
                (*kind).to_owned(),
                labels.iter().map(|label| (*label).to_owned()).collect(),
            )
        })
        .collect();

    let kms_row: Vec<&(String, String, BTreeSet<String>)> = in_the_specification
        .iter()
        .filter(|row| row.0 == KMS)
        .collect();
    let others: Vec<(String, String, BTreeSet<String>)> = in_the_specification
        .iter()
        .filter(|row| row.0 != KMS && row.0 != SHARD_UP)
        .cloned()
        .collect();

    let shard_up_row = in_the_specification.iter().filter(|row| row.0 == SHARD_UP);

    assert_eq!(kms_row.len(), 1, "the table lists {KMS} once");
    assert_eq!(
        shard_up_row
            .map(|row| (row.1.as_str(), &row.2))
            .collect::<Vec<_>>(),
        vec![(
            "gauge",
            &BTreeSet::from(["node".to_owned(), "shard".to_owned()])
        )],
        "the table lists {SHARD_UP} once, a gauge by node and shard"
    );
    assert_eq!(others, expected);
}

/// What is wrong with the scrapes of a cluster's nodes against [`EXPECTED`], one line each: a metric with no
/// series, a type other than the table's, a series whose label names are not exactly the table's.
pub(crate) fn what_the_scrapes_get_wrong(scrapes: &[String]) -> Vec<String> {
    let samples: Vec<metrics::Sample> = scrapes
        .iter()
        .flat_map(|text| metrics::parse(text))
        .collect();
    let declared: Vec<_> = scrapes.iter().map(|text| metrics::types(text)).collect();
    let mut wrong = Vec::new();
    for (name, kind, labels) in EXPECTED {
        let expected: BTreeSet<&str> = labels.iter().copied().collect();
        let types: BTreeSet<&str> = declared
            .iter()
            .filter_map(|types| types.get(name))
            .map(String::as_str)
            .collect();
        if types != BTreeSet::from([kind]) {
            wrong.push(format!(
                "{name}: declared as {types:?}, the table says {kind}"
            ));
        }
        let series: Vec<&metrics::Sample> = samples
            .iter()
            .filter(|sample| {
                sample.name == name
                    || ["_bucket", "_sum", "_count"]
                        .iter()
                        .any(|suffix| sample.name == format!("{name}{suffix}"))
            })
            .collect();
        if series.is_empty() {
            wrong.push(format!("{name}: no series"));
        }
        for sample in series {
            let present: BTreeSet<&str> = sample
                .labels
                .keys()
                .map(String::as_str)
                .filter(|label| *label != "le")
                .collect();
            if present != expected {
                wrong.push(format!(
                    "{name}: a series carries {present:?}, the table says {expected:?}"
                ));
            }
        }
    }
    wrong.sort();
    wrong.dedup();
    wrong
}

#[test]
fn a_scrape_with_a_missing_metric_a_wrong_type_and_a_label_too_many_is_told_so_line_by_line() {
    let scrape = "# TYPE ostrel_sessions gauge\nostrel_sessions{node=\"n\",extra=\"x\"} 1\n\
        # TYPE ostrel_registry_invalid_ops counter\nostrel_registry_invalid_ops{node=\"n\"} 0\n";

    let wrong = what_the_scrapes_get_wrong(&[scrape.to_owned()]);

    assert!(
        wrong.contains(&"ostrel_calls_total: no series".to_owned()),
        "{wrong:?}"
    );
    assert!(
        wrong.contains(
            &"ostrel_sessions: a series carries {\"extra\", \"node\"}, the table says {\"node\"}"
                .to_owned()
        ),
        "{wrong:?}"
    );
    assert!(
        wrong.contains(
            &"ostrel_registry_invalid_ops: declared as {\"counter\"}, the table says gauge"
                .to_owned()
        ),
        "{wrong:?}"
    );
}
