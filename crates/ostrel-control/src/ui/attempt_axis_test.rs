use serde_json::{Value, json};

use super::*;

const US: i64 = 1_000_000;
const ADMITTED: i64 = 1_800_000_000 * US;

fn at(seconds: i64) -> i64 {
    ADMITTED + seconds * US
}

fn call(deadline_seconds: i64) -> J {
    J::new(
        json!({"admittedAtUnixUs": at(0), "deadlineUnixUs": at(deadline_seconds)}),
        at(0),
    )
}

fn branch(attempts: &[Value], now_seconds: i64) -> J {
    J::new(json!({"attempts": attempts}), at(now_seconds))
}

fn ended(attempt: i64, from: i64, to: i64, code: &str) -> Value {
    json!({
        "attempt": attempt,
        "claimedAtUnixUs": at(from),
        "endedAtUnixUs": at(to),
        "outcome": {"code": code},
    })
}

fn running(attempt: i64, from: i64) -> Value {
    json!({"attempt": attempt, "claimedAtUnixUs": at(from)})
}

fn shape(axis: &AttemptAxis) -> Vec<(String, String, String, usize)> {
    axis.bars
        .iter()
        .map(|bar| (bar.tone.clone(), bar.x.clone(), bar.width.clone(), bar.y))
        .collect()
}

#[test]
fn the_attempts_of_a_running_call_are_bars_from_admission_to_the_deadline_with_now_marked() {
    let attempts = vec![ended(1, 0, 8, "RESPONDER_LOST"), running(2, 8)];

    let axis = branch(&attempts, 16).attempt_axis(&call(30), false);

    assert_eq!(
        shape(&axis),
        [
            ("bad".to_owned(), "0.00".to_owned(), "26.66".to_owned(), 0),
            (
                "live".to_owned(),
                "26.66".to_owned(),
                "26.67".to_owned(),
                18
            ),
        ]
    );
    assert_eq!(axis.now.as_deref(), Some("53.33"));
    assert_eq!(axis.height, 36);
}

#[test]
fn a_finished_call_ends_its_axis_at_the_end_of_its_last_attempt_and_marks_no_now() {
    let attempts = vec![ended(1, 0, 5, "RESPONDER_LOST"), ended(2, 5, 20, "OK")];

    let axis = branch(&attempts, 3_600).attempt_axis(&call(30), true);

    assert_eq!(
        shape(&axis),
        [
            ("bad".to_owned(), "0.00".to_owned(), "25.00".to_owned(), 0),
            ("ok".to_owned(), "25.00".to_owned(), "75.00".to_owned(), 18),
        ]
    );
    assert_eq!(axis.now, None);
}

#[test]
fn a_call_past_its_deadline_that_still_runs_extends_the_axis_to_now() {
    let attempts = vec![running(1, 10)];

    let axis = branch(&attempts, 60).attempt_axis(&call(30), false);

    assert_eq!(
        shape(&axis),
        [("live".to_owned(), "16.66".to_owned(), "83.34".to_owned(), 0)]
    );
    assert_eq!(axis.now.as_deref(), Some("100.00"));
}

#[test]
fn every_tone_of_an_outcome_is_the_tone_of_its_badge() {
    let attempts = vec![
        ended(1, 0, 1, "OK"),
        ended(2, 1, 2, "DEADLINE_EXCEEDED"),
        ended(3, 2, 3, "CANCELLED"),
        ended(4, 3, 4, "INTERNAL"),
        ended(5, 4, 5, "NOT_A_CODE"),
    ];

    let axis = branch(&attempts, 6).attempt_axis(&call(30), true);

    assert_eq!(
        axis.bars
            .iter()
            .map(|bar| bar.tone.as_str())
            .collect::<Vec<_>>(),
        ["ok", "warn", "neutral", "bad", "unknown"]
    );
}

#[test]
fn a_bar_is_never_narrower_than_half_a_percent_and_never_leaves_the_axis() {
    let attempts = vec![ended(1, 0, 0, "OK"), ended(2, 30, 30, "OK")];

    let axis = branch(&attempts, 30).attempt_axis(&call(30), false);

    assert_eq!(
        shape(&axis),
        [
            ("ok".to_owned(), "0.00".to_owned(), "0.50".to_owned(), 0),
            ("ok".to_owned(), "99.50".to_owned(), "0.50".to_owned(), 18),
        ]
    );
}

#[test]
fn an_attempt_claimed_before_the_admission_or_ended_after_the_axis_is_cut_to_it() {
    let attempts = vec![ended(1, -5, 4, "OK"), ended(2, 28, 90, "OK")];

    let axis = branch(&attempts, 29).attempt_axis(&call(30), false);

    assert_eq!(
        shape(&axis),
        [
            ("ok".to_owned(), "0.00".to_owned(), "13.33".to_owned(), 0),
            ("ok".to_owned(), "93.33".to_owned(), "6.67".to_owned(), 18),
        ]
    );
}

#[test]
fn a_call_admitted_at_its_deadline_has_an_axis_of_a_microsecond_and_divides_by_nothing() {
    let attempts = vec![running(1, 0)];

    let axis = branch(&attempts, 0).attempt_axis(&call(0), false);

    assert_eq!(
        shape(&axis),
        [("live".to_owned(), "0.00".to_owned(), "0.50".to_owned(), 0)]
    );
}

#[test]
fn a_branch_that_no_responder_claimed_has_no_bar() {
    let axis = branch(&[], 5).attempt_axis(&call(30), false);

    assert_eq!(axis.bars, []);
    assert_eq!(axis.height, 0);
}

#[test]
fn each_bar_says_in_its_title_which_attempt_it_is_how_it_ended_and_how_long_it_took() {
    let attempts = vec![ended(1, 0, 8, "RESPONDER_LOST"), running(2, 8)];

    let axis = branch(&attempts, 16).attempt_axis(&call(30), false);

    assert_eq!(
        axis.bars
            .iter()
            .map(|bar| bar.title.as_str())
            .collect::<Vec<_>>(),
        [
            "Attempt 1: RESPONDER_LOST after 8 s",
            "Attempt 2: running for 8 s"
        ]
    );
}

#[test]
fn an_attempt_a_node_claimed_after_the_instant_the_page_was_read_took_no_time() {
    let attempts = vec![running(1, 20)];

    let axis = branch(&attempts, 10).attempt_axis(&call(30), false);

    assert_eq!(
        axis.bars
            .iter()
            .map(|bar| (bar.width.as_str(), bar.title.as_str()))
            .collect::<Vec<_>>(),
        [("0.50", "Attempt 1: running for 0 ms")]
    );
}

#[test]
fn an_attempt_with_no_end_on_a_finished_call_ends_with_the_last_attempt_that_has_one_and_does_not_stretch_the_axis_to_now()
 {
    let attempts = vec![ended(1, 0, 5, "RESPONDER_LOST"), running(2, 5)];

    let axis = branch(&attempts, 3_600).attempt_axis(&call(30), true);

    assert_eq!(
        shape(&axis),
        [
            ("bad".to_owned(), "0.00".to_owned(), "100.00".to_owned(), 0),
            ("live".to_owned(), "99.50".to_owned(), "0.50".to_owned(), 18),
        ]
    );
    assert_eq!(axis.now, None);
}

#[test]
fn a_finished_branch_whose_only_attempt_has_no_end_is_one_bar_of_the_least_width() {
    let attempts = vec![running(1, 4)];

    let axis = branch(&attempts, 3_600).attempt_axis(&call(30), true);

    assert_eq!(
        shape(&axis),
        [("live".to_owned(), "99.50".to_owned(), "0.50".to_owned(), 0)]
    );
}

#[test]
fn every_tone_a_bar_can_have_has_a_rule_of_the_stylesheet() {
    let stylesheet = include_str!("static/ostrel.css");

    for tone in ["ok", "warn", "bad", "neutral", "unknown", "live"] {
        assert!(
            stylesheet.contains(&format!(".axis-{tone} {{")),
            "no rule for the tone {tone}"
        );
    }
}
