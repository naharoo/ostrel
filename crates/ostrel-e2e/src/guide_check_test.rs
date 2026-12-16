use serde_json::json;

use super::*;

#[test]
fn a_metric_is_cited_once_and_sorted_whatever_its_series_suffix() {
    let text = "Alert on `ostrel_queue_depth`, `ostrel_call_duration_seconds_bucket` and \
                rate(ostrel_call_duration_seconds_count[5m]), then ostrel_queue_depth again.";

    assert_eq!(
        metric_names(text),
        ["ostrel_call_duration_seconds", "ostrel_queue_depth"]
    );
}

#[test]
fn a_name_that_is_no_metric_is_not_cited_as_one() {
    let text = "OSTREL_TOKEN, ostrel ctl, ostrel-e2e and `ostrel.yaml` name no metric.";

    assert_eq!(metric_names(text), Vec::<String>::new());
}

#[test]
fn a_metric_the_node_does_not_have_is_unknown() {
    let text = "`ostrel_calls_total` and `ostrel_calls_totl` and ostrel_made_up_seconds_sum";

    assert_eq!(
        unknown_metrics(text, &["ostrel_calls_total"]),
        ["ostrel_calls_totl", "ostrel_made_up_seconds"]
    );
}

#[test]
fn a_backticked_dotted_word_is_a_cited_key() {
    let text =
        "Set `backend.redis.pool_size` and `node.drain_timeout`; `node.drain_timeout` again.";

    assert_eq!(
        cited_keys(text),
        ["backend.redis.pool_size", "node.drain_timeout"]
    );
}

#[test]
fn a_file_name_a_bare_word_and_a_sentence_are_no_cited_key() {
    let text = "`ostrel.yaml`, `SHA256SUMS`, `calls`, `a.B`, `see node.drain_timeout`, `deny.toml`, `a/b.c`.";

    assert_eq!(cited_keys(text), Vec::<String>::new());
}

#[test]
fn the_paths_of_a_config_are_its_objects_at_every_depth_and_stop_at_an_array() {
    let config = json!({
        "backend": {"redis": {"pool_size": 16, "tls": {"enabled": false}}},
        "listeners": [{"name": "internal"}],
    });

    assert_eq!(
        config_paths(&config).into_iter().collect::<Vec<_>>(),
        [
            "backend",
            "backend.redis",
            "backend.redis.pool_size",
            "backend.redis.tls",
            "backend.redis.tls.enabled",
            "listeners"
        ]
    );
}

#[test]
fn a_cited_key_the_config_does_not_have_is_unknown() {
    let paths = config_paths(&json!({"backend": {"redis": {"pool_size": 16}}}));
    let text = "`backend.redis.pool_size`, `backend.redis.pool_sise`, `backned.redis`";

    assert_eq!(
        unknown_keys(text, &paths),
        ["backend.redis.pool_sise", "backned.redis"]
    );
}

#[test]
fn the_labels_an_expression_selects_and_groups_by_are_cited_once_each_and_sorted() {
    let expression = r#"sum by (op, group) (ostrel_queue_depth{group="*", op!="x"}) \
        / on(op) sum without (node) (ostrel_calls_total{outcome=~"OK|ERR"})"#;

    assert_eq!(
        cited_labels(expression),
        ["group", "node", "op", "outcome"]
    );
}

#[test]
fn an_expression_with_no_selector_and_no_grouping_cites_no_label() {
    assert_eq!(
        cited_labels("count(ostrel_build_info) < 3"),
        Vec::<String>::new()
    );
}

#[test]
fn the_expressions_of_a_table_are_the_code_of_its_second_column_under_the_heading() {
    let text = "\
# Page\n\
\n\
| Other | `ostrel_ignored{label=\"a\"}` |\n\
\n\
## What to alert on\n\
\n\
| Alert on | Expression | Why |\n\
|---|---|---|\n\
| Slow | `histogram_quantile(0.99, sum by (le) (x))` over your SLO | because `not this` |\n\
| Missing | `count(ostrel_build_info) < N` for 5 minutes or `absent(ostrel_build_info)` | why |\n\
\n\
## Next\n\
\n\
| A | `ostrel_after{label=\"a\"}` | b |\n";

    assert_eq!(
        alert_expressions(text, "What to alert on"),
        [
            "histogram_quantile(0.99, sum by (le) (x))".to_owned(),
            "count(ostrel_build_info) < N absent(ostrel_build_info)".to_owned(),
        ]
    );
}
