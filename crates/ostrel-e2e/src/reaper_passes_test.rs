use serde_json::json;

use super::*;

fn line(message: &str, pass: &str) -> String {
    json!({
        "ts": "2026-01-01T00:00:00Z",
        "level": "DEBUG",
        "target": "ostrel_core::reapers",
        "msg": message,
        "pass": pass,
    })
    .to_string()
}

fn sweep_line(deleted: usize) -> String {
    line(
        "a sweep deleted what nothing reads any more",
        &format!("SweepPass {{ deleted: {deleted}, failed: [] }}"),
    )
}

#[test]
fn every_pass_of_the_sweepers_is_counted_whether_it_deleted_something_or_not() {
    let lines = [sweep_line(0), sweep_line(4), sweep_line(0)];

    assert_eq!(sweep_passes(&lines), 3);
}

#[test]
fn a_reaper_pass_is_not_a_sweep_pass() {
    let lines = [
        line(
            "a reaper handled what was due",
            "ReaperPass { kind: RetryDue, claimed: 1, failed: 0 }",
        ),
        sweep_line(0),
    ];

    assert_eq!(sweep_passes(&lines), 1);
    assert_eq!(sweep_passes(&[]), 0);
}

fn metrics_text(kind: &str, passes: usize) -> String {
    format!(
        "# TYPE ostrel_reaper_passes_total counter\nostrel_reaper_passes_total{{kind=\"{kind}\",node=\"n_1\"}} {passes}\n"
    )
}

#[test]
fn the_passes_a_node_began_are_read_from_its_counter_of_the_kind() {
    let text = format!(
        "{}{}ostrel_reaper_claims_total{{kind=\"retry_due\",node=\"n_1\"}} 9\n",
        metrics_text("retry_due", 4),
        metrics_text("wait", 7),
    );

    assert_eq!(passes_begun(&text, "retry_due"), 4);
    assert_eq!(passes_begun(&text, "wait"), 7);
    assert_eq!(passes_begun(&text, "queue"), 0);
}

#[test]
fn a_node_that_has_begun_no_pass_has_begun_none() {
    assert_eq!(passes_begun("", "retry_due"), 0);
}

#[test]
fn a_kind_whose_name_ends_a_longer_one_does_not_count_the_longer() {
    let text = metrics_text("attempt_timeout", 5);

    assert_eq!(passes_begun(&text, "timeout"), 0);
}
