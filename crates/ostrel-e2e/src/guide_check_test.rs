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
