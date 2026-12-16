use super::*;

use serde_json::json;

use crate::run::Exit;

fn problem(status: u16, body: &Value) -> CtlError {
    CtlError::from_answer(status, body)
}

#[test]
fn a_problem_prints_its_title_its_status_and_its_detail() {
    let error = problem(
        404,
        &json!({"type": "about:blank", "title": "Not Found", "status": 404, "detail": "no such op `x`"}),
    );

    assert_eq!(error.to_string(), "Not Found (404): no such op `x`");
    assert_eq!(error.exit(), Exit::Failed);
}

#[test]
fn a_problem_without_a_detail_prints_the_title_and_status() {
    let error = problem(409, &json!({"title": "Conflict", "status": 409}));

    assert_eq!(error.to_string(), "Conflict (409)");
}

#[test]
fn an_unauthenticated_request_says_to_log_in_or_set_the_variable() {
    let error = problem(
        401,
        &json!({"title": "Unauthorized", "status": 401, "detail": "no token"}),
    );

    assert_eq!(
        error.to_string(),
        "Unauthorized (401): no token\nlog in or set `OSTREL_TOKEN` to a token the control plane accepts"
    );
}

#[test]
fn a_refused_request_prints_what_the_problem_says_of_the_role() {
    let error = problem(
        403,
        &json!({"title": "Forbidden", "status": 403, "detail": "this needs the operator role"}),
    );

    assert_eq!(
        error.to_string(),
        "Forbidden (403): this needs the operator role"
    );
}

#[test]
fn an_unconfirmed_write_says_it_may_have_been_applied_and_has_its_own_exit() {
    let error = problem(
        503,
        &json!({"type": "urn:ostrel:control:unconfirmed", "title": "Unconfirmed", "status": 503, "detail": "the Backend did not answer"}),
    );

    assert_eq!(
        error.to_string(),
        "Unconfirmed (503): the Backend did not answer\nthe write may have been applied: read the state before repeating it"
    );
    assert_eq!(error.exit(), Exit::Unconfirmed);
}

#[test]
fn another_503_is_an_ordinary_failure() {
    let error = problem(
        503,
        &json!({"type": "urn:ostrel:control:unavailable", "title": "Unavailable", "status": 503, "detail": "no audit"}),
    );

    assert_eq!(error.to_string(), "Unavailable (503): no audit");
    assert_eq!(error.exit(), Exit::Failed);
}

#[test]
fn an_error_answer_that_is_not_a_problem_is_printed_whole() {
    let error = problem(500, &json!({"x": 1}));

    assert_eq!(
        error.to_string(),
        "the control plane answered 500: {\"x\":1}"
    );
}

#[test]
fn the_exit_codes_are_one_for_a_failure_and_three_for_an_unconfirmed_write() {
    assert_eq!(Exit::Ok.code(), 0);
    assert_eq!(Exit::Failed.code(), 1);
    assert_eq!(Exit::Unconfirmed.code(), 3);
}

#[test]
fn a_problem_never_prints_a_control_character_of_its_title_or_detail() {
    let error = problem(
        500,
        &json!({"title": "Bad\u{1b}[2J", "status": 500, "detail": "x\u{9b}y\nz\u{7f}"}),
    );

    assert_eq!(error.to_string(), "Bad\\x1b[2J (500): x\\x9by\\x0az\\x7f");
}

#[test]
fn an_answer_that_is_no_problem_prints_its_json_with_del_and_c1_escaped() {
    assert_eq!(
        problem(500, &json!({"x": "\u{7f}\u{9b}"})).to_string(),
        "the control plane answered 500: {\"x\":\"\\u007f\\u009b\"}"
    );
    let no_items = CtlError::NoItems {
        status: 200,
        body: "\u{1b}\u{7f}".to_owned(),
    };
    assert_eq!(
        no_items.to_string(),
        "the control plane answered 200 without `items`: \\x1b\\x7f"
    );
}
