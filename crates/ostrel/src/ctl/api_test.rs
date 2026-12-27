use super::*;

use std::time::Duration;

use serde_json::json;

use crate::control_client::ControlClient;
use crate::test_support::scripted_control::{Answer, ScriptedControl};
use crate::token::Token;

const BOUND: Duration = Duration::from_secs(10);

fn client(url: &str) -> ControlClient {
    ControlClient::new(url, Token::new("tok".to_owned())).expect("a client")
}

async fn listed(
    control: &ScriptedControl,
    query: &[(&str, &str)],
    limit: Option<u16>,
) -> Result<Value, String> {
    let client = client(&control.url);
    tokio::time::timeout(BOUND, Api::new(&client).list("/api/v1/ops", query, limit))
        .await
        .expect("the control plane answers within the bound")
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn a_list_follows_the_cursor_to_the_last_page_and_gathers_the_items() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"items\":[{\"a\":1},{\"a\":2}],\"next\":\"c1\"}"),
        Answer::json(200, "{\"items\":[{\"a\":3}],\"next\":\"c2\"}"),
        Answer::json(200, "{\"items\":[{\"a\":4}]}"),
    ])
    .await;

    let items = listed(&control, &[("op", "x")], None).await;

    assert_eq!(items, Ok(json!([{"a": 1}, {"a": 2}, {"a": 3}, {"a": 4}])));
    let queries: Vec<_> = control.seen().into_iter().map(|seen| seen.query).collect();
    assert_eq!(
        queries,
        vec![
            Some("op=x&limit=500".to_owned()),
            Some("op=x&limit=500&cursor=c1".to_owned()),
            Some("op=x&limit=500&cursor=c2".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_list_with_a_limit_asks_one_page_of_that_size_and_does_not_follow_the_cursor() {
    let control = ScriptedControl::start(vec![Answer::json(
        200,
        "{\"items\":[{\"a\":1}],\"next\":\"c1\"}",
    )])
    .await;

    let items = listed(&control, &[], Some(7)).await;

    assert_eq!(items, Ok(json!([{"a": 1}])));
    let seen = control.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].query.as_deref(), Some("limit=7"));
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer tok"));
}

#[tokio::test]
async fn an_empty_list_is_an_empty_array() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{\"items\":[]}")]).await;

    assert_eq!(listed(&control, &[], None).await, Ok(json!([])));
}

#[tokio::test]
async fn a_problem_on_a_later_page_fails_the_whole_list() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"items\":[{\"a\":1}],\"next\":\"c1\"}"),
        Answer::problem(
            400,
            "{\"title\":\"Bad Request\",\"status\":400,\"detail\":\"bad cursor\"}",
        ),
    ])
    .await;

    assert_eq!(
        listed(&control, &[], None).await,
        Err("Bad Request (400): bad cursor".to_owned())
    );
}

#[tokio::test]
async fn a_list_answer_without_items_is_refused_with_what_was_answered() {
    let control = ScriptedControl::start(vec![Answer::json(200, "{\"x\":1}")]).await;

    assert_eq!(
        listed(&control, &[], None).await,
        Err("the control plane answered 200 without `items`: {\"x\":1}".to_owned())
    );
}

#[tokio::test]
async fn a_single_answer_is_the_body_and_an_error_status_is_the_problem() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"hash\":\"h\"}"),
        Answer::problem(
            403,
            "{\"title\":\"Forbidden\",\"status\":403,\"detail\":\"admin only\"}",
        ),
    ])
    .await;
    let client = client(&control.url);
    let api = Api::new(&client);

    let first = tokio::time::timeout(BOUND, api.call(Method::Get, "/api/v1/config", &[], None))
        .await
        .expect("within the bound");
    let second = tokio::time::timeout(BOUND, api.call(Method::Get, "/api/v1/config", &[], None))
        .await
        .expect("within the bound");

    assert_eq!(first.map_err(|e| e.to_string()), Ok(json!({"hash": "h"})));
    assert_eq!(
        second.map_err(|e| e.to_string()),
        Err("Forbidden (403): admin only".to_owned())
    );
}

#[tokio::test]
async fn a_redirect_status_is_not_a_success() {
    let control = ScriptedControl::start(vec![Answer::json(302, "{\"x\":1}")]).await;
    let client = client(&control.url);

    let answered = tokio::time::timeout(
        BOUND,
        Api::new(&client).call(Method::Get, "/api/v1/me", &[], None),
    )
    .await
    .expect("within the bound");

    assert_eq!(
        answered.map_err(|e| e.to_string()),
        Err("the control plane answered 302: {\"x\":1}".to_owned())
    );
}

#[tokio::test]
async fn an_answer_without_items_prints_its_json_with_del_and_c1_escaped() {
    let control =
        ScriptedControl::start(vec![Answer::json(200, "{\"x\":\"\\u007f\\u009b\"}")]).await;

    assert_eq!(
        listed(&control, &[], None).await,
        Err(
            "the control plane answered 200 without `items`: {\"x\":\"\\u007f\\u009b\"}".to_owned()
        )
    );
}

#[tokio::test]
async fn an_answer_with_an_unexpected_status_prints_its_json_with_del_and_c1_escaped() {
    let control =
        ScriptedControl::start(vec![Answer::json(302, "{\"x\":\"\\u007f\\u009b\"}")]).await;
    let client = client(&control.url);

    let answered = tokio::time::timeout(
        BOUND,
        Api::new(&client).call(Method::Get, "/api/v1/me", &[], None),
    )
    .await
    .expect("within the bound");

    assert_eq!(
        answered.map_err(|e| e.to_string()),
        Err("the control plane answered 302: {\"x\":\"\\u007f\\u009b\"}".to_owned())
    );
}

#[tokio::test]
async fn a_list_whose_cursor_is_the_one_it_just_followed_stops_with_an_error() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"items\":[{\"a\":1}],\"next\":\"c1\"}"),
        Answer::json(200, "{\"items\":[{\"a\":2}],\"next\":\"c1\"}"),
        Answer::json(200, "{\"items\":[{\"a\":3}]}"),
    ])
    .await;

    let items = listed(&control, &[], None).await;

    assert_eq!(
        items,
        Err(
            "the control plane gave the cursor `c1` again: stopping instead of reading the same page again"
                .to_owned()
        )
    );
    assert_eq!(control.seen().len(), 2);
}

async fn listed_within(control: &ScriptedControl, pages_bound: usize) -> Result<Value, String> {
    let client = client(&control.url);
    tokio::time::timeout(
        BOUND,
        Api::new(&client)
            .reading_at_most(pages_bound)
            .list("/api/v1/ops", &[], None),
    )
    .await
    .expect("the control plane answers within the bound")
    .map_err(|error| error.to_string())
}

fn pages_ending_after(last: usize) -> Vec<Answer> {
    (1..=last)
        .map(|page| {
            let next = if page == last {
                String::new()
            } else {
                format!(",\"next\":\"c{page}\"")
            };
            Answer::json(200, &format!("{{\"items\":[{{\"a\":{page}}}]{next}}}"))
        })
        .collect()
}

#[tokio::test]
async fn a_list_that_goes_on_after_the_bound_of_pages_stops_with_an_error() {
    let control = ScriptedControl::start(pages_ending_after(4)).await;

    let items = listed_within(&control, 3).await;

    assert_eq!(
        items,
        Err("the list went on after 3 pages: stopping instead of reading on".to_owned())
    );
    assert_eq!(control.seen().len(), 3);
}

#[tokio::test]
async fn a_list_of_exactly_the_bound_of_pages_is_read_whole() {
    let control = ScriptedControl::start(pages_ending_after(3)).await;

    let items = listed_within(&control, 3).await;

    assert_eq!(
        items.map(|items| items.as_array().map(Vec::len)),
        Ok(Some(3))
    );
    assert_eq!(control.seen().len(), 3);
}

#[test]
fn the_commands_read_at_most_ten_thousand_pages_of_a_list() {
    let client = client("http://127.0.0.1:1");

    assert_eq!(PAGES_BOUND, 10_000);
    assert_eq!(Api::new(&client).pages_bound, PAGES_BOUND);
}

#[test]
fn a_list_that_went_on_too_long_tells_the_user_the_bound_it_stopped_at() {
    assert_eq!(
        CtlError::TooManyPages { pages: PAGES_BOUND }.to_string(),
        "the list went on after 10000 pages: stopping instead of reading on"
    );
}
