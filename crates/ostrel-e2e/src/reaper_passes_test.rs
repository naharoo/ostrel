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

fn pass_line(kind: &str, claimed: usize) -> String {
    line(
        "a reaper handled what was due",
        &format!("ReaperPass {{ kind: {kind}, claimed: {claimed}, failed: 0 }}"),
    )
}

#[test]
fn a_log_without_a_pass_counts_none() {
    assert_eq!(passes_of(&[], "RetryDue"), 0);
}

#[test]
fn every_pass_of_the_kind_is_counted_whether_it_claimed_something_or_not() {
    let lines = [
        pass_line("RetryDue", 0),
        pass_line("RetryDue", 3),
        pass_line("RetryDue", 0),
    ];

    assert_eq!(passes_of(&lines, "RetryDue"), 3);
}

#[test]
fn a_pass_of_another_kind_is_not_counted() {
    let lines = [
        pass_line("Dispatch", 0),
        pass_line("RetryDue", 0),
        pass_line("Wait", 1),
    ];

    assert_eq!(passes_of(&lines, "RetryDue"), 1);
    assert_eq!(passes_of(&lines, "Dispatch"), 1);
    assert_eq!(passes_of(&lines, "Queue"), 0);
}

#[test]
fn a_kind_whose_name_starts_a_longer_one_does_not_count_the_longer() {
    let lines = [pass_line("AttemptLease", 0), pass_line("Attempt", 0)];

    assert_eq!(passes_of(&lines, "Attempt"), 1);
}

#[test]
fn a_line_that_is_not_the_message_of_a_pass_is_not_counted() {
    let lines = [
        line(
            "a reaper could not claim what is due",
            "ReaperPass { kind: RetryDue, claimed: 0, failed: 0 }",
        ),
        "not json at all, kind: RetryDue".to_owned(),
        json!({"msg": "a reaper handled what was due"}).to_string(),
    ];

    assert_eq!(passes_of(&lines, "RetryDue"), 0);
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
fn a_reaper_pass_is_not_a_sweep_pass_and_a_sweep_pass_is_not_a_reaper_pass() {
    let lines = [pass_line("RetryDue", 1), sweep_line(0)];

    assert_eq!(sweep_passes(&lines), 1);
    assert_eq!(passes_of(&lines, "RetryDue"), 1);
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
